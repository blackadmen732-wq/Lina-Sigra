// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Robustness: broken programs must produce diagnostics, never a compiler crash.
//!
//! Two generators with fixed seeds (so failures are reproducible): random token soups, and
//! random mutations of real programs (the examples and the conformance suite). Programs that
//! still type-check also go through lowering and LLVM IR emission.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sigra::diag::Diags;
use sigra::semantic::analyze;
use sigra::semantic::collect::MemLoader;

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Analyse (and, if clean, lower and emit) one program, then run the code intelligence views on
/// it. Returns false if the compiler panicked.
fn survives(src: &str) -> bool {
    let src = src.to_string();
    let r = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let path = PathBuf::from("/fuzz/main.sg");
            let mut files = HashMap::new();
            files.insert(path.clone(), src);
            let mut loader = MemLoader(files.clone());
            let mut diags = Diags::default();
            if let Ok(prog) = analyze(&path, &mut loader, &mut diags) {
                if !diags.has_errors() && prog.main.is_some() {
                    let mut ir = sigra::ir::lower::lower_program(&prog);
                    sigra::optimizer::optimize(&mut ir);
                    let _ = sigra::backend::llvm::emit(&ir);
                }
                let tests = sigra::testing::tests_of(&prog);
                if !diags.has_errors() && !tests.is_empty() {
                    let mut ir = sigra::ir::lower::lower_tests(&prog, &tests);
                    sigra::optimizer::optimize(&mut ir);
                    let _ = sigra::backend::llvm::emit(&ir);
                }
            }
            // The code intelligence tools analyse past errors, so they get their own run.
            let mut loader = MemLoader(files);
            let mut diags = Diags::default();
            if let Ok((prog, complete)) = sigra::semantic::analyze_tolerant(&path, &mut loader, &mut diags) {
                let model = sigra::intel::Model::build(&prog, &path, complete);
                let dead = sigra::deadcode::find(&model);
                let _ = sigra::deadcode::text(&model, &sigra::deadcode::at_least(&dead, "low"));
                let _ = model.symbols_text(None);
                let _ = model.graph_text();
                let _ = model.graph_dot();
                let _ = model.index_json(&diags).to_pretty();
                for s in model.symbols.iter().filter(|s| s.target.is_some()) {
                    let _ = model.impact(s, true);
                }
            }
        })
        .unwrap()
        .join();
    r.is_ok()
}

/// Compare two versions of a program the way `sigra gate` does. Returns false on a panic.
fn gate_survives(before: &str, after: &str) -> bool {
    let (before, after) = (before.to_string(), after.to_string());
    let r = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let path = PathBuf::from("/fuzz/main.sg");
            let snapshot = |src: String| {
                let mut loader = MemLoader(HashMap::from([(path.clone(), src)]));
                let mut diags = Diags::default();
                let (prog, complete) = sigra::semantic::analyze_tolerant(&path, &mut loader, &mut diags).unwrap();
                let model = sigra::intel::Model::build(&prog, &path, complete);
                sigra::gate::Snapshot::from_model(&model, &diags)
            };
            let (a, b) = (snapshot(before), snapshot(after));
            let policy = sigra::gate::Policy { no_api_changes: true, no_new_warnings: true, max_files: Some(0), max_lines: Some(0), max_functions: Some(0), ..Default::default() };
            let report = sigra::gate::compare("main.sg", "base", &a, &b, &policy);
            let _ = report.text();
            let _ = report.json().to_pretty();
        })
        .unwrap()
        .join();
    r.is_ok()
}

const POOL: &[&str] = &[
    "fn", "main", "(", ")", "{", "}", "let", "var", "x", "y", "=", "+", "-", "*", "/", "%", "==", "<", ">=", "&&", "||", "!",
    "if", "else", "while", "for", "in", "0..3", "match", "=>", "_", "Some", "None", "Ok", "Err", "return", "break", "continue",
    "struct", "enum", "impl", "P", "Q", ":", ",", ".", "Int", "String", "List<Int>", "Option<Int>", "[", "]", "1", "2.5",
    "\"s\"", "f\"{x}\"", "true", "false", "uses", "console", "println", "mut", "own", "self", "?", "requires", "ensures",
    "import", "pub", "const", "extern", "\"C\"", "->", "\n", "\n", "\n", "//", "/*", "*/", "len", "push", "clone", "test", "panics",
    "assert",
];

#[test]
fn random_token_programs_never_crash_the_compiler() {
    let mut rng = Rng(0x5167_7a00_2026);
    let mut crashes = Vec::new();
    for _ in 0..2500 {
        let n = 1 + rng.below(40);
        let mut src = String::new();
        for _ in 0..n {
            src.push_str(POOL[rng.below(POOL.len())]);
            src.push(' ');
        }
        if !survives(&src) {
            crashes.push(src);
        }
    }
    for c in crashes.iter().take(5) {
        eprintln!("compiler crashed on:\n{}\n", c);
    }
    assert!(crashes.is_empty(), "{} programs crashed the compiler", crashes.len());
}

fn corpus() -> Vec<String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut out = Vec::new();
    let mut add_dir = |dir: &Path, ext: &str| {
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().map_or(false, |x| x == ext)).collect();
            files.sort();
            for f in files {
                let text = std::fs::read_to_string(&f).unwrap_or_default();
                if ext == "sgt" {
                    for case in sigra::conformance::parse_suite(&f).unwrap_or_default() {
                        out.push(case.source);
                    }
                } else {
                    out.push(text);
                }
            }
        }
    };
    add_dir(&root.join("examples"), "sg");
    add_dir(&root.join("tests/conformance"), "sgt");
    // programs written with other languages' habits reach the parser's and checker's fix paths
    add_dir(&root.join("compiler/tests/habits"), "sg");
    out
}

#[test]
fn mutated_programs_never_crash_the_compiler() {
    let corpus = corpus();
    assert!(corpus.len() > 50);
    // `SIGRA_FUZZ_SEED` and `SIGRA_FUZZ_ROUNDS` run a different or longer search
    let mut rng = Rng(env_u64("SIGRA_FUZZ_SEED", 0x0dd_ba11_5167));
    let rounds = env_u64("SIGRA_FUZZ_ROUNDS", 2500);
    let noise = ['{', '}', '(', ')', '[', ']', '"', ':', '.', ',', '?', '\n', ' ', 'x', '1', '=', '<', '>', '!', '&', '|', '-', 'é', '\t', '\''];
    let mut crashes = Vec::new();
    for _ in 0..rounds {
        let base = &corpus[rng.below(corpus.len())];
        let mut chars: Vec<char> = base.chars().collect();
        let edits = 1 + rng.below(4);
        for _ in 0..edits {
            if chars.is_empty() {
                break;
            }
            let at = rng.below(chars.len());
            match rng.below(5) {
                0 => {
                    chars.remove(at);
                }
                1 => chars.insert(at, noise[rng.below(noise.len())]),
                2 => {
                    let len = (1 + rng.below(20)).min(chars.len() - at);
                    chars.drain(at..at + len);
                }
                3 => {
                    let b = rng.below(chars.len());
                    chars.swap(at, b);
                }
                _ => chars.truncate(at),
            }
        }
        let src: String = chars.into_iter().collect();
        if !survives(&src) || !gate_survives(base, &src) {
            crashes.push(src);
        }
    }
    for c in crashes.iter().take(3) {
        eprintln!("compiler crashed on:\n{}\n----", c);
    }
    assert!(crashes.is_empty(), "{} mutated programs crashed the compiler", crashes.len());
}
