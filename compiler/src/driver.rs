// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The command-line driver: `sigra check | build | run | test | effects | inspect | symbols |
//! graph | impact | deadcode | index | gate | task | fix | explain`.

use std::path::{Path, PathBuf};

use std::collections::BTreeSet;

use crate::backend::{llvm, toolchain};
use crate::diag::{render_json, Diags};
use crate::semantic::collect::FsLoader;
use crate::semantic::types::{effect_covers, FnId, FnKind};
use crate::semantic::{analyze, Program};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "Lina Sigra compiler

usage:
  (inside a project, a directory with a sigra.toml, FILE.sg may be left out: the project's
   entry module is used, with the project's link arguments and granted effects)
  sigra check [--json] FILE.sg            check a program without building it
  sigra prove [--json] FILE.sg [NAME]      experimental scalar contract verification (requires Z3)
  sigra build [options] FILE.sg           compile to a native executable
      -o PATH          output path (default: the file name without .sg)
      --debug          no optimisation (faster to compile)
      --emit-ir        print the Sigra IR instead of building
      --emit-llvm      print the LLVM IR instead of building
      --link ARG       pass ARG to the linker (e.g. --link mylib.a, --link -lfoo)
  sigra run [--allow EFFECTS | --allow-all] FILE.sg [ARGS...]   (in a project: sigra run [-- ARGS])
                                          build and run; the program may only use the
                                          effects granted (console is granted by default)
  sigra test [options] FILE.sg            run the tests (`test \"name\" { ... }` items), each in
                                          its own process; exit 1 if any fails
      --filter TEXT    only the tests whose name contains TEXT
      --allow EFFECTS | --allow-all      effects the tests may use (console is granted)
      --timeout SECS   stop a test that runs longer (default: 10)
      --link ARG       pass ARG to the linker
      --json           the report as JSON
  sigra effects [--json] FILE.sg          what the program can touch: its effect footprint
  sigra inspect [--json] FILE.sg [NAME]   functions and types as the compiler sees them
  sigra symbols [--json] FILE.sg [QUERY]  every module, function, type, field and constant,
                                          with signature and location
  sigra graph [--json | --dot] FILE.sg    imports, calls with their call sites, type use
  sigra impact [--json] FILE.sg NAME      what a change to a function or type can affect
  sigra deadcode [--json] [--min LEVEL] FILE.sg
                                          what can be deleted or narrowed, with a confidence
                                          (high, medium, low); --min keeps the surer findings
  sigra index [--out PATH] FILE.sg        write the project index (default: .sigra/index.json
                                          next to FILE.sg; `--out -` prints it)
      --check          report whether the index still matches the sources (exit 1 if not)
  sigra gate [options] FILE.sg            what a change did, compared with a baseline, and
                                          whether to accept it (exit 0 pass, 1 fail)
      --base REV       the git revision to compare with (default: HEAD)
      --base-file OLD  compare with an older copy of the program instead
      --json           the full report as JSON
      --allow-effect E           accept a new effect (repeat, or E1,E2; `net` covers net.*)
      --allow-foreign            accept newly trusted foreign functions
      --allow-unsafe             accept new `unsafe` blocks
      --allow-contract-changes   accept removed or changed requires/ensures clauses
      --allow-test-changes       accept removed or edited tests
      --test                     also run the tests; a failing test fails the gate
      --test-allow E             effects the tests may use when run (console is granted)
      --no-api-changes           fail on changes to the public API of imported modules
      --no-new-warnings          fail on new warnings
      --max-files N, --max-lines N, --max-functions N
                                 fail when the change is larger than this budget
  sigra task init [options] FILE.sg       define a task: the tests that pass when it is done
      --accept NAME    an acceptance test (repeat); --goal TEXT says what the task is for
      --base REV       measure the change against this commit (default: HEAD, pinned now)
      --attempts N     checks with new code before the task stops (default: 5)
      --allow-effect E, --allow-foreign, --allow-unsafe, --allow-contract-changes, --allow-test-changes,
      --test-allow E, --max-files N, --max-lines N, --max-functions N   as for `gate`
      --task PATH      where to keep the task (default: .sigra/task.json)
  sigra task check [--json] [--task PATH] DONE (exit 0), CONTINUE (1) or STOP (3), with the
                                          reasons; each check with new code is an attempt
  sigra task show [--json] [--task PATH]  the task and its attempts
  sigra new PATH [--template cli|web|api|lib|spatial]
                                          start a project from a template (default: cli)
  sigra add NAME --path DIR | --git URL [--tag T | --branch B | --rev R]
                                          add a dependency to sigra.toml and fetch it
  sigra fetch [--update]                  fetch the git dependencies and pin them in
                                          sigra.lock; --update looks the references up again
  sigra doc [--out PATH] FILE.sg          generate Markdown API docs (types, functions, effects, contracts)
  sigra repl                              interactive native-compiled Sigra playground
  sigra doctor                            check compiler, backend, tools, cache and stdlib health
  sigra fmt [--check | --stdout] PATH...   lay out source files the one canonical way (a
                                          directory means every .sg file in it); --check
                                          changes nothing and exits 1 if a file would change
  sigra fix FILE.sg                       apply the compiler's machine-applicable fixes
  sigra repair [options] FILE.sg          find the smallest change that makes the failing tests
                                          pass, verified; prints it, or stops with where the
                                          fault probably is (exit 0 repaired or nothing to do,
                                          1 no repair found)
      --apply          write the change
      --json           the report as JSON
      --max N          try at most N candidate changes (default 300)
      --allow EFFECTS, --link ARG, --timeout SECS   as for `test`
  sigra review [options] [PATH...]        review a change with the compiler's facts: errors
                                          explained, new effects with their call paths,
                                          contracts and tests changed, tests that fail and
                                          whether they passed before, where the fault is and
                                          a verified fix (exit 0 looks good, 1 needs
                                          attention). It never edits, commits or pushes.
                                          PATH is a project directory or a FILE.sg
      --base REV       the revision to compare with (default: HEAD); for a pull request,
                       its merge base: --base $(git merge-base origin/main HEAD)
      --all            every project (sigra.toml) below the current directory that the
                       change touches
      --markdown       a pull request comment; --json for agents; --annotations for
                       GitHub Actions (the findings on the lines of the pull request)
      --markdown-file PATH   also write the Markdown report to PATH
      --max N          candidate fixes to try per program (default 100; 0 only localizes)
      --fix-time SECS  how long the search for a fix may take per program (default 120)
      --timeout SECS   stop a test that runs longer (default: the project's, or 10)
      --allow-effect E, --allow-foreign, --allow-unsafe, --allow-contract-changes,
      --allow-test-changes, --test-allow E, --no-api-changes, --no-new-warnings,
      --max-files N, --max-lines N, --max-functions N   as for `gate`
  sigra explain CODE | --list [--lang es] explain a diagnostic code (e.g. E0501)
  sigra lsp                               a language server for editors (LSP over stdin/stdout)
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
        Some("prove") => cmd_prove(&args[1..]),
        Some("explain") => cmd_explain(&args[1..]),
        Some("lsp") => cmd_lsp(&args[1..]),
        Some("effects") => cmd_effects(&args[1..]),
        Some("inspect") => cmd_inspect(&args[1..]),
        Some("symbols") => cmd_symbols(&args[1..]),
        Some("graph") => cmd_graph(&args[1..]),
        Some("impact") => cmd_impact(&args[1..]),
        Some("deadcode") => cmd_deadcode(&args[1..]),
        Some("bind") => cmd_bind(&args[1..]),
        Some("index") => cmd_index(&args[1..]),
        Some("gate") => cmd_gate(&args[1..]),
        Some("task") => cmd_task(&args[1..]),
        Some("fix") => cmd_fix(&args[1..]),
        Some("fmt") => cmd_fmt(&args[1..]),
        Some("new") => cmd_new(&args[1..]),
        Some("doc") => cmd_doc(&args[1..]),
        Some("doctor") => cmd_doctor(&args[1..]),
        Some("repl") => cmd_repl(&args[1..]),
        Some("fetch") => cmd_fetch(&args[1..]),
        Some("add") => cmd_add(&args[1..]),
        Some("repair") => cmd_repair(&args[1..]),
        Some("review") => cmd_review(&args[1..]),
        Some("build") => cmd_build(&args[1..]),
        Some("run") => cmd_run(&args[1..]),
        Some("test") => cmd_test(&args[1..]),
        Some(other) => {
            eprintln!("sigra: unknown command `{}`\n\n{}", other, USAGE);
            2
        }
    }
}

