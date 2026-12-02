// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Native toolchain: compile LLVM IR and the C runtime with clang and link an executable.
//!
//! The runtime object is compiled once per (runtime source, compiler, flags) and cached in
//! `$SIGRA_CACHE_DIR`, `$XDG_CACHE_HOME/sigra` or `~/.cache/sigra`.
//!
//! Executables are cached there too, under `builds/`, by the SHA-256 of everything that goes into
//! them: the LLVM IR (which reflects every module of the program), the runtime, the optimisation
//! level and flags, the C compiler, and the link arguments with the contents of the files they
//! name. A build with the same inputs copies the cached executable instead of running clang.
//! Libraries named with `-l` are found by the linker, so the cache does not see them change;
//! `SIGRA_NO_CACHE=1` turns the cache off. The newest 1,024 executables are kept.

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

/// A name for a temporary file that no other process or thread uses at the same time: the
/// caches are shared by every build, including builds on parallel threads of one process.
fn unique_suffix() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!("{}.{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// Start a program that was just written. A process that writes executables on one thread while
/// another thread starts a process can hit "text file busy" (ETXTBSY): the other thread's child
/// holds the written file open until it executes its own program. That lasts moments, so the
/// start is retried briefly.
pub fn spawn_fresh(cmd: &mut Command) -> std::io::Result<std::process::Child> {
    let mut wait = 1;
    loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(26) && wait < 1000 => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                wait *= 2;
            }
            r => return r,
        }
    }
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
    let tmp = dir.join(format!("sigra_rt_{:016x}.{}.o", key, unique_suffix()));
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

/// The flags every program is compiled with, besides the optimisation level.
const PROGRAM_FLAGS: [&str; 3] = ["-Wno-override-module", "-ffunction-sections", "-fdata-sections"];

/// How many cached executables are kept.
const CACHED_BUILDS: usize = 1024;

/// The cache key of a build: the SHA-256 of all its inputs, or `None` when caching is off.
fn build_key(ll: &str, rt: &Path, opt: OptLevel, extra: &[String]) -> Option<String> {
    if std::env::var("SIGRA_NO_CACHE").map_or(false, |v| !v.is_empty() && v != "0") {
        return None;
    }
    let mut h = crate::hash::Sha256::default();
    h.field(b"sigra build 1");
    h.field(env!("CARGO_PKG_VERSION").as_bytes());
    h.field(ll.as_bytes());
    h.field(rt.file_name().and_then(|n| n.to_str()).unwrap_or("").as_bytes());
    h.field(format!("{:?} {}", opt, PROGRAM_FLAGS.join(" ")).as_bytes());
    // the C compiler: its name, and the size and date of the binary it resolves to
    let cc = cc();
    h.field(cc.as_bytes());
    let resolved = if cc.contains('/') {
        Some(PathBuf::from(&cc))
    } else {
        std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(&cc)).find(|f| f.is_file()))
    };
    if let Some(meta) = resolved.and_then(|f| std::fs::metadata(f).ok()) {
        h.field(format!("{} {:?}", meta.len(), meta.modified().ok()).as_bytes());
    }
    // link arguments, and the contents of the files they name
    for a in extra {
        h.field(a.as_bytes());
        if !a.starts_with('-') {
            match std::fs::read(a) {
                Ok(bytes) => h.field(&bytes),
                Err(_) => h.field(b"(missing)"),
            }
        }
    }
    Some(h.hex())
}

/// Keep a copy of a fresh build, and drop the oldest ones beyond the limit.
fn store_build(exe: &Path, cached: &Path) {
    let Some(dir) = cached.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    // copy under a temporary name, then rename, so that no reader sees a partial file
    let tmp = dir.join(format!(".{}.{}", cached.file_name().and_then(|n| n.to_str()).unwrap_or("build"), unique_suffix()));
    if std::fs::copy(exe, &tmp).is_ok() && std::fs::rename(&tmp, cached).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut builds: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if builds.len() > CACHED_BUILDS {
        builds.sort();
        for (_, p) in &builds[..builds.len() - CACHED_BUILDS] {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Compile `ll` (LLVM IR text) into an executable at `exe`, plus extra link arguments. A build
/// with the same inputs as a cached one copies it instead.
pub fn link(ll: &str, exe: &Path, opt: OptLevel, extra: &[String]) -> Result<(), String> {
    let rt = runtime_object()?;
    let cached = build_key(ll, &rt, opt, extra).map(|k| cache_dir().join("builds").join(k));
    if let Some(c) = &cached {
        if c.is_file() && std::fs::copy(c, exe).is_ok() {
            // a hit counts as recent use, so the pruning keeps it
            if let Ok(f) = std::fs::File::options().append(true).open(c) {
                let _ = f.set_modified(std::time::SystemTime::now());
            }
            return Ok(());
        }
    }
    let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let ll_path = dir.join(format!(".{}.{}.ll", exe.file_name().and_then(|s| s.to_str()).unwrap_or("out"), unique_suffix()));
    std::fs::write(&ll_path, ll).map_err(|e| format!("cannot write {}: {}", ll_path.display(), e))?;
    let level = match opt {
        OptLevel::Debug => "-O0",
        OptLevel::Release => "-O2",
    };
    // drop the runtime functions the program never calls
    let gc = if cfg!(target_os = "macos") { "-Wl,-dead_strip" } else { "-Wl,--gc-sections" };
    let out = Command::new(cc())
        .arg(level)
        .args(PROGRAM_FLAGS)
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
    if let Some(c) = &cached {
        store_build(exe, c);
    }
    Ok(())
}
