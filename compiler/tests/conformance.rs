// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Runs the language conformance suite in `../tests/conformance/*.sgt`.
//! Set SIGRA_FILTER to run only matching cases.

use std::path::PathBuf;

#[test]
fn conformance_suite() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/conformance");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).expect("conformance directory").filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().map_or(false, |x| x == "sgt")).collect();
    files.sort();
    let filter = std::env::var("SIGRA_FILTER").ok();
    let outcomes = sigra::conformance::run_suites(&files, filter.as_deref()).expect("suite files parse");
    let failures: Vec<_> = outcomes.iter().filter(|o| o.failure.is_some()).collect();
    for f in &failures {
        eprintln!("\nFAIL {}:{} {}\n{}", f.case.file, f.case.line, f.case.name, f.failure.as_ref().unwrap());
    }
    eprintln!("\nconformance: {} cases, {} passed, {} failed", outcomes.len(), outcomes.len() - failures.len(), failures.len());
    assert!(failures.is_empty(), "{} conformance cases failed", failures.len());
}

/// The same suite with every program run under valgrind, where it is installed: no invalid read
/// or write anywhere, and no leak in a program that ends normally. Ownership promises both.
#[test]
fn conformance_suite_under_valgrind() {
    if std::process::Command::new("valgrind").arg("--version").output().is_err() {
        eprintln!("valgrind is not installed; skipped");
        return;
    }
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/conformance");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).expect("conformance directory").filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().map_or(false, |x| x == "sgt")).collect();
    files.sort();
    let outcomes = sigra::conformance::run_suites_with(&files, std::env::var("SIGRA_FILTER").ok().as_deref(), true).expect("suite files parse");
    let failures: Vec<_> = outcomes.iter().filter(|o| o.failure.is_some()).collect();
    for f in &failures {
        eprintln!("\nFAIL {}:{} {}\n{}", f.case.file, f.case.line, f.case.name, f.failure.as_ref().unwrap());
    }
    eprintln!("\nconformance under valgrind: {} cases, {} failed", outcomes.len(), failures.len());
    assert!(failures.is_empty(), "{} conformance cases failed under valgrind", failures.len());
}
