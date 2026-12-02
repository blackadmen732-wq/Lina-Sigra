// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra test`: run a program's tests.
//!
//! A test is an item `test "what it checks" { ... }`. All tests of the program are compiled into
//! one executable whose entry point runs the test named by its first argument, and every test
//! runs in its own process. A failing or crashing test cannot disturb the others, a test that
//! never finishes is stopped after a timeout, and tests run in parallel.
//!
//! A test passes when it returns. It fails when it panics (a failed `assert`, a broken contract,
//! an overflow and so on), calls `exit`, or runs out of time. A test declared with
//! `panics "text"` passes only if it panics with a message that contains the text.
//!
//! Tests follow the same permission model as programs: a test declares the effects it uses,
//! `console` is granted by default, and a test that needs an effect that was not granted
//! (`--allow fs.read`) is skipped, with the reason in the report.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::backend::{llvm, toolchain};
use crate::intel::{Json, FORMAT_VERSION};
use crate::semantic::types::*;
use crate::semantic::Program;

/// How to run the tests.
#[derive(Clone, Debug)]
pub struct Options {
    /// Run only the tests whose name contains this text (ignoring case).
    pub filter: Option<String>,
    /// Effects granted to the tests besides `console`.
    pub allow: Vec<String>,
    pub allow_all: bool,
    pub timeout: Duration,
    /// Extra linker arguments, for tests that call foreign functions.
    pub link: Vec<String>,
    /// Record which functions each test runs (`TestResult::covered`), for fault localization.
    pub coverage: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options { filter: None, allow: Vec::new(), allow_all: false, timeout: Duration::from_secs(10), link: Vec::new(), coverage: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
    Skip,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Pass => "pass",
            Status::Fail => "fail",
            Status::Skip => "skip",
        }
    }
}

#[derive(Clone, Debug)]
pub struct TestResult {
    /// The name written after `test`.
    pub name: String,
    pub module: String,
    pub file: String,
    pub line: u32,
    pub status: Status,
    pub duration: Duration,
    /// Why the test failed or was skipped, in one sentence.
    pub message: Option<String>,
    /// The panic message and its location (`file:line:column`), when the test panicked.
    pub panic: Option<(String, String)>,
    pub expected_panic: Option<String>,
    pub stdout: String,
    pub stderr: String,
    /// With `Options::coverage`: the functions of the program the test ran (empty when it was
    /// stopped before it could say).
    pub covered: Vec<FnId>,
}

#[derive(Clone, Debug)]
pub struct TestReport {
    pub file: String,
    pub results: Vec<TestResult>,
    /// Tests left out by the filter.
    pub filtered_out: usize,
    pub duration: Duration,
}

impl TestReport {
    pub fn count(&self, s: Status) -> usize {
        self.results.iter().filter(|r| r.status == s).count()
    }

    pub fn passed(&self) -> bool {
        self.count(Status::Fail) == 0
    }
}

/// Every test of the program, in declaration order (module by module).
pub fn tests_of(prog: &Program) -> Vec<FnId> {
    let mut v: Vec<FnId> = (0..prog.fns.len() as FnId).filter(|f| prog.func(*f).is_test && !prog.module(prog.func(*f).module).is_library()).collect();
    v.sort_by_key(|f| {
        let d = prog.func(*f);
        (d.module, d.span.lo)
    });
    v
}

fn meta(prog: &Program, f: FnId) -> (String, Option<String>) {
    let t = prog.fn_decl(f).and_then(|d| d.test.as_ref());
    (t.map(|t| t.name.clone()).unwrap_or_default(), t.and_then(|t| t.panics.clone()))
}

