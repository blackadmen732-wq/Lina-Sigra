// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra fmt` on every Sigra program in the repository: the conformance cases (and their extra
//! modules), the examples, the standard library, the interop program and the benchmarks. For each
//! one that parses, formatting must keep exactly its tokens, give text that parses, and be
//! idempotent. The repository's own programs must already be formatted.

use std::path::{Path, PathBuf};

use sigra::diag::FileId;
use sigra::frontend::lexer::{lex, Tok};

/// The tokens of a program, without line breaks (the formatter keeps the lines, but a token may
/// move to the line of a block comment that ends before it), with `>=` and `>>` split into their
/// characters: `List<Int>=` is written `List<Int> =`, the way the parser reads it.
fn tokens(src: &str) -> Vec<String> {
    let (toks, _) = lex(src, FileId(0));
    let mut out = Vec::new();
    for t in toks {
        match t.tok {
            // an f-string records where its expressions are; compare its text instead
            Tok::FStr(_) => out.push(src[t.span.lo as usize..t.span.hi as usize].to_string()),
            Tok::Newline | Tok::Eof => {}
            Tok::Ge => out.extend([">".to_string(), "=".to_string()]),
            Tok::Shr => out.extend([">".to_string(), ">".to_string()]),
            Tok::Gt => out.push(">".into()),
            Tok::Assign => out.push("=".into()),
            other => out.push(format!("{:?}", other)),
        }
    }
    out
}

/// Line breaks that end statements: the formatter must not add or remove any.
fn statement_ends(src: &str) -> usize {
    lex(src, FileId(0)).0.iter().filter(|t| t.tok == Tok::Newline).count()
}

fn check(name: &str, src: &str) -> Option<String> {
    let out = match sigra::fmt::format(src) {
        Ok(o) => o,
        // programs with syntax errors (the conformance suite has many) are left alone
        Err(_) => return None,
    };
    if tokens(&out) != tokens(src) {
        return Some(format!("{}: formatting changed the tokens:\n{}", name, out));
    }
    if statement_ends(&out) != statement_ends(src) {
        return Some(format!("{}: formatting changed where statements end:\n{}", name, out));
    }
    match sigra::fmt::format(&out) {
        Ok(again) if again == out => None,
        Ok(again) => Some(format!("{}: formatting is not idempotent:\n--- once\n{}--- twice\n{}", name, out, again)),
        Err(_) => Some(format!("{}: the formatted text does not parse:\n{}", name, out)),
    }
}

fn sg_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            sg_files(&p, out);
        } else if p.extension().map_or(false, |x| x == "sg") {
            out.push(p);
        }
    }
}

#[test]
fn formatting_keeps_tokens_and_is_idempotent() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut failures = Vec::new();
    let mut formatted = 0;
    let suite = root.join("tests/conformance");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&suite).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().map_or(false, |x| x == "sgt")).collect();
    files.sort();
    for f in &files {
        for case in sigra::conformance::parse_suite(f).unwrap() {
            let name = format!("{}:{} {}", case.file, case.line, case.name);
            if sigra::fmt::format(&case.source).is_ok() {
                formatted += 1;
            }
            failures.extend(check(&name, &case.source));
            for (extra, text) in &case.extra_files {
                if extra.ends_with(".sg") {
                    failures.extend(check(&format!("{} ({})", name, extra), text));
                }
            }
        }
    }
    // the repository's own programs are formatted already
    let mut own = Vec::new();
    for dir in ["examples", "stdlib", "interop", "benchmarks"] {
        sg_files(&root.join(dir), &mut own);
    }
    own.sort();
    for p in &own {
        let src = std::fs::read_to_string(p).unwrap();
        let name = p.strip_prefix(&root).unwrap_or(p).display().to_string();
        failures.extend(check(&name, &src));
        match sigra::fmt::format(&src) {
            Ok(out) if out != src => failures.push(format!("{} is not formatted; `sigra fmt` gives:\n{}", name, out)),
            Ok(_) => {}
            Err(_) => failures.push(format!("{} does not parse", name)),
        }
    }
    for f in &failures {
        eprintln!("\n{}", f);
    }
    eprintln!("\nfmt: {} conformance programs formatted, {} repository files checked, {} failures", formatted, own.len(), failures.len());
    assert!(formatted > 300, "most conformance programs parse");
    assert!(failures.is_empty(), "{} formatting failures", failures.len());
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

