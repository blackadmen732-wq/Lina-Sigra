// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra repair` on a corpus of small buggy programs: each kind of mistake it can fix is fixed
//! with the expected change, and it stops when it should: nothing to do, no tests, a fault it
//! cannot fix, or a wrong test (which it never edits).

use std::path::{Path, PathBuf};
use std::process::Command;

fn have_clang() -> bool {
    Command::new("clang").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn sigra(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).current_dir(dir).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
}

/// The value of `"key": "..."` (the first one) in JSON text.
fn field(json: &str, key: &str) -> Option<String> {
    let at = json.find(&format!("\"{}\": \"", key))? + key.len() + 5;
    let end = json[at..].find('"')?;
    Some(json[at..at + end].to_string())
}

fn case(name: &str, src: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sigra-repair-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("main.sg"), src).unwrap();
    d
}

/// Each program has one bug, of a kind the engine knows; the right change is given.
const FIXABLE: &[(&str, &str, &str, &str)] = &[
    (
        "boundary",
        "fn grade(score: Int) -> String {\n    if score > 50 {\n        \"pass\"\n    } else {\n        \"fail\"\n    }\n}\n\nfn main() uses console {\n    println(grade(70))\n}\n\ntest \"fifty passes\" {\n    assert(grade(50) == \"pass\")\n}\n\ntest \"forty fails\" {\n    assert(grade(40) == \"fail\")\n}\n",
        ">",
        ">=",
    ),
    (
        "off_by_one",
        "fn last_index(xs: List<Int>) -> Int {\n    xs.len() - 2\n}\n\nfn main() uses console {\n    println(last_index([1, 2, 3]))\n}\n\ntest \"the last index of three items is 2\" {\n    assert(last_index([7, 8, 9]) == 2)\n}\n\ntest \"one item\" {\n    assert(last_index([7]) == 0)\n}\n",
        "2",
        "1",
    ),
    (
        "range_end",
        "fn sum_to(n: Int) -> Int {\n    var total = 0\n    for i in 1..n {\n        total += i\n    }\n    total\n}\n\nfn main() uses console {\n    println(sum_to(10))\n}\n\ntest \"one to four\" {\n    assert(sum_to(4) == 10)\n}\n\ntest \"one\" {\n    assert(sum_to(1) == 1)\n}\n",
        "..",
        "..=",
    ),
    (
        "and_or",
        "fn in_band(x: Int) -> Bool {\n    x >= 10 || x <= 20\n}\n\nfn main() uses console {\n    println(in_band(15))\n}\n\ntest \"inside\" {\n    assert(in_band(15))\n}\n\ntest \"outside\" {\n    assert(!in_band(25))\n    assert(!in_band(5))\n}\n",
        "||",
        "&&",
    ),
    (
        "min_max",
        "fn capped(x: Int, cap: Int) -> Int {\n    x.max(cap)\n}\n\nfn main() uses console {\n    println(capped(5, 3))\n}\n\ntest \"above the cap\" {\n    assert(capped(9, 5) == 5)\n}\n\ntest \"below the cap\" {\n    assert(capped(2, 5) == 2)\n}\n",
        "max",
        "min",
    ),
    (
        "sign",
        "fn change(before: Int, after: Int) -> Int {\n    after + before\n}\n\nfn main() uses console {\n    println(change(3, 5))\n}\n\ntest \"a rise\" {\n    assert(change(3, 5) == 2)\n}\n\ntest \"a fall\" {\n    assert(change(5, 1) == -4)\n}\n",
        "+",
        "-",
    ),
    (
        "condition",
        "fn first_or_zero(xs: List<Int>) -> Int {\n    if xs.is_empty() {\n        xs[0]\n    } else {\n        0\n    }\n}\n\nfn main() uses console {\n    println(first_or_zero([4]))\n}\n\ntest \"empty\" {\n    assert(first_or_zero([]) == 0)\n}\n\ntest \"not empty\" {\n    assert(first_or_zero([4, 5]) == 4)\n}\n",
        "xs.is_empty()",
        "!(xs.is_empty())",
    ),
];

