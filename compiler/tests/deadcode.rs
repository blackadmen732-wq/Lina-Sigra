// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra deadcode`: every kind of finding, and the promise behind "high". Deleting everything
//! the report marks high confidence leaves a program that compiles, prints the same output and
//! passes the same tests.

use std::path::PathBuf;
use std::process::Command;

mod common;
use common::*;

const APP: &str = r#"import ledger
import extra

const LIMIT: Int = 100
const SPARE: Int = 7
const BASE: Int = 10
const DERIVED: Int = BASE * 2

enum Level {
    Low,
    High(Int),
    Extreme,
}

struct Account {
    owner: String,
    balance: Int,
    note: String,
}

struct Orphan {
    x: Int,
}

extern "C" {
    fn labs(x: Int) -> Int
    fn never_called(x: Int) -> Int
}

fn level(a: Account) -> Level {
    if a.balance > LIMIT + DERIVED { Level.High(a.balance) } else { Level.Low }
}

fn unused_helper() -> Int {
    labs(-4)
}

fn helper_of_unused() -> Int {
    unused_helper()
}

fn quiet(x: Int) -> Int uses console, fs {
    x + 1
}

fn reads(path: String) -> Int uses fs {
    path.len()
}

fn main() uses console, net, fs {
    let a = Account { owner: "fox", balance: 150, note: "vip" }
    println(level(a))
    println(quiet(ledger.total(2)))
}

test "quiet adds one" uses console, fs {
    assert(quiet(1) == 2)
}
"#;

/// APP with every high-confidence finding applied.
const CLEANED: &str = r#"import ledger

const LIMIT: Int = 100
const BASE: Int = 10
const DERIVED: Int = BASE * 2

enum Level {
    Low,
    High(Int),
    Extreme,
}

struct Account {
    owner: String,
    balance: Int,
    note: String,
}

fn level(a: Account) -> Level {
    if a.balance > LIMIT + DERIVED { Level.High(a.balance) } else { Level.Low }
}

fn quiet(x: Int) -> Int {
    x + 1
}

fn main() uses console {
    let a = Account { owner: "fox", balance: 150, note: "vip" }
    println(level(a))
    println(quiet(ledger.total(2)))
}

test "quiet adds one" {
    assert(quiet(1) == 2)
}
"#;

const LEDGER: &str = "pub fn total(n: Int) -> Int {\n    n * 2\n}\n\npub fn unused_api(n: Int) -> Int {\n    n\n}\n";
const EXTRA: &str = "pub fn nothing() -> Int {\n    0\n}\n";

const NARROW: &str = r#"extern "C" {
    fn read_block(fd: Int) -> Int uses fs.read
}

fn load(fd: Int) -> Int uses fs {
    read_block(fd)
}

fn main() uses console, fs {
    println(load(3))
}
"#;

struct Dir {
    path: PathBuf,
}

impl Dir {
    fn new(name: &str) -> Dir {
        let path = std::env::temp_dir().join(format!("sigra-deadcode-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        for (f, t) in [("app.sg", APP), ("ledger.sg", LEDGER), ("extra.sg", EXTRA), ("narrow.sg", NARROW)] {
            std::fs::write(path.join(f), t).unwrap();
        }
        Dir { path }
    }

    fn sigra(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).current_dir(&self.path).output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }

    fn findings(&self, file: &str) -> Vec<(String, String, String)> {
        let (code, out, err) = self.sigra(&["deadcode", "--json", file]);
        assert_eq!(code, 0, "{}", err);
        let v = parse(&out);
        assert_eq!(get(&v, "complete"), &V::Bool(true), "the sample must compile");
        arr(get(&v, "findings")).iter().map(|f| (s(get(f, "confidence")).to_string(), s(get(f, "kind")).to_string(), s(get(f, "name")).to_string())).collect()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn has(found: &[(String, String, String)], confidence: &str, kind: &str, name: &str) -> bool {
    found.iter().any(|(c, k, n)| c == confidence && k == kind && n == name)
}

#[test]
fn every_kind_of_finding() {
    let d = Dir::new("kinds");
    let f = d.findings("app.sg");
    let expected = [
        ("high", "import", "extra in app"),
        ("high", "constant", "SPARE"),
        ("high", "type", "Orphan"),
        ("high", "foreign function", "labs"),
        ("high", "foreign function", "never_called"),
        ("high", "function", "unused_helper"),
        ("high", "function", "helper_of_unused"),
        ("high", "function", "reads"),
        ("high", "effect", "uses console of quiet"),
        ("high", "effect", "uses fs of quiet"),
        ("high", "effect", "uses net of main"),
        ("high", "effect", "uses fs of main"),
        ("high", "effect", "uses fs of test \"quiet adds one\""),
        ("medium", "variant", "Level.Extreme"),
        ("medium", "field", "Account.owner"),
        ("medium", "field", "Account.note"),
        ("low", "function", "ledger.unused_api"),
        ("low", "function", "extra.nothing"),
    ];
    for (c, k, n) in expected {
        assert!(has(&f, c, k, n), "missing {} {} {}: {:?}", c, k, n, f);
    }
    // used things are not reported: constants used through other constants, read fields,
    // created variants, needed effects, functions that run
    for name in ["BASE", "DERIVED", "LIMIT", "Account.balance", "Level.High", "Level.Low", "uses console of main", "level", "quiet"] {
        assert!(!f.iter().any(|(_, _, n)| n == name), "{} was reported: {:?}", name, f);
    }
    // a dead function's `uses` clause goes with it, so it is not a finding of its own
    assert!(!f.iter().any(|(_, _, n)| n == "uses fs of reads"), "{:?}", f);
    // findings come sorted: high, then medium, then low
    let ranks: Vec<u8> = f.iter().map(|(c, _, _)| if c == "high" { 0 } else if c == "medium" { 1 } else { 2 }).collect();
    assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "{:?}", f);

    let (_, text, _) = d.sigra(&["deadcode", "--min", "medium", "app.sg"]);
    assert!(!text.contains("low "), "{}", text);
    assert!(text.contains("only called by code that never runs (unused_helper)"), "{}", text);
}

#[test]
fn deleting_the_high_confidence_findings_changes_nothing() {
    let d = Dir::new("safe");
    let (code, before, err) = d.sigra(&["run", "app.sg"]);
    assert_eq!(code, 0, "{}", err);
    let (code, _, _) = d.sigra(&["test", "app.sg"]);
    assert_eq!(code, 0);

    std::fs::write(d.path.join("app.sg"), CLEANED).unwrap();
    let (code, after, err) = d.sigra(&["run", "app.sg"]);
    assert_eq!(code, 0, "the cleaned program must still compile and run: {}", err);
    assert_eq!(after, before, "the cleaned program prints the same");
    let (code, out, _) = d.sigra(&["test", "app.sg"]);
    assert_eq!(code, 0, "{}", out);
    assert!(out.contains("1 passed"), "{}", out);
    let f = d.findings("app.sg");
    assert!(!f.iter().any(|(c, _, _)| c == "high"), "nothing high is left: {:?}", f);
}

#[test]
fn a_broader_effect_than_needed_is_narrowed() {
    let d = Dir::new("narrow");
    let f = d.findings("narrow.sg");
    assert!(has(&f, "high", "effect", "uses fs of load"), "{:?}", f);
    assert!(has(&f, "high", "effect", "uses fs of main"), "{:?}", f);
    let (_, text, _) = d.sigra(&["deadcode", "narrow.sg"]);
    assert!(text.contains("broader than needed: `fs.read` is enough (least privilege)"), "{}", text);
}
