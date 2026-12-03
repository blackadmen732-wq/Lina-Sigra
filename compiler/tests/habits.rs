// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! What a programmer or an agent coming from Rust, C++ or Python writes by habit: each either
//! works in Sigra or gets one diagnostic whose fix is right. Found while writing the agent
//! benchmark's reference solutions, where each of these cost a round of repair.

use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(name: &str, src: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sigra-habits-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("main.sg");
    std::fs::write(&f, src).unwrap();
    f
}

fn sigra(args: &[&str], file: &Path) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).arg(file).env_remove("SIGRA_LANG").output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into(), String::from_utf8_lossy(&out.stderr).into())
}

#[test]
fn character_literals_and_words_work_as_they_do_elsewhere() {
    let f = scratch("works", "fn main() uses console {\n    let line = \"  (a [b])  {c} \"\n    var depth = 0\n    for i in 0..line.len() {\n        let c = line.byte(i)\n        if c == '(' || c == '[' || c == '{' {\n            depth += 1\n        }\n    }\n    println(depth)\n    println(line.split_whitespace().join(\",\"))\n}\n");
    let (code, out, err) = sigra(&["run"], &f);
    assert_eq!((code, out.as_str()), (0, "3\n(a,[b]),{c}\n"), "{}", err);
}

#[test]
fn a_string_in_single_quotes_gets_one_fix_that_works() {
    let f = scratch("quotes", "fn main() uses console {\n    let name = 'it\\'s \"Sigra\"'\n    println(name)\n}\n");
    let (code, _, err) = sigra(&["check"], &f);
    assert_eq!(code, 1);
    assert_eq!(err.matches("error[").count(), 1, "{}", err);
    assert!(err.contains("error[E0107]: strings use double quotes"), "{}", err);
    let (code, _, err) = sigra(&["fix"], &f);
    assert_eq!(code, 0, "{}", err);
    let (code, out, err) = sigra(&["run"], &f);
    assert_eq!((code, out.as_str()), (0, "it's \"Sigra\"\n"), "{}", err);
}

#[test]
fn a_misspelt_method_is_fixed_only_to_one_that_takes_the_same_arguments() {
    // `split` takes a separator: renaming `splitt()` to it would only move the error
    let f = scratch("arity", "fn main() uses console {\n    let s = \"a b\"\n    println(s.splitt().len())\n    println(s.splt(\" \").len())\n    println(s.trm())\n}\n");
    let (code, _, err) = sigra(&["check"], &f);
    assert_eq!(code, 1);
    assert_eq!(err.matches("= fix:").count(), 2, "{}", err);
    assert!(err.contains("fix: use the similar method: `split`") && err.contains("fix: use the similar method: `trim`"), "{}", err);
    sigra(&["fix"], &f); // exits 1: an error without a fix remains
    let (_, _, err) = sigra(&["check"], &f);
    assert_eq!(err.matches("error[").count(), 1, "{}", err);
    assert!(err.contains("no method `splitt`"), "{}", err);
}
