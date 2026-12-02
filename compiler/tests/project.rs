// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Projects: `sigra new`, `sigra.toml`, and commands that use the project when no file is given.

use std::path::{Path, PathBuf};
use std::process::Command;

fn sigra(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).current_dir(dir).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
}

fn have_clang() -> bool {
    Command::new("clang").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sigra-project-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_new_project_builds_runs_and_tests_without_naming_files() {
    if !have_clang() {
        eprintln!("skipping: clang is needed");
        return;
    }
    let d = temp("new");
    let (code, _, err) = sigra(&d, &["new", "hello"]);
    assert_eq!(code, 0, "{}", err);
    let p = d.join("hello");
    for f in ["sigra.toml", "src/main.sg", ".gitignore"] {
        assert!(p.join(f).is_file(), "{} was not created", f);
    }
    let (code, out, err) = sigra(&p, &["run"]);
    assert_eq!((code, out.as_str()), (0, "Hello, Sigra!\n"), "{}", err);
    let (code, out, err) = sigra(&p, &["test"]);
    assert_eq!(code, 0, "{}{}", out, err);
    assert!(out.contains("1 passed"), "{}", out);
    let (code, _, err) = sigra(&p, &["build"]);
    assert_eq!(code, 0, "{}", err);
    assert!(p.join("build/hello").is_file(), "the build goes where [build] output says");
    // from a directory inside the project too
    let (code, _, err) = sigra(&p.join("src"), &["check"]);
    assert_eq!(code, 0, "{}", err);
    let (code, _, err) = sigra(&p, &["fmt", "--check"]);
    assert_eq!(code, 0, "{}", err);
    // a project is not made twice
    let (code, _, err) = sigra(&d, &["new", "hello"]);
    assert_eq!(code, 2);
    assert!(err.contains("already has a sigra.toml"), "{}", err);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn project_settings_link_c_code_and_grant_effects() {
    if !have_clang() {
        eprintln!("skipping: clang is needed");
        return;
    }
    let d = temp("settings");
    std::fs::create_dir_all(d.join("c")).unwrap();
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("c/triple.c"), "#include <stdint.h>\nint64_t triple(int64_t x) { return 3 * x; }\n").unwrap();
    let cc = Command::new("clang").args(["-O1", "-c", "c/triple.c", "-o", "c/triple.o"]).current_dir(&d).output().unwrap();
    assert!(cc.status.success());
    std::fs::write(d.join("notes.txt"), "seven\n").unwrap();
    std::fs::write(
        d.join("sigra.toml"),
        "# a project that links C code and reads a file\n[package]\nname = \"settings\"\nversion = \"1.0.0\"\n\n[build]\nlink = [\n    \"c/triple.o\",\n]\n\n[run]\nallow = [\"fs.read\", \"env\"]\n\n[test]\nallow = [\"fs.read\"]\ntimeout = 5\n",
    )
    .unwrap();
    std::fs::write(
        d.join("src/main.sg"),
        "extern \"C\" {\n    fn triple(x: Int) -> Int\n}\n\nfn main() uses console, fs.read, env {\n    let words = read_file(\"notes.txt\").unwrap_or(\"\")\n    println(f\"{triple(14)} {words.trim()} {args()}\")\n}\n\ntest \"the file is there\" uses fs.read {\n    assert(read_file(\"notes.txt\").is_ok())\n}\n",
    )
    .unwrap();
    let (code, out, err) = sigra(&d, &["run", "--", "a", "b"]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(out, "42 seven [\"a\", \"b\"]\n");
    let (code, out, err) = sigra(&d, &["test"]);
    assert_eq!(code, 0, "{}{}", out, err);
    assert!(out.contains("1 passed"), "the test is granted fs.read: {}", out);
    // a file named on the command line still takes the project's settings
    let (code, out, err) = sigra(&d, &["run", "src/main.sg"]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.starts_with("42 seven"), "{}", out);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn mistakes_in_sigra_toml_are_reported_with_the_line() {
    let d = temp("errors");
    std::fs::write(d.join("main.sg"), "fn main() {}\n").unwrap();
    let cases = [
        ("[package]\nname = \"x\"\nmian = \"main.sg\"\n", "sigra.toml:3: unknown key `mian` in [package]", "did you mean `main`?"),
        ("[package]\nname = \"x\"\n[runn]\nallow = []\n", "unknown table [runn]", "did you mean [run]?"),
        ("[package]\nname = \"x\"\n[run]\nallow = [\"internet\"]\n", "unknown effect `internet`", "net"),
        ("[package]\nversion = \"1\"\n", "[package] needs a `name`", ""),
        ("[package]\nname = x\n", "line 2", "strings are quoted"),
        ("[package]\nname = \"x\"\n[test]\ntimeout = -1\n", "positive number of seconds", ""),
    ];
    for (toml, want, hint) in cases {
        std::fs::write(d.join("sigra.toml"), toml).unwrap();
        let (code, _, err) = sigra(&d, &["check"]);
        assert_eq!(code, 2, "{}", toml);
        assert!(err.contains(want) && err.contains(hint), "for\n{}\nwanted `{}` and `{}`, got:\n{}", toml, want, hint, err);
    }
    // outside any project, a command needs a file
    let outside = temp("outside");
    let (code, _, err) = sigra(&outside, &["check"]);
    assert_eq!(code, 2);
    assert!(err.contains("give a source file, or run it in a project"), "{}", err);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&outside);
}
