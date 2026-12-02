// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The exit criterion of Core 0.4: a multi-module program reads a file, calls a C library and a
//! Rust library through the Bridge, and passes `sigra test`. The program is `examples/desk`,
//! built here from a clean copy. Skipped (with a message) without clang and rustc.

use std::path::{Path, PathBuf};
use std::process::Command;

fn have(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let name = e.file_name();
        if name == "build" || name == ".sigra" {
            continue;
        }
        if e.path().is_dir() {
            copy_dir(&e.path(), &to.join(&name));
        } else {
            std::fs::copy(e.path(), to.join(&name)).unwrap();
        }
    }
}

fn sigra(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).current_dir(dir).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
}

#[test]
fn the_desk_reads_a_file_calls_c_and_rust_and_passes_its_tests() {
    if !have("clang") || !have("rustc") {
        eprintln!("skipping: clang and rustc are needed for the acceptance test");
        return;
    }
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../examples/desk");
    let dir = std::env::temp_dir().join(format!("sigra-acceptance-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&src, &dir);

    let b = Command::new("sh").arg("build.sh").current_dir(&dir).output().unwrap();
    assert!(b.status.success(), "build.sh: {}", String::from_utf8_lossy(&b.stderr));

    let (code, out, err) = sigra(&dir, &["test"]);
    assert_eq!(code, 0, "{}{}", out, err);
    assert!(out.contains("7 passed, 0 failed, 0 skipped"), "{}", out);

    let (code, out, err) = sigra(&dir, &["run"]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(
        out,
        "mon  35  RUN\ntue  62  WATCH\nwed  91  PAUSE\nthu  48  RUN\nfri  77  WATCH\nmean 62.6, spread 22.3, trend 7.00 points a day\ndecision for the week: WATCH\n"
    );

    // what it touches and what it trusts
    let (code, out, err) = sigra(&dir, &["effects"]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("This program can use: console, fs.read"), "{}", out);
    for f in ["stats_mean", "stats_stddev", "trend_slope_x100"] {
        assert!(out.contains(f), "{} is listed as trusted foreign code: {}", f, out);
    }
    let (code, _, err) = sigra(&dir, &["fmt", "--check"]);
    assert_eq!(code, 0, "{}", err);
    let _ = std::fs::remove_dir_all(&dir);
}
