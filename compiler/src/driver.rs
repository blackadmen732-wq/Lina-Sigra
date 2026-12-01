// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The command-line driver: `sigra check | build | run | effects | inspect | explain`.

use std::path::{Path, PathBuf};

use std::collections::BTreeSet;

use crate::backend::{llvm, toolchain};
use crate::diag::{render, render_json, Diags};
use crate::semantic::collect::FsLoader;
use crate::semantic::types::{effect_covers, FnId, FnKind};
use crate::semantic::{analyze, Program};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "Lina Sigra compiler

usage:
  sigra check [--json] FILE.sg            check a program without building it
  sigra build [options] FILE.sg           compile to a native executable
      -o PATH          output path (default: the file name without .sg)
      --debug          no optimisation (faster to compile)
      --emit-ir        print the Sigra IR instead of building
      --emit-llvm      print the LLVM IR instead of building
      --link ARG       pass ARG to the linker (e.g. --link mylib.a, --link -lfoo)
  sigra run [--allow EFFECTS | --allow-all] FILE.sg [ARGS...]
                                          build and run; the program may only use the
                                          effects granted (console is granted by default)
  sigra effects [--json] FILE.sg          what the program can touch: its effect footprint
  sigra inspect [--json] FILE.sg [NAME]   functions and types as the compiler sees them
  sigra fix FILE.sg                       apply the compiler's machine-applicable fixes
  sigra explain CODE | --list             explain a diagnostic code (e.g. E0501)
  sigra --version";

pub fn main(args: Vec<String>) -> i32 {
    match args.first().map(|s| s.as_str()) {
        None | Some("help") | Some("--help") | Some("-h") => {
            println!("{}", USAGE);
            0
        }
        Some("--version") | Some("-V") | Some("version") => {
            println!("sigra {}", VERSION);
            0
        }
        Some("check") => cmd_check(&args[1..]),
        Some("explain") => cmd_explain(&args[1..]),
        Some("effects") => cmd_effects(&args[1..]),
        Some("inspect") => cmd_inspect(&args[1..]),
        Some("fix") => cmd_fix(&args[1..]),
        Some("build") => cmd_build(&args[1..]),
        Some("run") => cmd_run(&args[1..]),
        Some(other) => {
            eprintln!("sigra: unknown command `{}`\n\n{}", other, USAGE);
            2
        }
    }
}

struct Opts {
    json: bool,
    file: Option<PathBuf>,
}

fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts { json: false, file: None };
    for a in args {
        match a.as_str() {
            "--json" => o.json = true,
            s if s.starts_with('-') => return Err(format!("unknown option `{}`", s)),
            s => {
                if o.file.is_some() {
                    return Err("only one source file can be given".into());
                }
                o.file = Some(PathBuf::from(s));
            }
        }
    }
    Ok(o)
}

/// Run analysis without printing. Unused-code warnings are added when there are no errors.
pub fn analyze_quiet(path: &Path) -> Result<(Program, Diags), i32> {
    let mut diags = Diags::default();
    let mut loader = FsLoader;
    let prog = match analyze(path, &mut loader, &mut diags) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("sigra: {}", msg);
            return Err(2);
        }
    };
    if !diags.has_errors() {
        for w in crate::agent::unused_warnings(&prog) {
            diags.push(w);
        }
    }
    diags.list.sort_by_key(|d| (d.span.file, d.span.lo));
    Ok((prog, diags))
}

/// Run analysis and print diagnostics. Returns the program if it has no errors.
pub fn analyze_file(path: &Path, json: bool) -> Result<Program, i32> {
    let (prog, diags) = analyze_quiet(path)?;
    if json {
        println!("{}", render_json(&prog.sources, &diags.list));
    } else {
        for d in &diags.list {
            eprint!("{}", render(&prog.sources, d));
            eprintln!();
        }
    }
    if diags.has_errors() {
        if !json {
            let n = diags.error_count();
            eprintln!("sigra: {} error{} found", n, if n == 1 { "" } else { "s" });
        }
        return Err(1);
    }
    Ok(prog)
}

fn cmd_check(args: &[String]) -> i32 {
    let o = match parse_opts(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("sigra check: {}", e);
            return 2;
        }
    };
    let Some(file) = o.file else {
        eprintln!("sigra check: give a source file");
        return 2;
    };
    match analyze_file(&file, o.json) {
        Ok(_) => {
            if !o.json {
                eprintln!("sigra: {} checked, no errors", file.display());
            }
            0
        }
        Err(c) => c,
    }
}