/// `sigra fmt`: lay out source files the canonical way (see `fmt.rs`).
fn cmd_fmt(args: &[String]) -> i32 {
    let (mut check, mut stdout) = (false, false);
    let mut paths: Vec<PathBuf> = Vec::new();
    for a in args {
        match a.as_str() {
            "--check" => check = true,
            "--stdout" => stdout = true,
            s if s.starts_with('-') => {
                eprintln!("sigra fmt: unknown option `{}`", s);
                return 2;
            }
            s => paths.push(PathBuf::from(s)),
        }
    }
    if check && stdout {
        eprintln!("usage: sigra fmt [--check | --stdout] PATH...");
        return 2;
    }
    if paths.is_empty() {
        // the whole project
        match crate::project::find(Path::new(".")) {
            Some(toml) => paths.push(toml.parent().map(|d| d.to_path_buf()).unwrap_or_else(|| PathBuf::from("."))),
            None => {
                eprintln!("sigra fmt: give files or directories, or run it in a project (a directory with a {})", crate::project::FILE);
                return 2;
            }
        }
    }
    fn collect(p: &Path, out: &mut Vec<PathBuf>) {
        if p.is_dir() {
            let mut entries: Vec<PathBuf> = std::fs::read_dir(p).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
            entries.sort();
            for e in entries {
                let hidden = e.file_name().and_then(|n| n.to_str()).map_or(false, |n| n.starts_with('.') || n == "target");
                if !hidden && (e.is_dir() || e.extension().map_or(false, |x| x == "sg")) {
                    collect(&e, out);
                }
            }
        } else {
            out.push(p.to_path_buf());
        }
    }
    let mut files = Vec::new();
    for p in &paths {
        collect(p, &mut files);
    }
    let (mut changed, mut failed) = (0, 0);
    for f in &files {
        let src = match std::fs::read_to_string(f) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("sigra fmt: cannot read {}: {}", f.display(), e);
                failed += 1;
                continue;
            }
        };
        let out = match crate::fmt::format(&src) {
            Ok(o) => o,
            Err(diags) => {
                // a file with syntax errors is left as it is
                for d in diags.iter().filter(|d| d.is_error()) {
                    let line = src[..(d.span.lo as usize).min(src.len())].matches('\n').count() + 1;
                    eprintln!("{}:{}: error[{}]: {}", f.display(), line, d.code, d.message);
                }
                eprintln!("sigra fmt: {} has syntax errors and was not formatted", f.display());
                failed += 1;
                continue;
            }
        };
        if stdout {
            print!("{}", out);
        } else if out != src {
            changed += 1;
            if check {
                println!("{}", f.display());
            } else if let Err(e) = std::fs::write(f, &out) {
                eprintln!("sigra fmt: cannot write {}: {}", f.display(), e);
                failed += 1;
            }
        }
    }
    if !stdout {
        let verb = if check { "would change" } else { "changed" };
        eprintln!("sigra fmt: {} file{} checked, {} {}", files.len(), if files.len() == 1 { "" } else { "s" }, changed, verb);
    }
    if failed > 0 {
        2
    } else if check && changed > 0 {
        1
    } else {
        0
    }
}

/// The entry file of a command: the source file given, or else the entry module of the project
/// (`sigra.toml`) in the current directory or above it; and that project, whose settings apply.
fn entry_file(cmd: &str, given: Option<PathBuf>) -> Result<(PathBuf, Option<crate::project::Project>), i32> {
    let start = given.as_ref().map(|f| f.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let project = match crate::project::find(&start) {
        Some(path) => match crate::project::load(&path) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("sigra {}: {}", cmd, e);
                return Err(2);
            }
        },
        None => None,
    };
    match (given, project) {
        (Some(f), p) => Ok((f, p)),
        (None, Some(p)) => Ok((p.main.clone(), Some(p))),
        (None, None) => {
            eprintln!("sigra {}: give a source file, or run it in a project (a directory with a {})", cmd, crate::project::FILE);
            Err(2)
        }
    }
}

/// Split positional arguments into the source file, if the first one is one, and the rest.
fn file_first(pos: &[String]) -> (Option<PathBuf>, Vec<String>) {
    match pos.first() {
        Some(f) if f.ends_with(".sg") || Path::new(f).is_file() => (Some(PathBuf::from(f)), pos[1..].to_vec()),
        _ => (None, pos.to_vec()),
    }
}

/// `sigra repair`: see `repair.rs`.
fn cmd_repair(args: &[String]) -> i32 {
    let usage = "usage: sigra repair [--apply] [--json] [--max N] [--allow EFFECTS] [--link ARG] [--timeout SECS] [FILE.sg]";
    let mut opts = crate::repair::Options::default();
    let (mut apply, mut json, mut file) = (false, false, None::<PathBuf>);
    let mut timeout_given = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let r: Result<(), String> = match a {
            "--apply" => {
                apply = true;
                Ok(())
            }
            "--json" => {
                json = true;
                Ok(())
            }
            "--max" => take_value(args, &mut i, a).and_then(|v| v.parse().map(|n| opts.max_candidates = n).map_err(|_| format!("`--max` takes a number, not `{}`", v))),
            "--allow" => take_value(args, &mut i, a).map(|v| opts.test.allow.extend(v.split(',').map(|e| e.trim().to_string()).filter(|e| !e.is_empty()))),
            "--link" => take_value(args, &mut i, a).map(|v| opts.test.link.push(v)),
            "--timeout" => take_value(args, &mut i, a).and_then(|v| {
                let secs: f64 = v.parse().ok().filter(|s: &f64| *s > 0.0 && s.is_finite()).ok_or_else(|| format!("`--timeout` needs a positive number of seconds, not `{}`", v))?;
                opts.test.timeout = std::time::Duration::from_secs_f64(secs);
                timeout_given = true;
                Ok(())
            }),
            s if s.starts_with('-') => Err(format!("unknown option `{}`", s)),
            s if file.is_none() => {
                file = Some(PathBuf::from(s));
                Ok(())
            }
            s => Err(format!("unexpected argument `{}`", s)),
        };
        if let Err(e) = r {
            eprintln!("sigra repair: {}\n{}", e, usage);
            return 2;
        }
        i += 1;
    }
    let (file, project) = match entry_file("repair", file) {
        Ok(x) => x,
        Err(c) => return c,
    };
    if let Some(p) = &project {
        opts.test.allow.extend(p.test_allow.iter().cloned());
        opts.test.link.splice(0..0, p.link.iter().cloned());
        if !timeout_given {
            if let Some(t) = p.test_timeout {
                opts.test.timeout = std::time::Duration::from_secs_f64(t);
            }
        }
    }
    let report = match crate::repair::repair(&file, &opts) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("sigra repair: {}", e);
            return 2;
        }
    };
    if json {
        print!("{}", report.json().to_pretty());
    } else {
        print!("{}", report.text());
    }
    match &report.outcome {
        crate::repair::Outcome::Patched { files, .. } => {
            if apply {
                for (path, text) in files {
                    if let Err(e) = std::fs::write(path, text) {
                        eprintln!("sigra repair: cannot write {}: {}", path, e);
                        return 2;
                    }
                }
                if !json {
                    println!("applied to {}", files.keys().cloned().collect::<Vec<_>>().join(", "));
                }
            } else if !json {
                println!("run again with --apply to write it");
            }
            0
        }
        crate::repair::Outcome::NothingToDo => 0,
        _ => 1,
    }
}

