// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The conformance-suite runner.
//!
//! A suite file (`*.sgt`) holds many cases:
//!
//! ```text
//! === name of the case
//! fn main() uses console { println(1) }
//! --- stdout
//! 1
//! === another case
//! fn main() { let x: Int = "a" }
//! --- error E0401
//! ```
//!
//! Sections after the source: `--- stdout` (expected output, exit status 0), `--- error CODES`
//! (compilation fails with exactly these error codes), `--- panic TEXT` (the program panics and
//! its message contains TEXT), `--- exit N`, `--- stdin` (input lines), `--- args A B C`, and
//! `--- file NAME.sg` (an extra module next to the main file).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::backend::{llvm, toolchain};
use crate::diag::Diags;
use crate::semantic::analyze;
use crate::semantic::collect::FsLoader;

#[derive(Clone, Debug, Default)]
pub struct Case {
    pub file: String,
    pub line: usize,
    pub name: String,
    pub source: String,
    pub stdout: Option<String>,
    pub errors: Vec<String>,
    pub panic: Option<String>,
    pub exit: Option<i32>,
    pub stdin: Option<String>,
    pub args: Vec<String>,
    pub extra_files: Vec<(String, String)>,
}

pub fn parse_suite(path: &Path) -> Result<Vec<Case>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let file = path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
    let mut cases = Vec::new();
    let mut cur: Option<Case> = None;
    let mut section = String::from("source");
    let mut extra_name = String::new();
    let mut buf = String::new();
    let flush = |cur: &mut Option<Case>, section: &str, buf: &mut String, extra_name: &str| {
        if let Some(c) = cur.as_mut() {
            let body = std::mem::take(buf);
            match section {
                "source" => c.source = body,
                "stdout" => c.stdout = Some(body),
                "stdin" => c.stdin = Some(body),
                "file" => c.extra_files.push((extra_name.to_string(), body)),
                _ => {}
            }
        }
    };
    for (i, line) in text.lines().enumerate() {
        if let Some(name) = line.strip_prefix("=== ") {
            flush(&mut cur, &section, &mut buf, &extra_name);
            if let Some(c) = cur.take() {
                cases.push(c);
            }
            cur = Some(Case { file: file.clone(), line: i + 1, name: name.trim().to_string(), ..Default::default() });
            section = "source".into();
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            flush(&mut cur, &section, &mut buf, &extra_name);
            let mut words = rest.split_whitespace();
            let kind = words.next().unwrap_or("");
            let c = cur.as_mut().ok_or_else(|| format!("{}:{}: section outside a case", file, i + 1))?;
            match kind {
                "stdout" | "stdin" => section = kind.into(),
                "error" => {
                    c.errors = words.map(|w| w.to_string()).collect();
                    section = "none".into();
                }
                "panic" => {
                    c.panic = Some(rest["panic".len()..].trim().to_string());
                    section = "none".into();
                }
                "exit" => {
                    c.exit = words.next().and_then(|w| w.parse().ok());
                    section = "none".into();
                }
                "args" => {
                    c.args = words.map(|w| w.to_string()).collect();
                    section = "none".into();
                }
                "file" => {
                    extra_name = words.next().unwrap_or("extra.sg").to_string();
                    section = "file".into();
                }
                other => return Err(format!("{}:{}: unknown section `{}`", file, i + 1, other)),
            }
            continue;
        }
        if cur.is_some() {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    flush(&mut cur, &section, &mut buf, &extra_name);
    if let Some(c) = cur.take() {
        cases.push(c);
    }
    Ok(cases)
}

pub struct Outcome {
    pub case: Case,
    pub failure: Option<String>,
}

/// Compile and run one case in `dir` (a fresh directory). Returns a failure description.
pub fn run_case(case: &Case, dir: &Path) -> Option<String> {
    run_case_with(case, dir, std::env::var_os("SIGRA_VALGRIND").is_some())
}

/// `run_case`, with the program run under valgrind when `valgrind` is set: any invalid read or
/// write, or (for a program that ends normally) any leak, fails the case. A panic or `exit` ends
/// the program without dropping what is live, so only memory errors count there.
pub fn run_case_with(case: &Case, dir: &Path, valgrind: bool) -> Option<String> {
    let main = dir.join("main.sg");
    if let Err(e) = std::fs::write(&main, &case.source) {
        return Some(format!("cannot write source: {}", e));
    }
    for (name, text) in &case.extra_files {
        let p = dir.join(name);
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&p, text);
    }
    let mut diags = Diags::default();
    let mut loader = FsLoader;
    let analysis = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let r = analyze(&main, &mut loader, &mut diags);
        (r, diags)
    }));
    let (prog, diags) = match analysis {
        Ok((Ok(p), d)) => (p, d),
        Ok((Err(e), _)) => return Some(format!("could not load the program: {}", e)),
        Err(_) => return Some("the compiler crashed during analysis".into()),
    };
    let got: BTreeSet<String> = diags.list.iter().filter(|d| d.is_error()).map(|d| d.code.to_string()).collect();
    let render_all = || diags.list.iter().map(|d| crate::diag::render(&prog.sources, d)).collect::<Vec<_>>().join("\n");
    if !case.errors.is_empty() {
        let want: BTreeSet<String> = case.errors.iter().cloned().collect();
        if got != want {
            return Some(format!("expected errors {:?}, got {:?}\n{}", want, got, render_all()));
        }
        return None;
    }
    if !got.is_empty() {
        return Some(format!("unexpected compile errors {:?}\n{}", got, render_all()));
    }
    let exe = dir.join("main");
    let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut ir = crate::ir::lower::lower_program(&prog);
        crate::optimizer::optimize(&mut ir);
        let ll = llvm::emit(&ir);
        toolchain::link(&ll, &exe, toolchain::OptLevel::Release, &[])
    }));
    match built {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Some(format!("build failed: {}", e)),
        Err(_) => return Some("the compiler crashed during code generation".into()),
    }
    // the program runs in the case's directory, so it finds the case's files by relative paths
    let ends_early = case.panic.is_some() || case.exit.is_some();
    let mut cmd = if valgrind {
        let mut c = Command::new("valgrind");
        c.args(["-q", "--error-exitcode=99"]);
        if ends_early {
            c.arg("--leak-check=no");
        } else {
            c.args(["--leak-check=full", "--errors-for-leak-kinds=all"]);
        }
        c.arg(&exe);
        c
    } else {
        Command::new(&exe)
    };
    let mut child = match toolchain::spawn_fresh(cmd.args(&case.args).current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())) {
        Ok(c) => c,
        Err(e) => return Some(format!("cannot run the program: {}", e)),
    };
    if let Some(input) = &case.stdin {
        use std::io::Write;
        if let Some(mut si) = child.stdin.take() {
            let _ = si.write_all(input.as_bytes());
        }
    } else {
        drop(child.stdin.take());
    }
    let out = match child.wait_with_output() {
        Ok(o) => o,
        Err(e) => return Some(format!("program failed: {}", e)),
    };
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let code = out.status.code().unwrap_or(-1);
    if valgrind && code == 99 {
        return Some(format!("valgrind found memory errors:\n{}", stderr));
    }
    if let Some(p) = &case.panic {
        if code != 101 || !stderr.contains(p.as_str()) {
            return Some(format!("expected a panic containing {:?}; exit status {}, stderr:\n{}stdout:\n{}", p, code, stderr, stdout));
        }
    } else {
        let want_code = case.exit.unwrap_or(0);
        if code != want_code {
            return Some(format!("expected exit status {}, got {}; stderr:\n{}stdout:\n{}", want_code, code, stderr, stdout));
        }
    }
    if let Some(want) = &case.stdout {
        let norm = |t: &str| t.lines().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n").trim_end().to_string();
        if norm(&stdout) != norm(want) {
            return Some(format!("stdout differs\n--- expected\n{}\n--- got\n{}", want.trim_end(), stdout.trim_end()));
        }
    }
    None
}