/// Effects the program can actually perform: the effects of every built-in or foreign function
/// reachable from `main`.
pub fn footprint(prog: &Program) -> (BTreeSet<String>, Vec<FnId>) {
    let mut seen = BTreeSet::new();
    let mut effects = BTreeSet::new();
    let mut foreign = Vec::new();
    let mut stack: Vec<FnId> = prog.main.into_iter().collect();
    while let Some(f) = stack.pop() {
        if !seen.insert(f) {
            continue;
        }
        let fd = prog.func(f);
        match &fd.kind {
            FnKind::User(_) => {
                if let Some(b) = prog.bodies.get(&f) {
                    stack.extend(b.calls.iter().copied());
                }
            }
            FnKind::Builtin(_) => effects.extend(fd.effects.iter().cloned()),
            FnKind::Extern(..) => {
                effects.extend(fd.effects.iter().cloned());
                foreign.push(f);
            }
        }
    }
    (effects, foreign)
}

fn take_value(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i).cloned().ok_or_else(|| format!("`{}` needs a value", flag))
}

fn build_exe(prog: &Program, out: &Path, debug: bool, link: &[String]) -> Result<(), String> {
    let mut ir = crate::ir::lower::lower_program(prog);
    crate::optimizer::optimize(&mut ir);
    let ll = llvm::emit(&ir);
    toolchain::link(&ll, out, if debug { toolchain::OptLevel::Debug } else { toolchain::OptLevel::Release }, link)
}

fn cmd_build(args: &[String]) -> i32 {
    let mut file = None;
    let mut out: Option<PathBuf> = None;
    let (mut debug, mut emit_ir, mut emit_llvm) = (false, false, false);
    let mut link = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let r = match a {
            "-o" => take_value(args, &mut i, a).map(|v| out = Some(PathBuf::from(v))),
            "--debug" => {
                debug = true;
                Ok(())
            }
            "--release" => Ok(()),
            "--emit-ir" => {
                emit_ir = true;
                Ok(())
            }
            "--emit-llvm" => {
                emit_llvm = true;
                Ok(())
            }
            "--link" => take_value(args, &mut i, a).map(|v| link.push(v)),
            s if s.starts_with('-') => Err(format!("unknown option `{}`", s)),
            s => {
                file = Some(PathBuf::from(s));
                Ok(())
            }
        };
        if let Err(e) = r {
            eprintln!("sigra build: {}", e);
            return 2;
        }
        i += 1;
    }
    let Some(file) = file else {
        eprintln!("sigra build: give a source file");
        return 2;
    };
    let prog = match analyze_file(&file, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    if emit_ir || emit_llvm {
        let mut ir = crate::ir::lower::lower_program(&prog);
        crate::optimizer::optimize(&mut ir);
        if emit_ir {
            print!("{}", crate::ir::print(&ir));
        } else {
            print!("{}", llvm::emit(&ir));
        }
        return 0;
    }
    let out = out.unwrap_or_else(|| PathBuf::from(file.file_stem().and_then(|s| s.to_str()).unwrap_or("a.out")));
    match build_exe(&prog, &out, debug, &link) {
        Ok(()) => {
            let (effects, foreign) = footprint(&prog);
            let fx: Vec<String> = effects.into_iter().collect();
            eprintln!(
                "sigra: built {} (effects: {}{})",
                out.display(),
                if fx.is_empty() { "none".to_string() } else { fx.join(", ") },
                if foreign.is_empty() { String::new() } else { format!("; {} trusted foreign function{}", foreign.len(), if foreign.len() == 1 { "" } else { "s" }) }
            );
            0
        }
        Err(e) => {
            eprintln!("error[E0702]: {}", e);
            1
        }
    }
}

