// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
use std::{fs, process::Command};

#[test]
fn append_fast_path_preserves_growth_ownership_and_capacity_safety() {
    let dir = std::env::temp_dir().join(format!("sigra-velocity-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.sg");
    let exe = dir.join("app");
    let compiler = env!("CARGO_BIN_EXE_sigra");
    fs::write(&src, r#"
struct Vertex { x: Float, y: Float, z: Float }
fn main() uses console {
    var vertices: List<Vertex> = List.with_capacity(2)
    for i in 0..1000 {
        vertices.push(Vertex { x: i.to_float(), y: 2.0, z: 3.0 })
    }
    assert(vertices.len() == 1000)
    assert(vertices[0].x == 0.0)
    assert(vertices[999].x == 999.0)
    var names: List<String> = []
    for i in 0..100 {
        names.push(f"vertex-{i}")
    }
    assert(names[99] == "vertex-99")
    assert(names[0] == "vertex-0")
    println("ok")
}
"#).unwrap();
    let ir = Command::new(compiler).arg("build").arg("--emit-llvm").arg(&src).output().unwrap();
    assert!(ir.status.success(), "{}", String::from_utf8_lossy(&ir.stderr));
    let ir = String::from_utf8(ir.stdout).unwrap();
    assert!(ir.contains("icmp uge i64"));
    assert!(ir.contains("call void @sg_list_reserve"));
    let build = |src: &std::path::Path| {
        let o = Command::new(compiler).arg("build").arg(src).arg("-o").arg(&exe)
            .output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    build(&src);
    let run = Command::new(&exe).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    assert_eq!(run.stdout, b"ok\n");

    // Impossible allocation must fail before any write, even when multiplication wraps.
    for code in [
        "fn main() { let v: List<Int> = List.with_capacity(2305843009213693952) }",
        "fn main() { let v: List<Int> = List.filled(2305843009213693952, 0) }",
    ] {
        fs::write(&src, code).unwrap();
        build(&src);
        let run = Command::new(&exe).output().unwrap();
        assert_eq!(run.status.code(), Some(102), "{}", String::from_utf8_lossy(&run.stderr));
        assert!(String::from_utf8_lossy(&run.stderr).contains("out of memory"));
    }
    fs::remove_dir_all(dir).unwrap();
}
