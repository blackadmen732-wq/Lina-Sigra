// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The build cache: an unchanged program is not rebuilt; a change to any module, or to a linked
//! file, is; `SIGRA_NO_CACHE=1` turns the cache off.

use std::path::{Path, PathBuf};
use std::process::Command;

fn have_clang() -> bool {
    Command::new("clang").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn sigra(dir: &Path, cache: &Path, args: &[&str], no_cache: bool) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sigra"));
    cmd.args(args).current_dir(dir).env("SIGRA_CACHE_DIR", cache).env_remove("SIGRA_NO_CACHE");
    if no_cache {
        cmd.env("SIGRA_NO_CACHE", "1");
    }
    let o = cmd.output().unwrap();
    assert!(o.status.success(), "sigra {:?}: {}", args, String::from_utf8_lossy(&o.stderr));
    let run = Command::new(dir.join("app")).output().unwrap();
    String::from_utf8_lossy(&run.stdout).to_string()
}

fn cached(cache: &Path) -> usize {
    std::fs::read_dir(cache.join("builds")).map(|d| d.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).count()).unwrap_or(0)
}

#[test]
fn a_build_is_reused_only_while_its_inputs_are_the_same() {
    if !have_clang() {
        eprintln!("skipping: clang is needed");
        return;
    }
    let d: PathBuf = std::env::temp_dir().join(format!("sigra-build-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let cache = d.join("cache");
    std::fs::write(d.join("util.sg"), "pub fn label() -> String {\n    \"one\"\n}\n").unwrap();
    std::fs::write(d.join("main.sg"), "import util\n\nextern \"C\" {\n    fn bonus() -> Int\n}\n\nfn main() uses console {\n    println(f\"{util.label()} {bonus()}\")\n}\n").unwrap();
    let object = |value: i64| {
        std::fs::write(d.join("bonus.c"), format!("#include <stdint.h>\nint64_t bonus(void) {{ return {}; }}\n", value)).unwrap();
        let cc = Command::new("clang").args(["-c", "bonus.c", "-o", "bonus.o"]).current_dir(&d).output().unwrap();
        assert!(cc.status.success());
    };
    object(1);
    let build = ["build", "main.sg", "-o", "app", "--link", "bonus.o"];

    assert_eq!(sigra(&d, &cache, &build, false), "one 1\n");
    assert_eq!(cached(&cache), 1, "the first build is stored");
    assert_eq!(sigra(&d, &cache, &build, false), "one 1\n");
    assert_eq!(cached(&cache), 1, "an unchanged program reuses its build");

    // a change in an imported module
    std::fs::write(d.join("util.sg"), "pub fn label() -> String {\n    \"two\"\n}\n").unwrap();
    assert_eq!(sigra(&d, &cache, &build, false), "two 1\n");
    assert_eq!(cached(&cache), 2);

    // a change in a linked object file
    object(5);
    assert_eq!(sigra(&d, &cache, &build, false), "two 5\n");
    assert_eq!(cached(&cache), 3);

    // back to an earlier state: that build is reused
    std::fs::write(d.join("util.sg"), "pub fn label() -> String {\n    \"one\"\n}\n").unwrap();
    object(1);
    assert_eq!(sigra(&d, &cache, &build, false), "one 1\n");
    assert_eq!(cached(&cache), 3, "the build of an earlier state is still there");

    // a debug build is a different build
    let debug = ["build", "--debug", "main.sg", "-o", "app", "--link", "bonus.o"];
    assert_eq!(sigra(&d, &cache, &debug, false), "one 1\n");
    assert_eq!(cached(&cache), 4);

    // SIGRA_NO_CACHE=1: built, not stored
    std::fs::write(d.join("util.sg"), "pub fn label() -> String {\n    \"three\"\n}\n").unwrap();
    assert_eq!(sigra(&d, &cache, &build, true), "three 1\n");
    assert_eq!(cached(&cache), 4);
    let _ = std::fs::remove_dir_all(&d);
}