/// `sigra review`: see `review.rs`.
fn cmd_review(args: &[String]) -> i32 {
    use crate::review::{Options, Summary, Target};
    let usage =
        "usage: sigra review [--base REV] [--markdown | --json | --annotations] [--markdown-file PATH] [--all] [--max N] [--fix-time SECS] [--timeout SECS] [policy flags as for `gate`] [PATH...]";
    let mut opts = Options::default();
    let (mut format, mut markdown_file, mut all, mut timeout) = ("text", None::<PathBuf>, false, None::<f64>);
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let r: Result<(), String> = match a {
            "--json" | "--markdown" | "--annotations" => {
                format = &a[2..];
                Ok(())
            }
            "--markdown-file" => take_value(args, &mut i, a).map(|v| markdown_file = Some(PathBuf::from(v))),
            "--all" => {
                all = true;
                Ok(())
            }
            "--base" => take_value(args, &mut i, a).map(|v| opts.base = v),
            "--max" => take_value(args, &mut i, a).and_then(|v| v.parse().map(|n| opts.max_candidates = n).map_err(|_| format!("`--max` takes a number, not `{}`", v))),
            "--fix-time" => take_value(args, &mut i, a).and_then(|v| seconds(a, &v)).map(|s| opts.fix_time = std::time::Duration::from_secs_f64(s)),
            "--timeout" => take_value(args, &mut i, a).and_then(|v| seconds(a, &v)).map(|s| timeout = Some(s)),
            s if s.starts_with('-') => policy_option(args, &mut i, s, &mut opts.policy).unwrap_or_else(|| Err(format!("unknown option `{}`", s))),
            s => {
                paths.push(PathBuf::from(s));
                Ok(())
            }
        };
        if let Err(e) = r {
            eprintln!("sigra review: {}\n{}", e, usage);
            return 2;
        }
        i += 1;
    }
    if let Err(e) = known_effects(&opts.policy) {
        eprintln!("sigra review: {}", e);
        return 2;
    }
    if all && !paths.is_empty() {
        eprintln!("sigra review: give either --all or paths, not both\n{}", usage);
        return 2;
    }
    let mut tests = crate::testing::Options::default();
    tests.allow.extend(opts.policy.test_allow.iter().cloned());
    if let Some(s) = timeout {
        tests.timeout = std::time::Duration::from_secs_f64(s);
    }
    // a project's tests run as `sigra test` runs them there
    let of_project = |p: &crate::project::Project| {
        let mut t = tests.clone();
        t.allow.extend(p.test_allow.iter().cloned());
        t.link.splice(0..0, p.link.iter().cloned());
        if let (None, Some(s)) = (timeout, p.test_timeout) {
            t.timeout = std::time::Duration::from_secs_f64(s);
        }
        Target { name: p.name.clone(), entry: p.main.clone(), test: t }
    };
    let load = |toml: &Path| crate::project::load(toml).map(|p| of_project(&p));
    let mut targets: Vec<(String, Result<Target, String>)> = Vec::new();
    let mut unchanged = Vec::new();
    if all {
        match crate::review::projects(&opts.base) {
            Ok((touched, untouched)) => {
                for f in touched {
                    let dir = f.parent().map(|d| d.display().to_string()).filter(|d| !d.is_empty()).unwrap_or_else(|| ".".into());
                    targets.push((dir, load(&f)));
                }
                unchanged = untouched.iter().map(|f| f.parent().map(|d| d.display().to_string()).filter(|d| !d.is_empty()).unwrap_or_else(|| ".".into())).collect();
            }
            Err(e) => {
                eprintln!("sigra review: {}", e);
                return 2;
            }
        }
    } else if paths.is_empty() {
        match entry_file("review", None) {
            Ok((_, Some(p))) => targets.push((p.name.clone(), Ok(of_project(&p)))),
            Ok((f, None)) => targets.push((f.display().to_string(), Ok(Target { name: f.display().to_string(), entry: f, test: tests.clone() }))),
            Err(c) => return c,
        }
    } else {
        for p in paths {
            let shown = p.display().to_string();
            if p.is_dir() || p.file_name().map_or(false, |n| n == crate::project::FILE) {
                let toml = if p.is_dir() { p.join(crate::project::FILE) } else { p.clone() };
                let t = if toml.is_file() { load(&toml) } else { Err(format!("{} has no {}", shown, crate::project::FILE)) };
                targets.push((shown, t));
            } else {
                // a source file; in a project, its tests run with the project's settings
                let mut t = Target { name: shown.clone(), entry: p.clone(), test: tests.clone() };
                if let Some(Ok(proj)) = crate::project::find(p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."))).map(|f| crate::project::load(&f)) {
                    let same = |a: &Path, b: &Path| std::fs::canonicalize(a).ok().zip(std::fs::canonicalize(b).ok()).map_or(false, |(a, b)| a == b);
                    let name = if same(&proj.main, &p) { proj.name.clone() } else { shown.clone() };
                    t = Target { name, ..of_project(&proj) };
                    t.entry = p.clone();
                }
                let t = if p.is_file() { Ok(t) } else { Err(format!("cannot read {}", shown)) };
                targets.push((shown, t));
            }
        }
    }
    let mut items = Vec::new();
    for (name, target) in targets {
        let item = target.and_then(|t| {
            eprintln!("sigra review: reviewing {} ({})", t.name, t.entry.display());
            crate::review::review(&t, &opts)
        });
        let name = item.as_ref().map(|rv| rv.name.clone()).unwrap_or(name);
        items.push((name, item));
    }
    // a full commit id is shown short, as git shows it
    let base = if opts.base.len() == 40 && opts.base.chars().all(|c| c.is_ascii_hexdigit()) { opts.base[..12].to_string() } else { opts.base.clone() };
    let summary = Summary { base, items, unchanged };
    if let Some(path) = &markdown_file {
        if let Err(e) = std::fs::write(path, summary.markdown()) {
            eprintln!("sigra review: cannot write {}: {}", path.display(), e);
            return 2;
        }
    }
    match format {
        "json" => print!("{}", summary.json().to_pretty()),
        "markdown" => print!("{}", summary.markdown()),
        "annotations" => print!("{}", summary.annotations()),
        _ => print!("{}", summary.text()),
    }
    if summary.looks_good() {
        0
    } else {
        1
    }
}

/// `sigra new PATH`: a project with `sigra.toml`, `src/main.sg` and a `.gitignore`.
/// The project file in the current directory or above it.
fn current_project(cmd: &str) -> Result<PathBuf, i32> {
    crate::project::find(Path::new(".")).ok_or_else(|| {
        eprintln!("sigra {}: run it in a project (a directory with a {}, made by `sigra new`)", cmd, crate::project::FILE);
        2
    })
}

fn run_fetch(toml: &Path, update: bool) -> i32 {
    let root = toml.parent().unwrap_or(Path::new("."));
    match crate::packages::fetch(root, update) {
        Ok(done) => {
            for f in &done {
                match &f.commit {
                    Some(c) => println!("{:<16} {}  {}{}", f.name, &c[..c.len().min(12)], f.source, if f.changed { "  (checked out)" } else { "" }),
                    None => println!("{:<16} {:<12}  {}", f.name, "", f.source),
                }
            }
            if done.is_empty() {
                println!("sigra fetch: the project has no dependencies");
            }
            0
        }
        Err(e) => {
            eprintln!("sigra fetch: {}", e);
            1
        }
    }
}

fn cmd_fetch(args: &[String]) -> i32 {
    let mut update = false;
    for a in args {
        match a.as_str() {
            "--update" => update = true,
            other => {
                eprintln!("sigra fetch: unknown argument `{}` (usage: sigra fetch [--update])", other);
                return 2;
            }
        }
    }
    match current_project("fetch") {
        Ok(toml) => run_fetch(&toml, update),
        Err(c) => c,
    }
}

