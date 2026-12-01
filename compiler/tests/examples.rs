// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Builds every program in `../examples` and compares its output with `NAME.out`.

use std::path::PathBuf;

#[test]
fn examples_run_with_expected_output() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../examples");
    let mut cases = Vec::new();
    for e in std::fs::read_dir(&dir).expect("examples directory").flatten() {
        let p = e.path();
        if p.extension().map_or(false, |x| x == "sg") {
            let out = p.with_extension("out");
            if out.exists() {
                cases.push((p, out));
            }
        }
    }
    cases.sort();
    assert!(!cases.is_empty());
    let mut failed = 0;
    for (src, out) in &cases {
        let case = sigra::conformance::Case {
            name: src.display().to_string(),
            source: std::fs::read_to_string(src).unwrap(),
            stdout: Some(std::fs::read_to_string(out).unwrap()),
            ..Default::default()
        };
        let tmp = std::env::temp_dir().join(format!("sigra-example-{}-{}", std::process::id(), src.file_stem().unwrap().to_string_lossy()));
        std::fs::create_dir_all(&tmp).unwrap();
        if let Some(f) = sigra::conformance::run_case(&case, &tmp) {
            eprintln!("FAIL {}\n{}", src.display(), f);
            failed += 1;
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
    assert_eq!(failed, 0, "{} example(s) failed", failed);
}
