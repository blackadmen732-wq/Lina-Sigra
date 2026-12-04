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

/// Small programs in `tests/habits/` (six from round 4, five from round 5), written the way they come out from habit in Rust or
/// Python (`Map::new()`, `&String`, `let mut`, `;`, `.iter().sum()`, `"{x}"` without the `f`,
/// `.chars()`, `contains_key`, a key moved and then used). Each must reach a program that builds
/// and prints the right output with `sigra fix` alone. Before round 4 of the improvement log, two
/// of the six did; the other four stopped at an error without a fix, or compiled and printed
/// `{k}` literally.
#[test]
fn habit_programs_build_and_run_with_sigra_fix_alone() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/habits");
    let cases = [
        ("wordfreq", "b a\nA c\n", "a 2\nb 1\nc 1\n"),
        ("sortnums", "5\n x\n-2\n10\n", "min=-2 max=10 sum=13\n"),
        ("reverse", "a b c\nhello world\n", "c b a\nworld hello\n"),
        ("fizz", "5\n", "1\n2\nFizz\n4\nBuzz\n"),
        ("point", "0,0\n3,4\n1,1\n", "2\n"),
        ("anagram", "listen\nsilent\nabc\ncab\nzz\n", "listen silent\nabc cab\nzz\n"),
        // round 5: `Account::new`, `Vec<&str>`, `println("{}", e)`, `Account { name }` moving a
        // borrowed parameter, `ref b`, assigning the matched value in an arm, a generic `push`
        ("bank", "dep 100\nwd 30\nwd 500\n", "error: insufficient funds\nann: 70\n"),
        ("stack", "", "16\n9\n4\n1\n0\n"),
        ("shapes", "circle 1\nrect 2 3\n", "9.14\n"),
        ("count_chars", "ab1 2!\n", "letters=2 digits=2 others=2\n"),
        ("maxline", "ab\nabcd\nx\n", "abcd\n"),
        // round 6: sorting records by a field, written as the closure error's help says
        ("grades", "ann,95\nbob,70\ncid,88\ndee,95\n", "ann 95 A\ndee 95 A\ncid 88 B\nbob 70 C\naverage 87\n"),
        // round 8: Python's `strip`/`upper`/`startswith`, Rust's `parse::<i64>()`, `iter().min()`,
        // `&self`, `vec![...]`, `as f64`, `for (i, x) in xs.iter().enumerate()`
        ("upper", " hello \n\nworld\n", "HELLO\nWORLD\n"),
        ("sum_lines", "3\nx\n4\n", "7\n"),
        ("minmax", "5\n2\n9\n", "2 9\n"),
        ("cart", "", "18.00\n"),
        ("numbered", "a\nb\n", "1: a\n2: b\n"),
        ("errcount", "# error\nERROR x\nok\nan error\n", "2\n"),
        // round 9: `*m.entry(k).or_insert(0) += 1`, `#[derive(...)]`, `println!("{:?}", x)`,
        // `loop`, `contains_key` with `println!("{}", m.get("k").unwrap())`, `&'static str`,
        // `parse()` without a type
        ("entry_count", "b a\na c\n", "a 2\nb 1\nc 1\n"),
        ("derive_point", "", "same\nPoint { x: 1, y: 2 }\n"),
        ("join_lines", "x\ny\n", "x,y,\n"),
        ("loops", "", "3 -2\n"),
        ("map_set", "", "30\n1\n"),
        ("classify", "-3\n0\n5\n", "neg\nzero\npos\n"),
        // round 10: Python's `len(x)`, `int(s)`, `str(n)`, `" ".join(xs)`, `s.replace`; JavaScript's
        // `const`, `.length`, `===`, `console.log`; Go's `:=`, `var y Int`, `fmt.Println`; C-style
        // `for` loops; C++'s `push_back`, `emplace_back`, `size`, `front`, `back`
        ("py_builtins", "3\n\n4\n", "7 2\n"),
        ("js_find", "", "found\n"),
        ("go_sum", "", "12\n"),
        ("cpp_vector", "", "1\n2\n3\n1\n3\n"),
        ("py_strings", "a b\n", "o b\n2\n"),
        ("find_index", "", "1\nmissing\n"),
        // round 11: larger Rust programs: `Op::Add(n)` arms, `impl` with `&mut self` and `Self`,
        // `<T: PartialOrd + Copy>(xs: &[T])` with `for &x in xs`, `m.get(k).copied()`, `*n`
        ("enum_ops", "", "2\n"),
        ("counter", "", "7\n"),
        ("largest", "", "9\n1.5\n"),
        ("inventory", "", "5 0\n"),
        // round 12: ownership mistakes in Sigra syntax: a string pushed twice, a field used after
        // it moved, an `own` parameter called twice, a borrowed parameter or `self` changed, a
        // `let` changed
        ("own_twice", "a\nb\n", "2 2\n"),
        ("own_field", "", "ann 2 ann\n"),
        ("own_param", "", "HI HI hi\n"),
        ("own_return", "", "x\n2\n"),
        ("own_mut_param", "", "[0, 1]\n"),
        ("own_loop", "", "[\"row\", \"row\", \"row\"]\nrow\n"),
        ("own_mut_self", "", "[4]\n"),
        ("own_let_loop", "", "6\n"),
        ("own_longest", "", "abc\n"),
        // round 13: type mistakes: `10.0 / n`, an Int where a Float is declared, `"text" + n`,
        // an `Option` where its value is expected, a value returned where an `Option` is
        ("ty_mix", "", "3.33 1.0\n"),
        ("ty_concat", "", "count: 4\n"),
        ("ty_option", "4\n", "8\n"),
        ("ty_return", "", "2.0\n"),
        ("ty_some", "", "4\n"),
        // round 14: list methods from other languages (`dedup`, `first`, `any`, `retain`, ...) in the prelude
        ("list_tools", "", "[5, 3, 9, 1]\n[9, 5]\n5\nbig: 1\n2\n"),
        // round 15: map, set, number and string methods under other languages' names; `a; b` on one line
        ("seen_set", "", "1 2\n"),
        ("set_ops", "", "[1, 2, 3, 4]\n[2, 3]\n[1]\nfalse\n"),
        ("clamp", "", "10 1.0\n-1\n"),
        ("str_find", "", "5 1\na\n"),
        ("str_misc", "", "olleh\n-1\n3\n"),
        ("palindrome", "", "true false\n"),
        // round 16: operators from Python, C and JavaScript (`and`, `not in`, `**`, `elif`, `i++`, `c ? a : b`)
        ("py_ops", "", "3\n1024\n"),
        ("py_elif", "", "true false\n"),
        ("js_incr", "", "xy\n1\n"),
        ("ternary", "", "odd\n"),
        ("not_in", "", "missing\nnone\n"),
        ("while_let", "", "6\n"),
        // round 17: `Ok`/`Err` arms on an `Option`, range patterns, `u32`, `println!()`
        ("result_match", "", "42\nbad age: x\n"),
        ("range_match", "", "A B C \n"),
        ("counter_new", "", "2\n"),
    ];
    for (name, input, want) in cases {
        let f = scratch(&format!("corpus-{}", name), &std::fs::read_to_string(dir.join(format!("{}.sg", name))).unwrap());
        let mut runs = 0;
        while sigra(&["check"], &f).0 != 0 {
            let (_, out, err) = sigra(&["fix"], &f);
            assert!(out.contains("fixed") || err.contains("fixed"), "{}: stuck without a fix:\n{}", name, sigra(&["check"], &f).2);
            runs += 1;
            assert!(runs <= 6, "{}: still failing after {} runs of sigra fix", name, runs);
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_sigra")).arg("run").arg(&f).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{}", name);
    }
}