fn cmd_add(args: &[String]) -> i32 {
    let usage = "usage: sigra add NAME --path DIR | sigra add NAME --git URL [--tag T | --branch B | --rev R]";
    let mut name = None;
    let mut fields: Vec<(&str, String)> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let key = match a {
            "--path" => "path",
            "--git" => "git",
            "--tag" => "tag",
            "--branch" => "branch",
            "--rev" => "rev",
            _ if !a.starts_with("--") && name.is_none() => {
                name = Some(a.to_string());
                i += 1;
                continue;
            }
            _ => {
                eprintln!("sigra add: unexpected `{}` ({})", a, usage);
                return 2;
            }
        };
        let Some(v) = args.get(i + 1) else {
            eprintln!("sigra add: `{}` needs a value ({})", a, usage);
            return 2;
        };
        fields.push((key, v.clone()));
        i += 2;
    }
    let Some(name) = name else {
        eprintln!("sigra add: give the dependency's name ({})", usage);
        return 2;
    };
    let toml = match current_project("add") {
        Ok(t) => t,
        Err(c) => return c,
    };
    // a path is written relative to the project, as the user would write it
    if let Some(f) = fields.iter_mut().find(|(k, _)| *k == "path") {
        let given = PathBuf::from(&f.1);
        let abs = if given.is_absolute() { given } else { std::env::current_dir().unwrap_or_default().join(given) };
        let root = std::fs::canonicalize(toml.parent().unwrap_or(Path::new("."))).unwrap_or_default();
        if let Ok(abs) = std::fs::canonicalize(&abs) {
            f.1 = relative(&abs, &root).display().to_string();
        }
    }
    if let Err(e) = crate::packages::add_to_project(&toml, &name, &fields) {
        eprintln!("sigra add: {}", e);
        return 1;
    }
    println!("sigra add: added `{}` to {}", name, toml.display());
    let code = run_fetch(&toml, false);
    if code != 0 {
        eprintln!("sigra add: the dependency is in {}, but fetching it failed; fix it and run `sigra fetch`", crate::project::FILE);
    }
    code
}

/// `to` written relative to the directory `from` (both absolute).
fn relative(to: &Path, from: &Path) -> PathBuf {
    let a: Vec<_> = to.components().collect();
    let b: Vec<_> = from.components().collect();
    let common = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    let mut out = PathBuf::new();
    for _ in common..b.len() {
        out.push("..");
    }
    for c in &a[common..] {
        out.push(c);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

fn cmd_new(args: &[String]) -> i32 {
    let mut dir: Option<String> = None;
    let mut template = "cli".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--template" | "-t" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("sigra new: --template needs a value (cli, web, api, lib, spatial)");
                    return 2;
                }
                template = args[i].clone();
            }
            s if s.starts_with('-') => {
                eprintln!("sigra new: unknown option `{}`\nusage: sigra new PATH [--template cli|web|api|lib|spatial]", s);
                return 2;
            }
            s => {
                if dir.is_some() {
                    eprintln!("usage: sigra new PATH [--template cli|web|api|lib|spatial]");
                    return 2;
                }
                dir = Some(s.to_string());
            }
        }
        i += 1;
    }
    let Some(dir) = dir else {
        eprintln!("usage: sigra new PATH [--template cli|web|api|lib|spatial]");
        return 2;
    };
    match crate::project::create_with_template(Path::new(&dir), &template) {
        Ok(made) => {
            for f in &made {
                eprintln!("sigra: created {}", f.display());
            }
            eprintln!("sigra: build and run it with `cd {} && sigra run`; test it with `sigra test`", dir);
            0
        }
        Err(e) => {
            eprintln!("sigra new: {}", e);
            2
        }
    }
}

/// `sigra doctor`: check compiler, backend toolchain, optional tools, cache and stdlib modules.
fn cmd_doctor(_args: &[String]) -> i32 {
    fn probe(cmd: &str, flag: &str) -> String {
        match std::process::Command::new(cmd).arg(flag).output() {
            Ok(out) => {
                let text = String::from_utf8_lossy(&out.stdout);
                let alt = String::from_utf8_lossy(&out.stderr);
                let line = text.lines().chain(alt.lines()).find(|l| !l.trim().is_empty()).unwrap_or("ok");
                line.trim().to_string()
            }
            Err(_) => "not found".to_string(),
        }
    }
    let cc = toolchain::cc();
    let cc_ver = probe(&cc, "--version");
    let cc_ok = cc_ver != "not found";
    println!("Lina Sigra {} — environment doctor", VERSION);
    println!("  backend ({}): {}", cc, cc_ver);
    println!("  runtime:     {}", match toolchain::runtime_object() {
        Ok(p) => format!("ready ({})", p.display()),
        Err(e) => format!("error ({})", e),
    });
    println!("  valgrind:    {}", probe("valgrind", "--version"));
    println!("  z3 (verum):  {}", probe("z3", "--version"));
    println!("  node:        {}", probe("node", "--version"));
    let mods: Vec<&str> = crate::semantic::collect::STD_MODULES.iter().map(|(n, _)| *n).collect();
    println!("  stdlib:      prelude + std.{{{}}}", mods.join(", "));
    println!("  templates:   cli, web (adaptive UI), api, lib, spatial");
    if cc_ok { 0 } else { 1 }
}

/// `sigra doc [--out PATH] FILE.sg`: generate Markdown API documentation from the checked AST.
fn cmd_doc(args: &[String]) -> i32 {
    let mut out_path: Option<PathBuf> = None;
    let mut file: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("sigra doc: --out needs a path");
                    return 2;
                }
                out_path = Some(PathBuf::from(&args[i]));
            }
            s if s.starts_with('-') => {
                eprintln!("sigra doc: unknown option `{}`", s);
                return 2;
            }
            s => file = Some(PathBuf::from(s)),
        }
        i += 1;
    }
    let (path, _) = match entry_file("doc", file) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let mut diags = Diags::default();
    let mut loader = FsLoader;
    let prog = match crate::semantic::analyze_as(&path, &mut loader, &mut diags, false) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("sigra doc: {}", e);
            return 2;
        }
    };
    use std::fmt::Write as _;
    let mut md = String::new();
    let title = path.file_stem().and_then(|s| s.to_str()).unwrap_or("module");
    let _ = writeln!(md, "# API Reference: `{}`\n", title);
    let _ = writeln!(md, "Generated by `sigra doc` (Lina Sigra {}).\n", VERSION);

    let mut has_types = false;
    for a in &prog.adts {
        if prog.module(a.module).is_library() {
            continue;
        }
        if !has_types {
            let _ = writeln!(md, "## Types\n");
            has_types = true;
        }
        let g = &a.generics;
        let vis = if a.is_pub { "pub " } else { "" };
        match &a.kind {
            crate::semantic::types::AdtKind::Struct(fields) => {
                let _ = writeln!(md, "### `{}struct {}`\n", vis, a.name);
                if !fields.is_empty() {
                    let _ = writeln!(md, "| Field | Type | Visibility |\n|---|---|---|");
                    for f in fields {
                        let _ = writeln!(md, "| `{}` | `{}` | {} |", f.name, prog.display(&f.ty, g), if f.is_pub { "pub" } else { "private" });
                    }
                    let _ = writeln!(md);
                }
            }
            crate::semantic::types::AdtKind::Enum(vs) => {
                let _ = writeln!(md, "### `{}enum {}`\n", vis, a.name);
                for v in vs {
                    if v.fields.is_empty() {
                        let _ = writeln!(md, "- `{}`", v.name);
                    } else {
                        let fs: Vec<String> = v.fields.iter().map(|t| prog.display(t, g)).collect();
                        let _ = writeln!(md, "- `{}({})`", v.name, fs.join(", "));
                    }
                }
                let _ = writeln!(md);
            }
        }
    }

    let mut has_fns = false;
    for f in &prog.fns {
        if !f.is_user() || prog.module(f.module).is_library() || f.is_test {
            continue;
        }
        if !has_fns {
            let _ = writeln!(md, "## Functions\n");
            has_fns = true;
        }
        let vis = if f.is_pub { "pub " } else { "" };
        let g = &f.generics;
        let params: Vec<String> = f
            .params
            .iter()
            .map(|p| {
                let m = match p.mode {
                    crate::frontend::ast::ParamMode::Borrow => "",
                    crate::frontend::ast::ParamMode::Mut => "mut ",
                    crate::frontend::ast::ParamMode::Own => "own ",
                };
                format!("{}{}: {}", m, p.name, prog.display(&p.ty, g))
            })
            .collect();
        let ret = prog.display(&f.ret, g);
        let eff = if f.effects.is_empty() {
            String::new()
        } else {
            format!(" uses {}", f.effects.join(", "))
        };
        let _ = writeln!(md, "- `{}fn {}({}) -> {}{}`", vis, f.name, params.join(", "), ret, eff);
    }

    if let Some(out) = out_path {
        if let Err(e) = std::fs::write(&out, &md) {
            eprintln!("sigra doc: cannot write {}: {}", out.display(), e);
            return 2;
        }
        eprintln!("sigra: wrote {}", out.display());
    } else {
        print!("{}", md);
    }
    0
}

