// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Sigra Bridge: a Sigra program linked with C, C++ and Rust code through the C ABI.
//! Skipped (with a message) when clang++ or rustc is not installed.

use std::path::PathBuf;
use std::process::Command;

fn have(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

#[test]
fn sigra_calls_c_cpp_and_rust() {
    if !have("clang") || !have("clang++") || !have("rustc") {
        eprintln!("skipping: clang, clang++ and rustc are needed for the interop test");
        return;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let out = std::env::temp_dir().join(format!("sigra-interop-{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    let run = |cmd: &mut Command| {
        let o = cmd.output().expect("tool runs");
        assert!(o.status.success(), "{:?} failed:\n{}", cmd, String::from_utf8_lossy(&o.stderr));
    };
    run(Command::new("clang").args(["-O2", "-c"]).arg(root.join("interop/c/clamp.c")).arg("-o").arg(out.join("clamp.o")));
    run(Command::new("clang++").args(["-O2", "-fno-exceptions", "-c"]).arg(root.join("interop/cpp/median.cpp")).arg("-o").arg(out.join("median.o")));
    run(Command::new("rustc").args(["-O", "--crate-type=staticlib", "-C", "panic=abort", "--edition", "2021"]).arg(root.join("interop/rust/lib.rs")).arg("-o").arg(out.join("librust_bridge.a")));

    let src = std::fs::read_to_string(root.join("interop/bridge.sg")).unwrap();
    let mut diags = sigra::diag::Diags::default();
    let mut loader = sigra::semantic::collect::MemLoader(std::iter::once((PathBuf::from("/bridge.sg"), src)).collect());
    let prog = sigra::semantic::analyze(std::path::Path::new("/bridge.sg"), &mut loader, &mut diags).unwrap();
    assert!(!diags.has_errors(), "bridge.sg has errors");
    let mut ir = sigra::ir::lower::lower_program(&prog);
    sigra::optimizer::optimize(&mut ir);
    let ll = sigra::backend::llvm::emit(&ir);
    let exe = out.join("bridge");
    let link: Vec<String> = vec![
        out.join("clamp.o").display().to_string(),
        out.join("median.o").display().to_string(),
        out.join("librust_bridge.a").display().to_string(),
        "-lstdc++".into(),
        "-lpthread".into(),
        "-ldl".into(),
    ];
    sigra::backend::toolchain::link(&ll, &exe, sigra::backend::toolchain::OptLevel::Release, &link).unwrap();
    let got = Command::new(&exe).output().unwrap();
    let want = std::fs::read_to_string(root.join("interop/bridge.out")).unwrap();
    assert_eq!(String::from_utf8_lossy(&got.stdout).trim_end(), want.trim_end());
    let (_, foreign) = sigra::driver::footprint(&prog);
    assert_eq!(foreign.len(), 30, "every foreign function is listed in the footprint");
    let _ = std::fs::remove_dir_all(&out);
}