/// The same program laid out badly: random indentation, random spaces between the tokens of a
/// line (also where there were none), trailing spaces, and extra blank lines where the formatter
/// must remove them (after `{`, before `}`) or collapse them (next to a blank line). Strings and
/// comments are untouched, and so is every line break that separates code.
fn scramble(src: &str, rng: &mut Rng) -> String {
    let (toks, _) = lex(src, FileId(0));
    let mut out = String::new();
    let mut at = 0;
    let mut prev: Option<Tok> = None;
    for t in toks.iter().filter(|t| !matches!(t.tok, Tok::Newline | Tok::Eof)) {
        let (lo, hi) = (t.span.lo as usize, t.span.hi as usize);
        let gap = &src[at..lo];
        let commented = gap.contains("//") || gap.contains("/*");
        let removable = !commented && (gap.contains("\n\n") || prev == Some(Tok::LBrace) || t.tok == Tok::RBrace);
        if gap.contains('\n') || gap.contains("//") || gap.contains("/*") || at == 0 {
            // a gap across lines: new indentation, maybe trailing spaces and a blank line
            let mut g = String::new();
            for (k, piece) in gap.split('\n').enumerate() {
                if k > 0 {
                    g.push_str(&" ".repeat(rng.below(3) as usize));
                    g.push('\n');
                    if removable && rng.below(3) == 0 && !src.contains("/*") {
                        g.push('\n');
                    }
                }
                let trimmed = piece.trim_start();
                if k > 0 || at == 0 {
                    g.push_str(&" ".repeat(rng.below(13) as usize));
                    g.push_str(trimmed);
                } else {
                    g.push_str(piece);
                }
            }
            out.push_str(&g);
        } else {
            // a gap on one line: any number of spaces, as long as the tokens stay apart
            let word = |c: Option<char>| c.map_or(false, |c| c.is_ascii_alphanumeric() || c == '_' || c == '"');
            let needs_space = word(src[..at].chars().last()) && word(src[lo..].chars().next()) || !gap.is_empty() && is_joinable(&src[at.saturating_sub(1)..at], &src[lo..hi]);
            let n = rng.below(3) as usize + needs_space as usize;
            out.push_str(&" ".repeat(n));
        }
        out.push_str(&src[lo..hi]);
        at = hi;
        prev = Some(t.tok.clone());
    }
    out.push_str(&src[at..]);
    out
}

/// Two punctuation tokens that would lex as one if written together (`-` `-`, `.` `.`, `<` `=`, ...).
fn is_joinable(before: &str, after: &str) -> bool {
    let a = before.chars().last().unwrap_or(' ');
    let b = after.chars().next().unwrap_or(' ');
    let ops = "+-*/%=<>!&|^.:";
    ops.contains(a) && ops.contains(b)
}

#[test]
fn every_layout_of_a_program_formats_the_same() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let suite = root.join("tests/conformance");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&suite).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().map_or(false, |x| x == "sgt")).collect();
    files.sort();
    let mut rng = Rng(11);
    let (mut tried, mut failures) = (0, Vec::new());
    for f in &files {
        for case in sigra::conformance::parse_suite(f).unwrap() {
            let Ok(want) = sigra::fmt::format(&case.source) else { continue };
            for round in 0..3 {
                let messy = scramble(&case.source, &mut rng);
                if tokens(&messy) != tokens(&case.source) || statement_ends(&messy) != statement_ends(&case.source) {
                    // the scrambler must not change the program; if it did, that is a test bug
                    failures.push(format!("{}:{} {}: scrambling changed the program:\n{}", case.file, case.line, case.name, messy));
                    break;
                }
                tried += 1;
                match sigra::fmt::format(&messy) {
                    Ok(got) if got == want => {}
                    Ok(got) => failures.push(format!("{}:{} {} (round {}): a scrambled layout formats differently\n--- scrambled\n{}--- formatted\n{}--- expected\n{}", case.file, case.line, case.name, round, messy, got, want)),
                    Err(_) => failures.push(format!("{}:{} {} (round {}): the scrambled layout does not parse:\n{}", case.file, case.line, case.name, round, messy)),
                }
            }
        }
    }
    for f in failures.iter().take(5) {
        eprintln!("\n{}", f);
    }
    eprintln!("\nfmt: {} scrambled layouts, {} failures", tried, failures.len());
    assert!(tried > 1000);
    assert!(failures.is_empty(), "{} scrambled layouts failed", failures.len());
}
