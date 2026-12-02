// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra test`, end to end: every way a test can end (pass, failed assertion, expected and
//! unexpected panics, exit, timeout, skipped for a missing grant), filters, tests in imported
//! modules, reports in text and JSON, and programs that do not compile.

use std::path::PathBuf;
use std::process::Command;

mod common;
use common::*;

const SUITE: &str = r#"import shapes

fn halve(n: Int) -> Int
    requires n % 2 == 0
{
    n / 2
}

test "passes" {
    assert(halve(4) == 2)
}

test "a failed assert" uses console {
    println("output before the failure")
    eprintln("a note on standard error")
    assert(halve(4) == 3, "halve(4) should be 3")
}

test "a broken contract is expected" panics "precondition failed" {
    let _x = halve(3)
}

test "the wrong panic" panics "overflow" {
    let _x = halve(3)
}

test "no panic at all" panics "precondition failed" {
    let _x = halve(4)
}

test "calls exit" uses process {
    exit(3)
}

test "never ends" {
    var i = 0
    while true {
        i = (i + 1) % 1000
    }
}

test "needs the clock" uses clock {
    assert(clock_ns() >= 0)
}

test "prints a lot" uses console {
    for i in 0..100000 {
        println(f"line {i}")
    }
}
"#;

const SHAPES: &str = r#"pub fn area(w: Int, h: Int) -> Int {
    w * h
}

test "area multiplies" {
    assert(area(3, 4) == 12)
}
"#;

struct Dir {
    path: PathBuf,
}