fn cmd_run(args: &[String]) -> i32 {
    let mut granted: Vec<String> = vec!["console".into()];
    let mut all = false;
    let mut link = Vec::new();
    let mut i = 0;
    let mut file = None;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--allow" => match take_value(args, &mut i, a) {
                Ok(v) => granted.extend(v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty())),
                Err(e) => {
                    eprintln!("sigra run: {}", e);
                    return 2;
                }
            },
            "--allow-all" => all = true,
            "--link" => match take_value(args, &mut i, a) {
                Ok(v) => link.push(v),
                Err(e) => {
                    eprintln!("sigra run: {}", e);
                    return 2;
                }
            },
            s if s.starts_with('-') && file.is_none() => {
                eprintln!("sigra run: unknown option `{}`", s);
                return 2;
            }
            s => {
                file = Some(PathBuf::from(s));
                i += 1;
                break;
            }
        }
        i += 1;
    }
    let program_args: Vec<String> = args[i.min(args.len())..].to_vec();
    let Some(file) = file else {
        eprintln!("sigra run: give a source file");
        return 2;
    };
    let prog = match analyze_file(&file, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let (effects, _) = footprint(&prog);
    if !all {
        let missing: Vec<&String> = effects.iter().filter(|e| !granted.iter().any(|g| effect_covers(g, e))).collect();
        if !missing.is_empty() {
            let list: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
            eprintln!(
                "error[E0603]: the program uses effects that were not granted: {}\n  = help: grant them with `sigra run --allow {} {}`, or review them with `sigra effects {}`",
                list.join(", "),
                list.join(","),
                file.display(),
                file.display()
            );
            return 1;
        }
    }
    let dir = std::env::temp_dir().join(format!("sigra-run-{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("sigra run: {}", e);
        return 2;
    }
    let exe = dir.join(file.file_stem().and_then(|s| s.to_str()).unwrap_or("program"));
    if let Err(e) = build_exe(&prog, &exe, false, &link) {
        eprintln!("error[E0702]: {}", e);
        let _ = std::fs::remove_dir_all(&dir);
        return 1;
    }
    let status = std::process::Command::new(&exe).args(&program_args).status();
    let _ = std::fs::remove_dir_all(&dir);
    match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("sigra run: cannot start the program: {}", e);
            1
        }
    }
}

fn cmd_explain(args: &[String]) -> i32 {
    match args.first().map(|s| s.as_str()) {
        Some("--list") => {
            for c in crate::codes::CODES {
                println!("{}  {}", c.code, c.title);
            }
            0
        }
        Some(code) => match crate::codes::lookup(code) {
            Some(c) => {
                println!("{}: {}\n\n{}", c.code, c.title, c.explanation);
                0
            }
            None => {
                eprintln!("sigra explain: unknown code `{}` (see `sigra explain --list`)", code);
                2
            }
        },
        None => {
            eprintln!("sigra explain: give a code such as E0501, or --list");
            2
        }
    }
}

fn file_and_json(cmd: &str, args: &[String]) -> Result<(PathBuf, bool, Option<String>), i32> {
    let mut json = false;
    let mut file = None;
    let mut name = None;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            s if s.starts_with('-') => {
                eprintln!("sigra {}: unknown option `{}`", cmd, s);
                return Err(2);
            }
            s if file.is_none() => file = Some(PathBuf::from(s)),
            s => name = Some(s.to_string()),
        }
    }
    match file {
        Some(f) => Ok((f, json, name)),
        None => {
            eprintln!("sigra {}: give a source file", cmd);
            Err(2)
        }
    }
}

fn cmd_effects(args: &[String]) -> i32 {
    let (file, json, _) = match file_and_json("effects", args) {
        Ok(x) => x,
        Err(c) => return c,
    };
    match analyze_file(&file, false) {
        Ok(prog) => {
            print!("{}", crate::agent::effects_report(&prog, json));
            if json {
                println!();
            }
            0
        }
        Err(c) => c,
    }
}

fn cmd_inspect(args: &[String]) -> i32 {
    let (file, json, name) = match file_and_json("inspect", args) {
        Ok(x) => x,
        Err(c) => return c,
    };
    match analyze_file(&file, false) {
        Ok(prog) => {
            let out = crate::agent::inspect(&prog, name.as_deref(), json);
            print!("{}", out);
            if json {
                println!();
            }
            0
        }
        Err(c) => c,
    }
}

fn cmd_fix(args: &[String]) -> i32 {
    let (file, _, _) = match file_and_json("fix", args) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let (prog, diags) = match analyze_quiet(&file) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let (texts, applied) = crate::agent::apply_fixes(&prog, &diags);
    if applied.is_empty() {
        eprintln!("sigra fix: no machine-applicable fixes");
    } else {
        for (path, text) in &texts {
            if let Err(e) = std::fs::write(path, text) {
                eprintln!("sigra fix: cannot write {}: {}", path, e);
                return 2;
            }
        }
        for a in &applied {
            eprintln!("fixed {}", a);
        }
    }
    match analyze_file(&file, false) {
        Ok(_) => {
            eprintln!("sigra: {} checked, no errors", file.display());
            0
        }
        Err(c) => c,
    }
}