/// Run every case of every suite file in parallel (under valgrind if SIGRA_VALGRIND is set).
pub fn run_suites(files: &[PathBuf], filter: Option<&str>) -> Result<Vec<Outcome>, String> {
    run_suites_with(files, filter, std::env::var_os("SIGRA_VALGRIND").is_some())
}

/// `run_suites`, choosing whether the programs run under valgrind.
pub fn run_suites_with(files: &[PathBuf], filter: Option<&str>, valgrind: bool) -> Result<Vec<Outcome>, String> {
    let mut cases = Vec::new();
    for f in files {
        cases.extend(parse_suite(f)?);
    }
    if let Some(flt) = filter {
        cases.retain(|c| c.name.contains(flt) || c.file.contains(flt));
    }
    let root = std::env::temp_dir().join(format!("sigra-conformance-{}{}", std::process::id(), if valgrind { "-valgrind" } else { "" }));
    let _ = std::fs::create_dir_all(&root);
    // build the runtime once before the workers start
    toolchain::runtime_object()?;
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let queue = std::sync::Mutex::new(cases.into_iter().enumerate().collect::<Vec<_>>());
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let next = queue.lock().unwrap().pop();
                let Some((i, case)) = next else { break };
                let dir = root.join(format!("case{}", i));
                let _ = std::fs::create_dir_all(&dir);
                let c2 = case.clone();
                let failure = std::thread::Builder::new()
                    .stack_size(256 << 20)
                    .spawn(move || run_case_with(&c2, &dir, valgrind))
                    .ok()
                    .and_then(|h| h.join().ok())
                    .unwrap_or_else(|| Some("the test runner crashed".into()));
                results.lock().unwrap().push((i, Outcome { case, failure }));
            });
        }
    });
    let _ = std::fs::remove_dir_all(&root);
    let mut r = results.into_inner().unwrap();
    r.sort_by_key(|(i, _)| *i);
    Ok(r.into_iter().map(|(_, o)| o).collect())
}