/// Split stderr's `panic at FILE:LINE:COL: MESSAGE` into (message, location).
fn parse_panic(stderr: &str) -> Option<(String, String)> {
    let line = stderr.lines().find(|l| l.starts_with("panic at "))?;
    let rest = &line["panic at ".len()..];
    // the location is the first `...:digits:digits` followed by `: `
    let mut search = 0;
    while let Some(i) = rest[search..].find(": ") {
        let at = search + i;
        let loc = &rest[..at];
        let mut parts = loc.rsplitn(3, ':');
        let (col, ln) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if !col.is_empty() && !ln.is_empty() && col.bytes().all(|b| b.is_ascii_digit()) && ln.bytes().all(|b| b.is_ascii_digit()) {
            return Some((rest[at + 2..].to_string(), loc.to_string()));
        }
        search = at + 2;
    }
    Some((rest.to_string(), String::new()))
}

/// Run one test of the executable: (exit status, stdout, stderr, timed out). With `coverage`,
/// the test writes the functions it ran to that file.
fn run_one(exe: &Path, index: usize, timeout: Duration, coverage: Option<&Path>) -> Result<(Option<i32>, String, String, bool), String> {
    let mut cmd = Command::new(exe);
    cmd.arg(index.to_string()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(c) = coverage {
        cmd.env("SIGRA_COVERAGE", c);
    }
    let mut child = crate::backend::toolchain::spawn_fresh(&mut cmd).map_err(|e| format!("cannot start the test executable: {}", e))?;
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    // read both pipes while waiting, so that a test that prints a lot cannot block
    let out_reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let err_reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.read_to_end(&mut v);
        v
    });
    let start = Instant::now();
    let mut timed_out = false;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break None;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(e) => return Err(format!("cannot wait for a test: {}", e)),
        }
    };
    let stdout = String::from_utf8_lossy(&out_reader.join().unwrap_or_default()).to_string();
    let stderr = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).to_string();
    Ok((code, stdout, stderr, timed_out))
}