impl Dir {
    fn new(name: &str) -> Dir {
        let path = std::env::temp_dir().join(format!("sigra-testing-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("suite.sg"), SUITE).unwrap();
        std::fs::write(path.join("shapes.sg"), SHAPES).unwrap();
        Dir { path }
    }

    fn sigra(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).current_dir(&self.path).output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn test_named<'v>(report: &'v V, name: &str) -> &'v V {
    find(get(report, "tests"), "name", name)
}

#[test]
fn every_way_a_test_can_end() {
    let d = Dir::new("outcomes");
    let (code, out, err) = d.sigra(&["test", "--json", "--timeout", "1", "--allow", "process", "suite.sg"]);
    assert_eq!(code, 1, "failures make the run fail: {}", err);
    let v = parse(&out);
    assert_eq!(s(get(&v, "verdict")), "fail");
    let status = |name: &str| s(get(test_named(&v, name), "status")).to_string();
    let message = |name: &str| s(get(test_named(&v, name), "message")).to_string();

    assert_eq!(status("passes"), "pass");
    assert_eq!(status("area multiplies"), "pass", "tests of imported modules run too");
    assert_eq!(s(get(test_named(&v, "area multiplies"), "module")), "shapes");

    assert_eq!(status("a failed assert"), "fail");
    assert!(message("a failed assert").contains("halve(4) should be 3"), "{}", message("a failed assert"));
    let failed = test_named(&v, "a failed assert");
    assert_eq!(s(get(failed, "stdout")), "output before the failure\n", "output before a panic is kept");
    assert!(s(get(failed, "stderr")).contains("a note on standard error"));
    assert!(s(get(get(failed, "panic"), "location")).starts_with("suite.sg:"));

    assert_eq!(status("a broken contract is expected"), "pass");
    assert_eq!(status("the wrong panic"), "fail");
    assert!(message("the wrong panic").contains("does not contain \"overflow\""), "{}", message("the wrong panic"));
    assert_eq!(status("no panic at all"), "fail");
    assert!(message("no panic at all").contains("finished normally"));
    assert_eq!(message("calls exit"), "exited with status 3");
    assert_eq!(status("never ends"), "fail");
    assert!(message("never ends").contains("did not finish within 1 s"), "{}", message("never ends"));
    assert_eq!(status("needs the clock"), "skip");
    assert_eq!(message("needs the clock"), "needs clock; grant it with --allow clock");
    assert_eq!(status("prints a lot"), "pass", "a test that prints a lot does not block");

    let summary = get(&v, "summary");
    assert_eq!(num(get(summary, "passed")), 4.0);
    assert_eq!(num(get(summary, "failed")), 5.0);
    assert_eq!(num(get(summary, "skipped")), 1.0);

    // the report keeps declaration order: the entry file's tests, then the imported module's
    let names: Vec<&str> = arr(get(&v, "tests")).iter().map(|t| s(get(t, "name"))).collect();
    assert_eq!(names.first(), Some(&"passes"));
    assert_eq!(names.last(), Some(&"area multiplies"));
}

#[test]
fn filters_grants_and_the_text_report() {
    let d = Dir::new("filters");
    let (code, out, _) = d.sigra(&["test", "--filter", "PASS", "suite.sg"]);
    assert_eq!(code, 0, "{}", out);
    assert!(out.contains("test \"passes\" ... ok"), "{}", out);
    assert!(out.contains("1 passed, 0 failed, 0 skipped, 9 filtered out"), "{}", out);

    let (code, out, _) = d.sigra(&["test", "--filter", "clock", "--allow", "clock", "suite.sg"]);
    assert_eq!(code, 0, "{}", out);
    assert!(out.contains("1 passed"), "{}", out);

    let (code, out, _) = d.sigra(&["test", "--filter", "failed assert", "suite.sg"]);
    assert_eq!(code, 1);
    assert!(out.contains("FAILED") && out.contains("its output:") && out.contains("output before the failure"), "{}", out);
    assert!(out.contains("its error output:") && out.contains("a note on standard error"), "{}", out);

    let (code, _, err) = d.sigra(&["test", "--allow", "nope", "suite.sg"]);
    assert_eq!(code, 2);
    assert!(err.contains("unknown effect `nope`"), "{}", err);
    let (code, _, _) = d.sigra(&["test", "--timeout", "-1", "suite.sg"]);
    assert_eq!(code, 2);
}

#[test]
fn programs_that_do_not_compile_and_files_without_main() {
    let d = Dir::new("errors");
    std::fs::write(d.path.join("broken.sg"), "test \"broken\" {\n    let x: Int = \"no\"\n}\n").unwrap();
    let (code, out, _) = d.sigra(&["test", "--json", "broken.sg"]);
    assert_eq!(code, 1);
    let v = parse(&out);
    assert_eq!(get(&v, "compiled"), &V::Bool(false));
    assert_eq!(s(get(&arr(get(&v, "errors"))[0], "code")), "E0401");

    let (code, _, err) = d.sigra(&["run", "shapes.sg"]);
    assert_eq!(code, 1, "a file of tests is not a program");
    assert!(err.contains("E0312") && err.contains("sigra test shapes.sg"), "{}", err);
    let (code, out, _) = d.sigra(&["test", "shapes.sg"]);
    assert_eq!(code, 0, "{}", out);
    assert!(out.contains("1 passed"), "{}", out);

    std::fs::write(d.path.join("none.sg"), "fn main() {\n}\n").unwrap();
    let (code, out, _) = d.sigra(&["test", "none.sg"]);
    assert_eq!(code, 0);
    assert!(out.contains("running 0 tests"), "{}", out);
}

#[test]
fn tools_know_about_tests() {
    let d = Dir::new("tools");
    let (code, out, _) = d.sigra(&["impact", "--json", "suite.sg", "halve"]);
    assert_eq!(code, 0);
    let v = parse(&out);
    let tests = strs(get(&v, "tests"));
    assert!(tests.contains(&"test \"passes\"".to_string()) && tests.contains(&"test \"a broken contract is expected\"".to_string()), "{:?}", tests);
    let (_, out, _) = d.sigra(&["symbols", "--json", "suite.sg"]);
    let v = parse(&out);
    let t = find(get(&v, "symbols"), "name", "test \"a broken contract is expected\"");
    assert_eq!(s(get(t, "kind")), "test");
    assert_eq!(s(get(t, "signature")), "test \"a broken contract is expected\" panics \"precondition failed\"");
    let (code, _, err) = d.sigra(&["check", "suite.sg"]);
    assert_eq!(code, 0, "functions used only by tests are not reported as unused: {}", err);
    assert!(!err.contains("W0801"), "{}", err);
}