/// `sigra repl`: interactive native-compiled Sigra playground.
fn cmd_repl(_args: &[String]) -> i32 {
    use std::io::{self, BufRead, Write};
    println!("Lina Sigra {} REPL — native compiled (:help, :reset, :quit)", VERSION);
    let mut imports: Vec<String> = Vec::new();
    let mut defs: Vec<String> = Vec::new();
    let mut stmts: Vec<String> = Vec::new();
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    let tmp_dir = std::env::temp_dir().join(format!("sigra-repl-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let src_path = tmp_dir.join("repl.sg");
    let exe_path = tmp_dir.join("repl_bin");

    loop {
        print!("sigra> ");
        let _ = io::stdout().flush();
        let Some(Ok(raw)) = lines.next() else {
            break;
        };
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        match line {
            ":quit" | ":q" | "exit" => break,
            ":reset" => {
                imports.clear();
                defs.clear();
                stmts.clear();
                println!("(session reset)");
                continue;
            }
            ":help" | ":h" => {
                println!("Enter any Sigra expression, let/var binding, import, or fn/struct/enum definition.");
                println!("Commands: :help, :reset, :quit");
                continue;
            }
            _ => {}
        }
        let is_import = line.starts_with("import ");
        let is_def = line.starts_with("fn ") || line.starts_with("pub fn ") || line.starts_with("struct ") || line.starts_with("enum ") || line.starts_with("const ");
        let is_stmt = line.starts_with("let ") || line.starts_with("var ") || line.starts_with("println(") || line.starts_with("print(") || line.starts_with("for ") || line.starts_with("while ");

        let mut trial_imports = imports.clone();
        let mut trial_defs = defs.clone();
        let mut trial_stmts = stmts.clone();
        if is_import {
            trial_imports.push(line.to_string());
        } else if is_def {
            trial_defs.push(line.to_string());
        } else if is_stmt {
            trial_stmts.push(line.to_string());
        } else {
            trial_stmts.push(format!("println({})", line));
        }

        let mut program = String::new();
        for im in &trial_imports {
            program.push_str(im);
            program.push('\n');
        }
        for d in &trial_defs {
            program.push_str(d);
            program.push('\n');
        }
        program.push_str("fn main() uses console, clock, env, fs.read {\n");
        for st in &trial_stmts {
            program.push_str("    ");
            program.push_str(st);
            program.push('\n');
        }
        program.push_str("}\n");

        if std::fs::write(&src_path, &program).is_err() {
            eprintln!("repl: failed to write scratch file");
            continue;
        }
        let mut diags = Diags::default();
        let mut loader = FsLoader;
        let Ok(prog) = analyze(&src_path, &mut loader, &mut diags) else {
            eprintln!("repl: analysis failed");
            continue;
        };
        if diags.has_errors() {
            for d in &diags.list {
                eprintln!("{}", crate::diag::render(&prog.sources, d));
            }
            continue;
        }
        let mut ir = crate::ir::lower::lower_program(&prog);
        crate::optimizer::optimize(&mut ir);
        let ll = llvm::emit(&ir);
        if let Err(e) = toolchain::link(&ll, &exe_path, toolchain::OptLevel::Debug, &[]) {
            eprintln!("repl build error: {}", e);
            continue;
        }
        match std::process::Command::new(&exe_path).output() {
            Ok(out) => {
                if !out.stdout.is_empty() {
                    print!("{}", String::from_utf8_lossy(&out.stdout));
                }
                if !out.stderr.is_empty() {
                    eprint!("{}", String::from_utf8_lossy(&out.stderr));
                }
                // Persist imports, defs, and bindings; don't re-run one-off prints next turn.
                if is_import {
                    imports = trial_imports;
                } else if is_def {
                    defs = trial_defs;
                } else if line.starts_with("let ") || line.starts_with("var ") {
                    stmts = trial_stmts;
                }
            }
            Err(e) => eprintln!("repl exec error: {}", e),
        }
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
    0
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

/// Analysis for the code intelligence commands: the diagnostics `sigra check` would report, and
/// the program as far as it could be analysed even when it has errors. The flag says whether
/// analysis completed without errors.
pub fn analyze_for_tools(path: &Path) -> Result<(Program, Diags, bool), i32> {
    let mut diags = Diags::default();
    let mut loader = FsLoader;
    let (prog, complete) = match crate::semantic::analyze_tolerant(path, &mut loader, &mut diags) {
        Ok(x) => x,
        Err(msg) => {
            eprintln!("sigra: {}", msg);
            return Err(2);
        }
    };
    if complete {
        for w in crate::agent::unused_warnings(&prog) {
            diags.push(w);
        }
    }
    diags.list.sort_by_key(|d| (d.span.file, d.span.lo));
    Ok((prog, diags, complete))
}

fn incomplete_note(file: &Path, complete: bool) {
    if !complete {
        eprintln!("sigra: note: {} has errors, so this may be incomplete; see `sigra check {}`", file.display(), file.display());
    }
}

/// Split arguments into flags (checked against `known`) and positional arguments.
fn flags_and_args(cmd: &str, args: &[String], known: &[&str]) -> Result<(Vec<String>, Vec<String>), i32> {
    let (mut flags, mut pos) = (Vec::new(), Vec::new());
    for a in args {
        if a.starts_with("--") {
            if !known.contains(&a.as_str()) {
                eprintln!("sigra {}: unknown option `{}`", cmd, a);
                return Err(2);
            }
            flags.push(a.clone());
        } else {
            pos.push(a.clone());
        }
    }
    Ok((flags, pos))
}

fn cmd_symbols(args: &[String]) -> i32 {
    let (flags, pos) = match flags_and_args("symbols", args, &["--json"]) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let (given, rest) = file_first(&pos);
    if rest.len() > 1 {
        eprintln!("usage: sigra symbols [--json] [FILE.sg] [QUERY]");
        return 2;
    }
    let file = match entry_file("symbols", given) {
        Ok((f, _)) => f,
        Err(c) => return c,
    };
    let (prog, _, complete) = match analyze_for_tools(&file) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let model = crate::intel::Model::build(&prog, &file, complete);
    let query = rest.first().map(|s| s.as_str());
    if flags.iter().any(|f| f == "--json") {
        print!("{}", model.symbols_json(query).to_pretty());
    } else {
        print!("{}", model.symbols_text(query));
    }
    incomplete_note(&file, complete);
    0
}

fn cmd_graph(args: &[String]) -> i32 {
    let (flags, pos) = match flags_and_args("graph", args, &["--json", "--dot"]) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let (given, rest) = file_first(&pos);
    if !rest.is_empty() || flags.len() > 1 {
        eprintln!("usage: sigra graph [--json | --dot] [FILE.sg]");
        return 2;
    }
    let file = match entry_file("graph", given) {
        Ok((f, _)) => f,
        Err(c) => return c,
    };
    let (prog, _, complete) = match analyze_for_tools(&file) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let model = crate::intel::Model::build(&prog, &file, complete);
    match flags.first().map(|s| s.as_str()) {
        Some("--json") => print!("{}", model.graph_json().to_pretty()),
        Some(_) => print!("{}", model.graph_dot()),
        None => print!("{}", model.graph_text()),
    }
    incomplete_note(&file, complete);
    0
}

fn cmd_impact(args: &[String]) -> i32 {
    let (flags, pos) = match flags_and_args("impact", args, &["--json"]) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let (given, rest) = file_first(&pos);
    if rest.len() != 1 {
        eprintln!("usage: sigra impact [--json] [FILE.sg] NAME");
        return 2;
    }
    let file = match entry_file("impact", given) {
        Ok((f, _)) => f,
        Err(c) => return c,
    };
    let (prog, _, complete) = match analyze_for_tools(&file) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let model = crate::intel::Model::build(&prog, &file, complete);
    match model.find(&rest[0]) {
        Ok(sym) => {
            print!("{}", model.impact(sym, flags.iter().any(|f| f == "--json")));
            incomplete_note(&file, complete);
            0
        }
        Err(msg) => {
            eprintln!("sigra impact: {}", msg);
            incomplete_note(&file, complete);
            1
        }
    }
}

/// `sigra bind HEADER.h [-o OUT.sg] [-I DIR] [-D NAME] [-- CLANG ARGS]`: Sigra Bridge
/// declarations from a C header.
fn cmd_bind(args: &[String]) -> i32 {
    let usage = "usage: sigra bind HEADER.h [-o OUT.sg] [--all] [-I DIR] [-D NAME[=VALUE]] [-- MORE CLANG ARGUMENTS]\n  --all  also bind what the headers it includes declare";
    let (mut header, mut out, mut clang, mut all) = (None::<PathBuf>, None::<PathBuf>, Vec::<String>::new(), false);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let r: Result<(), String> = match a {
            "--" => {
                clang.extend(args[i + 1..].iter().cloned());
                break;
            }
            "-o" => take_value(args, &mut i, a).map(|v| out = Some(PathBuf::from(v))),
            "--all" => {
                all = true;
                Ok(())
            }
            "-I" | "-D" => take_value(args, &mut i, a).map(|v| clang.push(format!("{}{}", a, v))),
            s if s.starts_with("-I") || s.starts_with("-D") => {
                clang.push(s.to_string());
                Ok(())
            }
            s if s.starts_with('-') => Err(format!("unknown option `{}`", s)),
            s if header.is_none() => {
                header = Some(PathBuf::from(s));
                Ok(())
            }
            s => Err(format!("unexpected argument `{}`", s)),
        };
        if let Err(e) = r {
            eprintln!("sigra: {}\n{}", e, usage);
            return 2;
        }
        i += 1;
    }
    let Some(header) = header else {
        eprintln!("{}", usage);
        return 2;
    };
    let bindings = match crate::bind::read(&header, &clang, all) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("sigra: {}", e);
            return 1;
        }
    };
    let text = crate::bind::render(&bindings);
    let bound = bindings.functions.iter().filter(|f| f.result.is_ok()).count();
    let skipped = bindings.functions.len() - bound;
    match out {
        Some(p) => {
            if let Err(e) = std::fs::write(&p, &text) {
                eprintln!("sigra: cannot write {}: {}", p.display(), e);
                return 1;
            }
            eprintln!("sigra: wrote {} ({} functions bound, {} skipped, {} structs, {} constants)", p.display(), bound, skipped, bindings.structs.len(), bindings.constants.len());
        }
        None => print!("{}", text),
    }
    0
}

fn cmd_deadcode(args: &[String]) -> i32 {
    let usage = "usage: sigra deadcode [--json] [--min high|medium|low] FILE.sg";
    let (mut json, mut min, mut file) = (false, "low".to_string(), None::<PathBuf>);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let r: Result<(), String> = match a {
            "--json" => {
                json = true;
                Ok(())
            }
            "--min" => take_value(args, &mut i, a).and_then(|v| {
                if matches!(v.as_str(), "high" | "medium" | "low") {
                    min = v;
                    Ok(())
                } else {
                    Err(format!("`--min` takes high, medium or low, not `{}`", v))
                }
            }),
            s if s.starts_with("--") => Err(format!("unknown option `{}`", s)),
            s if file.is_none() => {
                file = Some(PathBuf::from(s));
                Ok(())
            }
            s => Err(format!("unexpected argument `{}`", s)),
        };
        if let Err(e) = r {
            eprintln!("sigra deadcode: {}\n{}", e, usage);
            return 2;
        }
        i += 1;
    }
    let file = match entry_file("deadcode", file) {
        Ok((f, _)) => f,
        Err(c) => return c,
    };
    let (prog, _, complete) = match analyze_for_tools(&file) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let model = crate::intel::Model::build(&prog, &file, complete);
    let all = crate::deadcode::find(&model);
    let shown = crate::deadcode::at_least(&all, &min);
    if json {
        print!("{}", crate::deadcode::json(&model, &shown).to_pretty());
    } else {
        print!("{}", crate::deadcode::text(&model, &shown));
    }
    incomplete_note(&file, complete);
    0
}

