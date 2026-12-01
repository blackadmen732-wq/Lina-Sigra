// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The command-line driver: `sigra check | build | run | effects | inspect | explain`.

use std::path::{Path, PathBuf};

use crate::diag::{render, render_json, Diags};
use crate::semantic::collect::FsLoader;
use crate::semantic::{analyze, Program};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "Lina Sigra compiler

usage:
  sigra check [--json] FILE.sg           check a program without building it
  sigra --version

The other commands (build, run, effects, inspect, explain) are documented in `sigra help`.";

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

/// Run analysis and print diagnostics. Returns the program if it has no errors.
pub fn analyze_file(path: &Path, json: bool) -> Result<Program, i32> {
    let mut diags = Diags::default();
    let mut loader = FsLoader;
    let prog = match analyze(path, &mut loader, &mut diags) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("sigra: {}", msg);
            return Err(2);
        }
    };
    diags.list.sort_by_key(|d| (d.span.file, d.span.lo));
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