#[test]
fn a_semicolon_does_not_hide_the_other_errors_on_its_line() {
    let f = scratch("semi", "fn main() uses console {\n    let mut n = 1;\n    n += 1;\n    println(n);\n}\n");
    let (_, _, err) = sigra(&["check"], &f);
    assert!(err.contains("error[E0201]: Sigra declares a variable that changes with `var`"), "{}", err);
    assert_eq!(err.matches("= fix:").count(), err.matches("error[").count(), "{}", err);
    sigra(&["fix"], &f);
    let (code, out, err) = sigra(&["run"], &f);
    assert_eq!((code, out.as_str()), (0, "2\n"), "{}", err);
}

#[test]
fn a_similar_name_that_would_change_the_meaning_is_never_a_fix() {
    // each of these is one edit from a real method, which builds but does something else
    for (call, near) in [
        ("xs.pop_front()", "pop"),
        ("xs.sort_desc()", "sort"),
        ("xs.last_index()", "last"),
        ("xs.max_by_key()", "max"),
    ] {
        let f = scratch("meaning", &format!("fn main() uses console {{\n    var xs = [3, 1, 2]\n    println({})\n}}\n", call));
        let (code, _, err) = sigra(&["check"], &f);
        assert_eq!(code, 1, "{}", err);
        assert!(!err.contains("= fix:"), "{} must get no fix:\n{}", call, err);
        let (_, _, err) = sigra(&["fix"], &f);
        assert!(!std::fs::read_to_string(&f).unwrap().contains(&format!("xs.{}()", near)), "{} was rewritten to {}: {}", call, near, err);
    }
    // a one-letter name is close to every other one-letter name
    let f = scratch("short", "fn main() uses console {\n    let s = 1\n    println(n)\n}\n");
    let (_, _, err) = sigra(&["check"], &f);
    assert!(err.contains("did you mean `s`?") && !err.contains("= fix:"), "{}", err);
}

#[test]
fn the_front_of_a_list_and_one_side_of_a_string_get_exact_fixes() {
    let f = scratch("front", "fn main() uses console {\n    var xs = [1, 2]\n    xs.push_front(9)\n    xs.unshift(xs.len())\n    println(xs)\n    println(f\"[{\"  a  \".trim_left()}|{\"  a  \".rstrip()}|{\"abc\".substring(1, 2)}]\")\n}\n");
    for _ in 0..3 {
        sigra(&["fix"], &f);
    }
    let (code, out, err) = sigra(&["run"], &f);
    assert_eq!((code, out.as_str()), (0, "[3, 9, 1, 2]\n[a  |  a|b]\n"), "{}", err);
}