fn cmd_index(args: &[String]) -> i32 {
    let mut out: Option<String> = None;
    let mut check = false;
    let mut file: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => match take_value(args, &mut i, "--out") {
                Ok(v) => out = Some(v),
                Err(e) => {
                    eprintln!("sigra index: {}", e);
                    return 2;
                }
            },
            "--check" => check = true,
            s if s.starts_with("--") => {
                eprintln!("sigra index: unknown option `{}`", s);
                return 2;
            }
            s => {
                if file.is_some() {
                    eprintln!("usage: sigra index [--out PATH] [--check] FILE.sg");
                    return 2;
                }
                file = Some(PathBuf::from(s));
            }
        }
        i += 1;
    }
    let file = match entry_file("index", file) {
        Ok((f, _)) => f,
        Err(c) => return c,
    };
    let (prog, diags, complete) = match analyze_for_tools(&file) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let model = crate::intel::Model::build(&prog, &file, complete);
    let text = model.index_json(&diags).to_pretty();
    if out.as_deref() == Some("-") {
        if check {
            eprintln!("sigra index: `--check` needs an index file, not `--out -`");
            return 2;
        }
        print!("{}", text);
        return 0;
    }
    let path = match out {
        Some(p) => PathBuf::from(p),
        None => file.parent().unwrap_or(Path::new("")).join(".sigra").join("index.json"),
    };
    if check {
        return match std::fs::read_to_string(&path) {
            Err(_) => {
                eprintln!("sigra: there is no index at {}; create it with `sigra index {}`", path.display(), file.display());
                1
            }
            Ok(old) if old == text => {
                eprintln!("sigra: {} is up to date", path.display());
                0
            }
            Ok(old) => {
                let changed: Vec<String> = model.file_hashes().into_iter().filter(|(_, h)| !old.contains(h.as_str())).map(|(p, _)| p).collect();
                if changed.is_empty() {
                    eprintln!("sigra: {} is out of date (the program or the compiler changed); run `sigra index {}`", path.display(), file.display());
                } else {
                    eprintln!("sigra: {} is out of date: {} changed; run `sigra index {}`", path.display(), changed.join(", "), file.display());
                }
                1
            }
        };
    }
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            if let Err(e) = std::fs::create_dir_all(dir) {
                eprintln!("sigra index: cannot create {}: {}", dir.display(), e);
                return 2;
            }
        }
    }
    if let Err(e) = std::fs::write(&path, &text) {
        eprintln!("sigra index: cannot write {}: {}", path.display(), e);
        return 2;
    }
    let calls: usize = model.calls.values().map(|v| v.len()).sum();
    eprintln!("sigra: wrote {} ({} symbols, {} calls)", path.display(), model.symbols.len(), calls);
    incomplete_note(&file, complete);
    0
}