/// Build the program's tests and run them.
pub fn run(prog: &Program, entry: &Path, opts: &Options) -> Result<TestReport, String> {
    let started = Instant::now();
    let all = tests_of(prog);
    let wanted: Vec<FnId> = match &opts.filter {
        Some(f) => {
            let f = f.to_lowercase();
            all.iter().copied().filter(|t| meta(prog, *t).0.to_lowercase().contains(&f)).collect()
        }
        None => all.clone(),
    };
    let filtered_out = all.len() - wanted.len();
    let granted = |e: &str| opts.allow_all || effect_covers("console", e) || opts.allow.iter().any(|a| effect_covers(a, e));

    let mut results: Vec<TestResult> = Vec::new();
    let mut runnable: Vec<(usize, FnId)> = Vec::new();
    for &t in &wanted {
        let fd = prog.func(t);
        let (name, expected_panic) = meta(prog, t);
        let (file, line, _) = prog.sources.location(fd.span);
        let mut r = TestResult {
            name,
            module: prog.module(fd.module).name.clone(),
            file: file.to_string(),
            line,
            status: Status::Pass,
            duration: Duration::ZERO,
            message: None,
            panic: None,
            expected_panic,
            stdout: String::new(),
            stderr: String::new(),
            covered: Vec::new(),
        };
        let missing: Vec<&String> = fd.effects.iter().filter(|e| !granted(e)).collect();
        if !missing.is_empty() {
            let list: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
            r.status = Status::Skip;
            r.message = Some(format!("needs {}; grant it with --allow {}", list.join(", "), list.join(",")));
        } else {
            runnable.push((results.len(), t));
        }
        results.push(r);
    }

    if !runnable.is_empty() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("sigra-test-{}-{}", std::process::id(), stamp));
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {}", dir.display(), e))?;
        let exe: PathBuf = dir.join(entry.file_stem().map(|s| format!("{}-tests", s.to_string_lossy())).unwrap_or_else(|| "tests".into()));
        let ids: Vec<FnId> = runnable.iter().map(|(_, t)| *t).collect();
        let mut ir = crate::ir::lower::lower_tests(prog, &ids);
        crate::optimizer::optimize(&mut ir);
        let ll = if opts.coverage { llvm::emit_coverage(&ir) } else { llvm::emit(&ir) };
        let built = toolchain::link(&ll, &exe, toolchain::OptLevel::Debug, &opts.link);
        if let Err(e) = built {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
        // run in parallel, but report in declaration order
        let next = AtomicUsize::new(0);
        let slots: Mutex<Vec<Option<Result<(Option<i32>, String, String, bool, Duration), String>>>> = Mutex::new(vec![None; runnable.len()]);
        let jobs = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).min(runnable.len()).max(1);
        std::thread::scope(|s| {
            for _ in 0..jobs {
                s.spawn(|| loop {
                    let k = next.fetch_add(1, Ordering::SeqCst);
                    if k >= runnable.len() {
                        break;
                    }
                    let t0 = Instant::now();
                    let cov = dir.join(format!("coverage-{}", k));
                    let r = run_one(&exe, k, opts.timeout, opts.coverage.then_some(cov.as_path())).map(|(c, o, e, to)| (c, o, e, to, t0.elapsed()));
                    slots.lock().unwrap()[k] = Some(r);
                });
            }
        });
        for (k, (slot, _)) in runnable.iter().enumerate() {
            if opts.coverage {
                // one byte per function of the IR program, set when the function ran
                if let Ok(bytes) = std::fs::read(dir.join(format!("coverage-{}", k))) {
                    let mut covered: Vec<FnId> = bytes.iter().enumerate().filter(|(_, b)| **b != 0).filter_map(|(i, _)| ir.funcs.get(i).map(|f| f.source)).collect();
                    covered.sort();
                    covered.dedup();
                    results[*slot].covered = covered;
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        for (k, (slot, _)) in runnable.iter().enumerate() {
            let outcome = slots.lock().unwrap()[k].take().expect("every test ran");
            let r = &mut results[*slot];
            let (code, stdout, stderr, timed_out, took) = outcome?;
            r.duration = took;
            r.panic = if code == Some(101) { parse_panic(&stderr) } else { None };
            r.stdout = stdout;
            r.stderr = stderr;
            let (status, message) = match (code, &r.expected_panic, &r.panic) {
                _ if timed_out => (Status::Fail, Some(format!("did not finish within {} s (--timeout)", opts.timeout.as_secs_f64()))),
                (Some(0), None, _) => (Status::Pass, None),
                (Some(0), Some(want), _) => (Status::Fail, Some(format!("expected a panic containing {:?}, but the test finished normally", want))),
                (Some(101), Some(want), Some((msg, _))) if msg.contains(want.as_str()) => (Status::Pass, None),
                (Some(101), Some(want), Some((msg, _))) => (Status::Fail, Some(format!("panicked with {:?}, which does not contain {:?}", msg, want))),
                (Some(101), None, Some((msg, at))) => (Status::Fail, Some(if at.is_empty() { format!("panicked: {}", msg) } else { format!("panicked at {}: {}", at, msg) })),
                (Some(n), _, _) => (Status::Fail, Some(format!("exited with status {}", n))),
                (None, _, _) => (Status::Fail, Some("crashed: the process was killed by a signal".to_string())),
            };
            r.status = status;
            r.message = message;
        }
    }
    Ok(TestReport { file: entry.display().to_string(), results, filtered_out, duration: started.elapsed() })
}

fn ms(d: Duration) -> i64 {
    d.as_millis() as i64
}

impl TestReport {
    pub fn text(&self) -> String {
        let mut out = String::new();
        let n = self.results.len();
        out.push_str(&format!("running {} test{} from {}\n", n, if n == 1 { "" } else { "s" }, self.file));
        for r in &self.results {
            let head = format!("test {:?} ... ", r.name);
            match r.status {
                Status::Pass => {
                    let note = if r.expected_panic.is_some() { " (panicked as expected)" } else { "" };
                    out.push_str(&format!("{}ok{} ({} ms)\n", head, note, ms(r.duration)));
                }
                Status::Skip => out.push_str(&format!("{}skipped: {}\n", head, r.message.as_deref().unwrap_or(""))),
                Status::Fail => {
                    out.push_str(&format!("{}FAILED ({} ms)\n", head, ms(r.duration)));
                    out.push_str(&format!("    {}\n", r.message.as_deref().unwrap_or("failed")));
                    out.push_str(&format!("    the test is at {}:{}\n", r.file, r.line));
                    let streams = [("its output", r.stdout.lines().collect::<Vec<_>>()), ("its error output", r.stderr.lines().filter(|l| !l.starts_with("panic at ")).collect())];
                    for (label, lines) in streams {
                        if lines.is_empty() {
                            continue;
                        }
                        out.push_str(&format!("    {}:\n", label));
                        for l in lines.iter().take(40) {
                            out.push_str(&format!("      {}\n", l));
                        }
                        if lines.len() > 40 {
                            out.push_str(&format!("      ... {} more lines\n", lines.len() - 40));
                        }
                    }
                }
            }
        }
        out.push_str(&format!(
            "\n{} passed, {} failed, {} skipped{} in {:.2} s\n",
            self.count(Status::Pass),
            self.count(Status::Fail),
            self.count(Status::Skip),
            if self.filtered_out > 0 { format!(", {} filtered out", self.filtered_out) } else { String::new() },
            self.duration.as_secs_f64()
        ));
        out
    }

    pub fn json(&self) -> Json {
        let tests = self
            .results
            .iter()
            .map(|r| {
                let mut p = vec![
                    ("name", Json::str(&r.name)),
                    ("module", Json::str(&r.module)),
                    ("location", Json::obj(vec![("file", Json::str(&r.file)), ("line", Json::Int(r.line as i64))])),
                    ("status", Json::str(r.status.as_str())),
                    ("duration_ms", Json::Int(ms(r.duration))),
                ];
                if let Some(m) = &r.message {
                    p.push(("message", Json::str(m)));
                }
                if let Some(e) = &r.expected_panic {
                    p.push(("expected_panic", Json::str(e)));
                }
                if let Some((m, at)) = &r.panic {
                    p.push(("panic", Json::obj(vec![("message", Json::str(m)), ("location", Json::str(at))])));
                }
                p.push(("stdout", Json::str(&r.stdout)));
                p.push(("stderr", Json::str(&r.stderr)));
                Json::obj(p)
            })
            .collect();
        Json::obj(vec![
            ("version", Json::Int(FORMAT_VERSION)),
            ("file", Json::str(&self.file)),
            ("compiled", Json::Bool(true)),
            ("verdict", Json::str(if self.passed() { "pass" } else { "fail" })),
            (
                "summary",
                Json::obj(vec![
                    ("passed", Json::Int(self.count(Status::Pass) as i64)),
                    ("failed", Json::Int(self.count(Status::Fail) as i64)),
                    ("skipped", Json::Int(self.count(Status::Skip) as i64)),
                    ("filtered_out", Json::Int(self.filtered_out as i64)),
                    ("duration_ms", Json::Int(ms(self.duration))),
                ]),
            ),
            ("tests", Json::Arr(tests)),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::parse_panic;

    #[test]
    fn panic_lines_split_into_message_and_location() {
        let p = parse_panic("panic at calc.sg:12:5: precondition failed in `halve`: requires n % 2 == 0\n").unwrap();
        assert_eq!(p.0, "precondition failed in `halve`: requires n % 2 == 0");
        assert_eq!(p.1, "calc.sg:12:5");
        let p = parse_panic("some output\npanic at dir/a b.sg:3:1: assertion failed\n").unwrap();
        assert_eq!(p, ("assertion failed".to_string(), "dir/a b.sg:3:1".to_string()));
        assert!(parse_panic("no panic here").is_none());
    }
}
