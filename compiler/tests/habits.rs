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

#[test]
fn a_for_loop_over_a_temporary_owns_its_elements() {
    // moving the loop variable out is allowed when the list is a temporary nothing else can see;
    // `break`, `continue` and `return` drop exactly the elements not yet visited
    let f = scratch("consume", "struct Item {\n    name: String,\n    tags: List<String>,\n}\n\nfn items() -> List<Item> {\n    [Item { name: \"a\", tags: [\"x\"] }, Item { name: \"b\", tags: [] }, Item { name: \"c\", tags: [\"y\", \"z\"] }]\n}\n\nfn find(name: String) -> Option<Item> {\n    for it in items() {\n        if it.name == name {\n            return Some(it)\n        }\n    }\n    None\n}\n\nfn main() uses console {\n    var best = \"\"\n    for w in \"the quick brown fox\".split_whitespace() {\n        if w.len() > best.len() {\n            best = w\n        }\n    }\n    var kept: List<Item> = []\n    for it in items() {\n        if it.name == \"b\" {\n            continue\n        }\n        kept.push(it)\n    }\n    for it in items() {\n        if it.name == \"b\" {\n            break\n        }\n    }\n    println(f\"{best} {kept.len()} {find(\"c\").unwrap().tags.len()} {find(\"q\").is_none()}\")\n}\n");
    let (code, out, err) = sigra(&["run"], &f);
    assert_eq!((code, out.as_str()), (0, "quick 2 2 true\n"), "{}", err);
    // and nothing leaks or is freed twice, where valgrind is installed to check
    if Command::new("valgrind").arg("--version").output().is_ok() {
        let exe = f.with_file_name("program");
        let (code, _, err) = sigra(&["build", "-o", exe.to_str().unwrap()], &f);
        assert_eq!(code, 0, "{}", err);
        let out = Command::new("valgrind").args(["--leak-check=full", "--errors-for-leak-kinds=all", "--error-exitcode=9", "-q"]).arg(&exe).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    }
}