fn cmd_test(args: &[String]) -> i32 {
    let usage = "usage: sigra test [--json] [--filter TEXT] [--allow EFFECTS | --allow-all] [--timeout SECS] [--link ARG] FILE.sg";
    let mut opts = crate::testing::Options::default();
    let (mut json, mut file) = (false, None::<PathBuf>);
    let mut timeout_given = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let r: Result<(), String> = match a {
            "--json" => {
                json = true;
                Ok(())
            }
            "--filter" => take_value(args, &mut i, a).map(|v| opts.filter = Some(v)),
            "--allow" => take_value(args, &mut i, a).map(|v| opts.allow.extend(v.split(',').map(|e| e.trim().to_string()).filter(|e| !e.is_empty()))),
            "--allow-all" => {
                opts.allow_all = true;
                Ok(())
            }
            "--timeout" => take_value(args, &mut i, a).and_then(|v| {
                let secs: f64 = v.parse().ok().filter(|s: &f64| *s > 0.0 && s.is_finite()).ok_or_else(|| format!("`--timeout` needs a positive number of seconds, not `{}`", v))?;
                opts.timeout = std::time::Duration::from_secs_f64(secs);
                timeout_given = true;
                Ok(())
            }),
            "--link" => take_value(args, &mut i, a).map(|v| opts.link.push(v)),
            s if s.starts_with("--") => Err(format!("unknown option `{}`", s)),
            s => {
                if file.is_some() {
                    Err("only one source file can be given".into())
                } else {
                    file = Some(PathBuf::from(s));
                    Ok(())
                }
            }
        };
        if let Err(e) = r {
            eprintln!("sigra test: {}\n{}", e, usage);
            return 2;
        }
        i += 1;
    }
    let (file, project) = match entry_file("test", file) {
        Ok(x) => x,
        Err(c) => return c,
    };
    if let Some(p) = &project {
        opts.allow.extend(p.test_allow.iter().cloned());
        opts.link.splice(0..0, p.link.iter().cloned());
        if !timeout_given {
            if let Some(t) = p.test_timeout {
                opts.timeout = std::time::Duration::from_secs_f64(t);
            }
        }
    }
    for e in &opts.allow {
        if !crate::semantic::types::KNOWN_EFFECTS.contains(&e.as_str()) {
            eprintln!("sigra test: unknown effect `{}` in --allow", e);
            return 2;
        }
    }
    let (prog, diags) = match analyze_quiet(&file) {
        Ok(x) => x,
        Err(c) => return c,
    };
    if diags.has_errors() {
        if json {
            let list = crate::intel::Json::Arr(
                diags
                    .list
                    .iter()
                    .filter(|d| d.is_error())
                    .map(|d| {
                        let (f, l, c) = prog.sources.location(d.span);
                        crate::intel::Json::obj(vec![
                            ("code", crate::intel::Json::str(d.code)),
                            ("message", crate::intel::Json::str(&d.message)),
                            ("file", crate::intel::Json::str(f)),
                            ("line", crate::intel::Json::Int(l as i64)),
                            ("column", crate::intel::Json::Int(c as i64)),
                        ])
                    })
                    .collect(),
            );
            let doc = crate::intel::Json::obj(vec![
                ("version", crate::intel::Json::Int(crate::intel::FORMAT_VERSION)),
                ("file", crate::intel::Json::str(file.display().to_string())),
                ("compiled", crate::intel::Json::Bool(false)),
                ("verdict", crate::intel::Json::str("fail")),
                ("errors", list),
            ]);
            print!("{}", doc.to_pretty());
        } else {
            let lang = crate::locale::Lang::from_env();
            for d in diags.list.iter().filter(|d| d.is_error()) {
                eprint!("{}", crate::diag::render_in(&prog.sources, d, lang));
                eprintln!();
            }
            eprintln!("sigra test: the program does not compile, so its tests cannot run");
        }
        return 1;
    }
    match crate::testing::run(&prog, &file, &opts) {
        Ok(report) => {
            if json {
                print!("{}", report.json().to_pretty());
            } else {
                print!("{}", report.text());
            }
            if report.passed() {
                0
            } else {
                1
            }
        }
        Err(e) => {
            eprintln!("sigra test: {}", e);
            2
        }
    }
}

fn cmd_task(args: &[String]) -> i32 {
    let usage = "usage: sigra task init --accept NAME [options] FILE.sg | sigra task check [--json] [--task PATH] | sigra task show [--json] [--task PATH]";
    let Some(sub) = args.first().map(|s| s.as_str()) else {
        eprintln!("{}", usage);
        return 2;
    };
    let rest = &args[1..];
    let mut task_path = PathBuf::from(".sigra/task.json");
    let mut json = false;
    let mut file: Option<PathBuf> = None;
    let mut opts = crate::task::InitOptions::default();
    opts.task.max_attempts = crate::task::DEFAULT_ATTEMPTS;
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_str();
        let number = |v: String| -> Result<usize, String> { v.parse::<usize>().map_err(|_| format!("`{}` needs a whole number, not `{}`", a, v)) };
        let effects = |v: String| -> Vec<String> { v.split(',').map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect() };
        let r: Result<(), String> = match (sub, a) {
            (_, "--task") => take_value(rest, &mut i, a).map(|v| task_path = PathBuf::from(v)),
            ("check" | "show", "--json") => {
                json = true;
                Ok(())
            }
            ("init", "--accept") => take_value(rest, &mut i, a).map(|v| opts.accept.push(v)),
            ("init", "--goal") => take_value(rest, &mut i, a).map(|v| opts.goal = v),
            ("init", "--base") => take_value(rest, &mut i, a).map(|v| opts.base = Some(v)),
            ("init", "--attempts") => take_value(rest, &mut i, a).and_then(number).and_then(|n| {
                if n == 0 {
                    Err("`--attempts` must be at least 1".into())
                } else {
                    opts.task.max_attempts = n as i64;
                    Ok(())
                }
            }),
            ("init", "--allow-effect") => take_value(rest, &mut i, a).map(|v| opts.task.allow_effects.extend(effects(v))),
            ("init", "--test-allow") => take_value(rest, &mut i, a).map(|v| opts.task.test_effects.extend(effects(v))),
            ("init", "--allow-foreign") => {
                opts.task.allow_foreign = true;
                Ok(())
            }
            ("init", "--allow-unsafe") => {
                opts.task.allow_unsafe = true;
                Ok(())
            }
            ("init", "--allow-contract-changes") => {
                opts.task.allow_contract_changes = true;
                Ok(())
            }
            ("init", "--allow-test-changes") => {
                opts.task.allow_test_changes = true;
                Ok(())
            }
            ("init", "--max-files") => take_value(rest, &mut i, a).and_then(number).map(|n| opts.task.max_files = Some(n)),
            ("init", "--max-lines") => take_value(rest, &mut i, a).and_then(number).map(|n| opts.task.max_lines = Some(n)),
            ("init", "--max-functions") => take_value(rest, &mut i, a).and_then(number).map(|n| opts.task.max_functions = Some(n)),
            (_, s) if s.starts_with("--") => Err(format!("unknown option `{}` for `sigra task {}`", s, sub)),
            ("init", s) if file.is_none() => {
                file = Some(PathBuf::from(s));
                Ok(())
            }
            (_, s) => Err(format!("unexpected argument `{}`", s)),
        };
        if let Err(e) = r {
            eprintln!("sigra task: {}\n{}", e, usage);
            return 2;
        }
        i += 1;
    }
    for e in opts.task.allow_effects.iter().chain(opts.task.test_effects.iter()) {
        if !crate::semantic::types::KNOWN_EFFECTS.contains(&e.as_str()) {
            eprintln!("sigra task: unknown effect `{}`", e);
            return 2;
        }
    }
    match sub {
        "init" => {
            let file = match entry_file("task init", file) {
                Ok((f, _)) => f,
                Err(c) => return c,
            };
            match crate::task::init(&file, &task_path, opts) {
                Ok(started) => {
                    print!("{}", started.text());
                    0
                }
                Err(e) => {
                    eprintln!("sigra task init: {}", e);
                    2
                }
            }
        }
        "check" => match crate::task::check(&task_path) {
            Ok(c) => {
                if json {
                    print!("{}", c.json().to_pretty());
                } else {
                    print!("{}", c.text());
                }
                c.verdict.exit_code()
            }
            Err(e) => {
                eprintln!("sigra task check: {}", e);
                2
            }
        },
        "show" => match crate::task::show(&task_path, json) {
            Ok(text) => {
                print!("{}", text);
                0
            }
            Err(e) => {
                eprintln!("sigra task show: {}", e);
                2
            }
        },
        other => {
            eprintln!("sigra task: unknown subcommand `{}`\n{}", other, usage);
            2
        }
    }
}