#[test]
fn each_kind_of_bug_is_repaired_with_the_expected_change() {
    if !have_clang() {
        eprintln!("skipping: clang is needed");
        return;
    }
    let mut failures = Vec::new();
    for (name, src, original, replacement) in FIXABLE {
        let d = case(name, src);
        let (code, out, err) = sigra(&d, &["repair", "--json", "main.sg"]);
        let outcome = field(&out, "outcome");
        if code != 0 || outcome.as_deref() != Some("patched") || field(&out, "original").as_deref() != Some(original) || field(&out, "replacement").as_deref() != Some(replacement) {
            failures.push(format!("{}: exit {}, wanted `{}` -> `{}`:\n{}{}", name, code, original, replacement, out, err));
        }
        // nothing was written without --apply
        assert_eq!(std::fs::read_to_string(d.join("main.sg")).unwrap(), *src);
        let _ = std::fs::remove_dir_all(&d);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn apply_writes_the_change_and_then_nothing_is_left_to_do() {
    if !have_clang() {
        eprintln!("skipping: clang is needed");
        return;
    }
    let (_, src, _, _) = FIXABLE[0];
    let d = case("apply", src);
    let (code, out, err) = sigra(&d, &["repair", "--apply", "main.sg"]);
    assert_eq!(code, 0, "{}{}", out, err);
    assert!(out.contains("applied to"), "{}", out);
    assert!(std::fs::read_to_string(d.join("main.sg")).unwrap().contains("if score >= 50 {"));
    let (code, out, _) = sigra(&d, &["test", "main.sg"]);
    assert_eq!(code, 0, "{}", out);
    let (code, out, _) = sigra(&d, &["repair", "main.sg"]);
    assert_eq!(code, 0);
    assert!(out.contains("nothing to repair"), "{}", out);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn it_stops_when_it_should() {
    if !have_clang() {
        eprintln!("skipping: clang is needed");
        return;
    }
    // no tests: nothing says what "working" means
    let d = case("no_tests", "fn main() uses console {\n    println(1)\n}\n");
    let (code, out, _) = sigra(&d, &["repair", "--json", "main.sg"]);
    assert_eq!((code, field(&out, "outcome").as_deref()), (1, Some("no_tests")), "{}", out);

    // a fault no single-token change fixes: it stops with the localization
    let d = case(
        "not_found",
        "fn reverse(xs: List<Int>) -> List<Int> {\n    var out: List<Int> = []\n    for x in xs {\n        out.push(x)\n    }\n    out\n}\n\nfn main() uses console {\n    println(reverse([1, 2]))\n}\n\ntest \"reversed\" {\n    assert(reverse([1, 2, 3]) == [3, 2, 1])\n}\n",
    );
    let (code, out, _) = sigra(&d, &["repair", "--json", "main.sg"]);
    assert_eq!((code, field(&out, "outcome").as_deref()), (1, Some("not_found")), "{}", out);
    assert_eq!(field(&out, "function").as_deref(), Some("reverse"), "the most suspicious function: {}", out);

    // a wrong test is not "fixed" by editing it, or by bending the code to it
    let d = case(
        "wrong_test",
        "fn add(a: Int, b: Int) -> Int {\n    a + b\n}\n\nfn main() uses console {\n    println(add(2, 2))\n}\n\ntest \"two and two\" {\n    assert(add(2, 2) == 5)\n}\n",
    );
    let before = std::fs::read_to_string(d.join("main.sg")).unwrap();
    let (code, out, _) = sigra(&d, &["repair", "--apply", "--json", "main.sg"]);
    assert_eq!((code, field(&out, "outcome").as_deref()), (1, Some("not_found")), "{}", out);
    assert_eq!(std::fs::read_to_string(d.join("main.sg")).unwrap(), before);

    // a contract is never weakened to make a test pass
    let d = case(
        "contract",
        "fn half(x: Int) -> Int\n    requires x > 0\n{\n    x / 2\n}\n\nfn main() uses console {\n    println(half(4))\n}\n\ntest \"half of zero\" {\n    assert(half(0) == 0)\n}\n",
    );
    let (code, out, _) = sigra(&d, &["repair", "--json", "main.sg"]);
    assert_eq!(code, 1, "{}", out);
    assert!(!out.contains("x >= 0"), "the contract was changed: {}", out);

    // everything passes: nothing to do
    let (_, src, _, _) = FIXABLE[1];
    let fixed = src.replace("xs.len() - 2", "xs.len() - 1");
    let d = case("nothing", &fixed);
    let (code, out, _) = sigra(&d, &["repair", "--json", "main.sg"]);
    assert_eq!((code, field(&out, "outcome").as_deref()), (0, Some("nothing_to_do")), "{}", out);
}

#[test]
fn compile_errors_with_a_certain_fix_are_repaired_first() {
    if !have_clang() {
        eprintln!("skipping: clang is needed");
        return;
    }
    // `main` prints without declaring `console`: the compiler's fix adds it
    let d = case("certain", "fn main() {\n    println(\"hi\")\n}\n\ntest \"nothing to see\" {\n    assert(1 + 1 == 2)\n}\n");
    let (code, out, err) = sigra(&d, &["repair", "--apply", "main.sg"]);
    assert_eq!(code, 0, "{}{}", out, err);
    assert!(std::fs::read_to_string(d.join("main.sg")).unwrap().contains("fn main() uses console {"), "{}", out);
    let (code, _, err) = sigra(&d, &["check", "main.sg"]);
    assert_eq!(code, 0, "{}", err);
}

#[test]
fn independent_faults_get_one_fix_each_verified_together() {
    if !have_clang() {
        eprintln!("skipping: clang is needed");
        return;
    }
    let src = "fn fee(amount: Int) -> Int {\n    if amount > 100 {\n        0\n    } else {\n        5\n    }\n}\n\nfn last_index(xs: List<Int>) -> Int {\n    xs.len() - 2\n}\n\nfn main() uses console {\n    println(fee(120))\n    println(last_index([1, 2]))\n}\n\ntest \"large orders ship free\" {\n    assert(fee(100) == 0)\n}\n\ntest \"small orders pay\" {\n    assert(fee(20) == 5)\n}\n\ntest \"last of three\" {\n    assert(last_index([7, 8, 9]) == 2)\n}\n\ntest \"last of one\" {\n    assert(last_index([7]) == 0)\n}\n";
    let d = case("two_faults", src);
    let (code, out, err) = sigra(&d, &["repair", "--json", "main.sg"]);
    assert_eq!((code, field(&out, "outcome").as_deref()), (0, Some("patched")), "{}{}", out, err);
    assert_eq!(out.matches("\"replacement\"").count(), 2, "one change per fault: {}", out);
    let (code, out, _) = sigra(&d, &["repair", "--apply", "main.sg"]);
    assert_eq!(code, 0, "{}", out);
    let fixed = std::fs::read_to_string(d.join("main.sg")).unwrap();
    assert!(fixed.contains("if amount >= 100") && fixed.contains("xs.len() - 1"), "{}", fixed);
    let (code, out, _) = sigra(&d, &["test", "main.sg"]);
    assert_eq!(code, 0, "{}", out);
    let _ = std::fs::remove_dir_all(&d);
}
