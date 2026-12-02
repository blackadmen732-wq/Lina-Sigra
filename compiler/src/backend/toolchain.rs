// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Native toolchain: compile LLVM IR and the C runtime with clang and link an executable.
//!
//! The runtime object is compiled once per (runtime source, compiler, flags) and cached in
//! `$SIGRA_CACHE_DIR`, `$XDG_CACHE_HOME/sigra` or `~/.cache/sigra`.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const RUNTIME_SOURCE: &str = include_str!("../../../runtime/sigra_rt.c");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptLevel {
    Debug,
    Release,
}

pub fn cc() -> String {
    std::env::var("SIGRA_CC").unwrap_or_else(|_| "clang".to_string())
}

/// FNV-1a, 64 bits: a fast, stable content hash (not for security).
pub fn fnv1a(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn cache_dir() -> PathBuf {
    if let Ok(d) = std::env::var("SIGRA_CACHE_DIR") {
        return PathBuf::from(d);
    }
    if let Ok(d) = std::env::var("XDG_CACHE_HOME") {
        return PathBuf::from(d).join("sigra");
    }
    if let Ok(h) = std::env::var("HOME") {
        return PathBuf::from(h).join(".cache").join("sigra");
    }
    std::env::temp_dir().join("sigra-cache")
}

/// Path of the compiled runtime object, building it if needed.
pub fn runtime_object() -> Result<PathBuf, String> {
    let cc = cc();
    let key = fnv1a(format!("{}\0{}\0-O2 -ffunction-sections -fdata-sections", RUNTIME_SOURCE, cc).as_bytes());
    let dir = cache_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create cache directory {}: {}", dir.display(), e))?;
    let obj = dir.join(format!("sigra_rt_{:016x}.o", key));
    if obj.exists() {
        return Ok(obj);
    }
    let src = dir.join(format!("sigra_rt_{:016x}.c", key));
    std::fs::write(&src, RUNTIME_SOURCE).map_err(|e| e.to_string())?;
    // write to a unique temporary name first so concurrent builds never see a partial file
    let tmp = dir.join(format!("sigra_rt_{:016x}.{}.o", key, std::process::id()));
    let out = Command::new(&cc)
        // one section per function, so that the linker leaves out what a program does not use
        .args(["-O2", "-std=c11", "-D_POSIX_C_SOURCE=200809L", "-ffp-contract=off", "-fno-strict-aliasing", "-ffunction-sections", "-fdata-sections", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&tmp)
        .output()
        .map_err(|e| format!("cannot run `{}`: {} (install clang, or set SIGRA_CC)", cc, e))?;
    if !out.status.success() {
        return Err(format!("compiling the runtime failed:\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    std::fs::rename(&tmp, &obj).map_err(|e| e.to_string())?;
    Ok(obj)
}

/// Compile `ll` (LLVM IR text) into an executable at `exe`, plus extra link arguments.
pub fn link(ll: &str, exe: &Path, opt: OptLevel, extra: &[String]) -> Result<(), String> {
    let rt = runtime_object()?;
    let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let ll_path = dir.join(format!(".{}.{}.ll", exe.file_name().and_then(|s| s.to_str()).unwrap_or("out"), std::process::id()));
    std::fs::write(&ll_path, ll).map_err(|e| format!("cannot write {}: {}", ll_path.display(), e))?;
    let level = match opt {
        OptLevel::Debug => "-O0",
        OptLevel::Release => "-O2",
    };
    // drop the runtime functions the program never calls
    let gc = if cfg!(target_os = "macos") { "-Wl,-dead_strip" } else { "-Wl,--gc-sections" };
    let out = Command::new(cc())
        .arg(level)
        .arg("-Wno-override-module")
        .arg("-ffunction-sections")
        .arg("-fdata-sections")
        .arg(&ll_path)
        .arg(&rt)
        .arg("-o")
        .arg(exe)
        .arg(gc)
        .arg("-lm")
        .args(extra)
        .output()
        .map_err(|e| format!("cannot run `{}`: {} (install clang, or set SIGRA_CC)", cc(), e))?;
    let _ = std::fs::remove_file(&ll_path);
    if !out.status.success() {
        return Err(format!("the native toolchain failed:\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(())
}