fn cmd_gate(args: &[String]) -> i32 {
    let usage = "usage: sigra gate [--json] [--base REV | --base-file OLD.sg] [--test [--test-allow E]] [--allow-effect E] [--allow-foreign] [--allow-unsafe] [--allow-contract-changes] [--allow-test-changes] [--no-api-changes] [--no-new-warnings] [--max-files N] [--max-lines N] [--max-functions N] FILE.sg";
    let mut policy = crate::gate::Policy::default();
    let (mut json, mut base, mut base_file, mut file) = (false, None::<String>, None::<PathBuf>, None::<PathBuf>);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let r: Result<(), String> = match a {
            "--json" => {
                json = true;
                Ok(())
            }
            "--base" => take_value(args, &mut i, a).map(|v| base = Some(v)),
            "--base-file" => take_value(args, &mut i, a).map(|v| base_file = Some(PathBuf::from(v))),
            "--test" => {
                policy.run_tests = true;
                Ok(())
            }
            s if s.starts_with("--") => policy_option(args, &mut i, s, &mut policy).unwrap_or_else(|| Err(format!("unknown option `{}`", s))),
            s => {
                if file.is_some() {
                    Err("only one source file can be given".into())
                } else {
                    file = Some(PathBuf::from(s));
                    Ok(())
                }
            }
        };
        if let Err(e) = r {
            eprintln!("sigra gate: {}\n{}", e, usage);
            return 2;
        }
        i += 1;
    }
    let file = match entry_file("gate", file) {
        Ok((f, _)) => f,
        Err(c) => return c,
    };
    if base.is_some() && base_file.is_some() {
        eprintln!("sigra gate: give either --base or --base-file, not both");
        return 2;
    }
    if let Err(e) = known_effects(&policy) {
        eprintln!("sigra gate: {}", e);
        return 2;
    }
    match crate::gate::run(&file, base.as_deref(), base_file.as_deref(), &policy) {
        Ok(report) => {
            if json {
                print!("{}", report.json().to_pretty());
            } else {
                print!("{}", report.text());
            }
            if report.passed() {
                0
            } else {
                1
            }
        }
        Err(e) => {
            eprintln!("sigra gate: {}", e);
            2
        }
    }
}

/// Run analysis and print diagnostics. Returns the program if it has no errors.
pub fn analyze_file(path: &Path, json: bool) -> Result<Program, i32> {
    let (prog, diags) = analyze_quiet(path)?;
    let lang = crate::locale::Lang::from_env();
    if json {
        println!("{}", render_json(&prog.sources, &diags.list));
    } else {
        for d in &diags.list {
            eprint!("{}", crate::diag::render_in(&prog.sources, d, lang));
            eprintln!();
        }
    }
    if diags.has_errors() {
        if !json {
            eprintln!("sigra: {}", crate::locale::errors_found(diags.error_count(), lang));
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
    let file = match entry_file("check", o.file) {
        Ok((f, _)) => f,
        Err(c) => return c,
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

/// The gate's policy flags, shared by `gate` and `review`: `None` when `flag` is not one.
fn policy_option(args: &[String], i: &mut usize, flag: &str, policy: &mut crate::gate::Policy) -> Option<Result<(), String>> {
    let effects = |v: String| v.split(',').map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect::<Vec<String>>();
    let on = |b: &mut bool| {
        *b = true;
        Ok(())
    };
    Some(match flag {
        "--allow-effect" => take_value(args, i, flag).map(|v| policy.allow_effects.extend(effects(v))),
        "--test-allow" => take_value(args, i, flag).map(|v| policy.test_allow.extend(effects(v))),
        "--allow-foreign" => on(&mut policy.allow_foreign),
        "--allow-unsafe" => on(&mut policy.allow_unsafe),
        "--allow-contract-changes" => on(&mut policy.allow_contract_changes),
        "--allow-test-changes" => on(&mut policy.allow_test_changes),
        "--no-api-changes" => on(&mut policy.no_api_changes),
        "--no-new-warnings" => on(&mut policy.no_new_warnings),
        "--max-files" | "--max-lines" | "--max-functions" => take_value(args, i, flag).and_then(|v| {
            let n: usize = v.parse().map_err(|_| format!("`{}` needs a number, not `{}`", flag, v))?;
            match flag {
                "--max-files" => policy.max_files = Some(n),
                "--max-lines" => policy.max_lines = Some(n),
                _ => policy.max_functions = Some(n),
            }
            Ok(())
        }),
        _ => return None,
    })
}

/// Every effect a policy names is a known effect.
fn known_effects(policy: &crate::gate::Policy) -> Result<(), String> {
    for (flag, list) in [("--allow-effect", &policy.allow_effects), ("--test-allow", &policy.test_allow)] {
        for e in list {
            if !crate::semantic::types::KNOWN_EFFECTS.contains(&e.as_str()) {
                return Err(format!("unknown effect `{}` in {}", e, flag));
            }
        }
    }
    Ok(())
}

/// A number of seconds given to `flag`.
fn seconds(flag: &str, v: &str) -> Result<f64, String> {
    v.parse().ok().filter(|s: &f64| *s > 0.0 && s.is_finite()).ok_or_else(|| format!("`{}` needs a positive number of seconds, not `{}`", flag, v))
}

fn take_value(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i).cloned().ok_or_else(|| format!("`{}` needs a value", flag))
}

/// A file with tests and no `main` is a test suite: there is nothing to build or run.
fn require_main(prog: &Program) -> Result<(), i32> {
    if prog.main.is_none() {
        let file = &prog.module(prog.entry).path;
        eprintln!("error[E0312]: {} has tests but no `main`, so there is nothing to build or run\n  = help: run the tests with `sigra test {}`", file, file);
        return Err(1);
    }
    Ok(())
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
    let (file, project) = match entry_file("build", file) {
        Ok(x) => x,
        Err(c) => return c,
    };
    // the project's settings, then the command line's
    if let Some(p) = &project {
        link.splice(0..0, p.link.iter().cloned());
        if out.is_none() {
            out = p.output.clone();
        }
    }
    let prog = match analyze_file(&file, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    if let Err(c) = require_main(&prog) {
        return c;
    }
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
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("sigra build: cannot create {}: {}", dir.display(), e);
            return 2;
        }
    }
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
            // the arguments of the project's program follow `--`
            "--" => {
                i += 1;
                break;
            }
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
    let (file, project) = match entry_file("run", file) {
        Ok(x) => x,
        Err(c) => return c,
    };
    if let Some(p) = &project {
        granted.extend(p.run_allow.iter().cloned());
        link.splice(0..0, p.link.iter().cloned());
    }
    let prog = match analyze_file(&file, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    if let Err(c) = require_main(&prog) {
        return c;
    }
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

fn cmd_lsp(args: &[String]) -> i32 {
    if let Some(a) = args.iter().find(|a| a.as_str() != "--stdio") {
        eprintln!("sigra lsp: unknown option `{}` (the server talks over standard input and output)", a);
        return 2;
    }
    // analysis recurses deeply on deeply nested code: give it the stack the compiler gets
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| {
            let stdin = std::io::stdin();
            let mut input = stdin.lock();
            let mut output = std::io::stdout();
            crate::lsp::serve(&mut input, &mut output)
        })
        .ok()
        .and_then(|h| h.join().ok())
        .unwrap_or(1)
}

fn cmd_explain(args: &[String]) -> i32 {
    use crate::locale::{self, Lang};
    let mut lang = Lang::from_env();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let value = if a == "--lang" {
            i += 1;
            Some(args.get(i).map(|s| s.as_str()).unwrap_or(""))
        } else {
            a.strip_prefix("--lang=")
        };
        match value {
            Some(v) => match Lang::parse(v) {
                Some(l) => lang = l,
                None => {
                    eprintln!("sigra explain: unknown language `{}` (known: en, es)", v);
                    return 2;
                }
            },
            None => rest.push(a),
        }
        i += 1;
    }
    match rest.first().copied() {
        Some("--list") => {
            for c in crate::codes::CODES {
                println!("{}  {}", c.code, locale::title(c.code, lang));
            }
            0
        }
        Some(code) => match crate::codes::lookup(code) {
            Some(c) => {
                println!("{}: {}\n\n{}", c.code, locale::title(c.code, lang), locale::explanation(c.code, lang).unwrap_or(c.explanation));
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
    let mut pos = Vec::new();
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            s if s.starts_with('-') => {
                eprintln!("sigra {}: unknown option `{}`", cmd, s);
                return Err(2);
            }
            s => pos.push(s.to_string()),
        }
    }
    let (given, rest) = file_first(&pos);
    if rest.len() > 1 {
        eprintln!("sigra {}: unexpected argument `{}`", cmd, rest[1]);
        return Err(2);
    }
    let (file, _) = entry_file(cmd, given)?;
    Ok((file, json, rest.first().cloned()))
}

fn cmd_prove(args: &[String]) -> i32 {
    let (file, json, name) = match file_and_json("prove", args) {
        Ok(x) => x,
        Err(c) => return c,
    };
    match analyze_file(&file, false) {
        Ok(prog) => crate::verification::report(&prog, name.as_deref(), json),
        Err(c) => c,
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
