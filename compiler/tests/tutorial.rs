// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Runs `docs/TUTORIAL.md`: the tutorial builds one project step by step, and every program,
//! output, error and test result it shows is checked here.
//!
//! Conventions in the tutorial's code blocks:
//!
//! - a `sigra` block whose first line is `// PATH` is saved as PATH in the project;
//! - a block with `file=PATH` in its info string (`toml file=sigra.toml`) is saved as PATH;
//! - `text output` is what `sigra run` prints for the project as it stands;
//! - `text error=CODE` (optionally `check=PATH`) is what `sigra check` reports: it must fail
//!   with CODE, and the block's first line must be among the messages;
//! - `text panic` (optionally `run=PATH`) is a run that stops with a panic whose message contains
//!   the block's first line;
//! - `text test` is what `sigra test` prints, with the times left out;
//! - `bash` and other blocks are not run.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Block {
    info: String,
    text: String,
    line: usize,
}

fn blocks(md: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut cur: Option<Block> = None;
    for (i, line) in md.lines().enumerate() {
        match (&mut cur, line.strip_prefix("```")) {
            (None, Some(info)) => cur = Some(Block { info: info.trim().to_string(), text: String::new(), line: i + 1 }),
            (Some(_), Some(rest)) if rest.trim().is_empty() => out.push(cur.take().unwrap()),
            (Some(b), _) => {
                b.text.push_str(line);
                b.text.push('\n');
            }
            (None, None) => {}
        }
    }
    out
}

fn attr<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    info.split_whitespace().find_map(|w| w.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
}

fn sigra(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).current_dir(dir).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
}

/// Test output without its timings: `(2 ms)` and `in 0.06 s`.
fn untimed(s: &str) -> String {
    s.lines()
        .map(|l| {
            let l = match l.rfind(" (") {
                Some(i) if l.ends_with(" ms)") => &l[..i],
                _ => l,
            };
            match l.rfind(" in ") {
                Some(i) if l.ends_with(" s") && l.contains("passed") => l[..i].to_string(),
                _ => l.to_string(),
            }
        })
        .filter(|l| !l.starts_with("running "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

#[test]
fn the_tutorial_runs_as_written() {
    if Command::new("clang").arg("--version").output().map(|o| !o.status.success()).unwrap_or(true) {
        eprintln!("skipping: clang is needed");
        return;
    }
    let md_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../docs/TUTORIAL.md");
    let md = std::fs::read_to_string(&md_path).unwrap();
    // the tutorial starts with `sigra new blackfox`
    let top = std::env::temp_dir().join(format!("sigra-tutorial-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    std::fs::create_dir_all(&top).unwrap();
    let (code, _, err) = sigra(&top, &["new", "blackfox"]);
    assert_eq!(code, 0, "{}", err);
    let dir = top.join("blackfox");
    let mut failures = Vec::new();
    let mut checked = 0;
    for b in blocks(&md) {
        let at = format!("TUTORIAL.md:{}", b.line);
        let lang = b.info.split_whitespace().next().unwrap_or("");
        let words: Vec<&str> = b.info.split_whitespace().collect();
        if let Some(path) = attr(&b.info, "file") {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, &b.text).unwrap();
            continue;
        }
        if lang == "sigra" {
            if let Some(path) = b.text.lines().next().and_then(|l| l.strip_prefix("// ")).filter(|p| p.ends_with(".sg") && !p.contains(' ')) {
                let p = dir.join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(&p, &b.text).unwrap();
                // every file the tutorial shows is formatted
                if let Ok(f) = sigra::fmt::format(&b.text) {
                    if f != b.text {
                        failures.push(format!("{}: {} is not formatted; `sigra fmt` gives:\n{}", at, path, f));
                    }
                }
            }
            continue;
        }
        if lang != "text" {
            continue;
        }
        checked += 1;
        let want = b.text.trim_end().to_string();
        if words.contains(&"output") {
            let (code, out, err) = sigra(&dir, &["run"]);
            if code != 0 || out.trim_end() != want {
                failures.push(format!("{}: `sigra run` gave (exit {}):\n{}{}\nexpected:\n{}", at, code, out, err, want));
            }
        } else if words.contains(&"panic") {
            let args: Vec<&str> = match attr(&b.info, "run") {
                Some(f) => vec!["run", f],
                None => vec!["run"],
            };
            let (code, out, err) = sigra(&dir, &args);
            let first = want.lines().next().unwrap_or("");
            if code != 101 || !err.contains(first) {
                failures.push(format!("{}: expected a panic with `{}`; exit {}, stdout:\n{}stderr:\n{}", at, first, code, out, err));
            }
        } else if words.contains(&"test") {
            let (code, out, err) = sigra(&dir, &["test"]);
            if untimed(&out) != untimed(&want) {
                failures.push(format!("{}: `sigra test` gave (exit {}):\n{}{}\nexpected:\n{}", at, code, out, err, want));
            }
        } else if let Some(code_want) = attr(&b.info, "error") {
            let args: Vec<&str> = match attr(&b.info, "check") {
                Some(f) => vec!["check", f],
                None => vec!["check"],
            };
            let (code, _, err) = sigra(&dir, &args);
            let first = want.lines().next().unwrap_or("");
            if code == 0 || !err.contains(&format!("[{}]", code_want)) || !err.contains(first) {
                failures.push(format!("{}: expected {} with `{}`; exit {}:\n{}", at, code_want, first, code, err));
            }
        } else {
            checked -= 1;
        }
    }
    for f in &failures {
        eprintln!("\n{}", f);
    }
    eprintln!("\ntutorial: {} results checked, {} failures", checked, failures.len());
    assert!(checked >= 10, "the tutorial shows its results");
    assert!(failures.is_empty(), "{} tutorial blocks are wrong", failures.len());
    let _ = std::fs::remove_dir_all(&top);
}
