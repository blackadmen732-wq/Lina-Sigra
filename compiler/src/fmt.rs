// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra fmt`: the canonical layout of Sigra source.
//!
//! Sigra ends a statement at a line break, so the formatter keeps the author's lines and changes
//! only what cannot change the meaning:
//!
//! - indentation: four spaces per open bracket, and four more for a line that continues the
//!   statement of the line before (after an operator, a `.method` chain, or `requires`,
//!   `ensures`, `uses` and `->` below a signature);
//! - the spaces between tokens: one around binary operators and after commas and colons, none
//!   inside brackets, before calls and indexing, around `.` and ranges, or after unary operators;
//!   `<` and `>` around generic arguments are told apart from comparisons by the parser;
//! - blank lines: at most one in a row, none at the start or end of a block or the file;
//! - trailing spaces and the final line break.
//!
//! Comments stay where they are; a comment after code keeps its distance from the code (at least
//! one space). The result is idempotent and has exactly the tokens of the input: the test suite
//! checks both on every program it has. A file with syntax errors is not formatted.

use std::collections::HashSet;

use crate::diag::{Diagnostic, FileId};
use crate::frontend::lexer::{self, Tok};
use crate::frontend::parser;

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Tok(Tok),
    /// `// ...` up to the end of the line.
    LineComment,
    /// `/* ... */`, possibly over several lines.
    BlockComment,
}

#[derive(Clone, Debug)]
struct Atom {
    kind: Kind,
    lo: usize,
    hi: usize,
}

impl Atom {
    fn tok(&self) -> Option<&Tok> {
        match &self.kind {
            Kind::Tok(t) => Some(t),
            _ => None,
        }
    }
}

/// One output line: atoms that start on the same source line (a token right after a block
/// comment that ends on a later line stays on that line).
struct Line {
    atoms: Vec<usize>,
    /// Blank source lines between this line and the one before.
    blank_before: usize,
}

/// The formatted text of a source file, or the syntax errors that prevent formatting it.
pub fn format(src: &str) -> Result<String, Vec<Diagnostic>> {
    let angles: HashSet<usize> = parser::generic_brackets(src)?.into_iter().map(|a| a as usize).collect();
    let (toks, _) = lexer::lex(src, FileId(0));
    let starts: Vec<usize> = std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let line_of = |pos: usize| match starts.binary_search(&pos) {
        Ok(i) => i,
        Err(i) => i - 1,
    };

    // the tokens, and the comments in the gaps between them
    let mut atoms: Vec<Atom> = Vec::new();
    let mut statement_ends: HashSet<usize> = HashSet::new();
    let mut at = 0;
    for t in &toks {
        match t.tok {
            Tok::Newline => {
                statement_ends.insert(line_of(t.span.lo as usize));
                continue;
            }
            Tok::Eof => continue,
            _ => {}
        }
        let (lo, hi) = (t.span.lo as usize, t.span.hi as usize);
        comments(src, at, lo, &mut atoms);
        atoms.push(Atom { kind: Kind::Tok(t.tok.clone()), lo, hi });
        at = hi;
    }
    comments(src, at, src.len(), &mut atoms);

    // group into lines
    let mut lines: Vec<Line> = Vec::new();
    let mut last_end_line: Option<usize> = None;
    for (i, a) in atoms.iter().enumerate() {
        let start = line_of(a.lo);
        match last_end_line {
            Some(l) if l == start => lines.last_mut().expect("a line").atoms.push(i),
            _ => {
                let blank = match last_end_line {
                    Some(l) => start - l - 1,
                    None => 0,
                };
                lines.push(Line { atoms: vec![i], blank_before: blank });
            }
        }
        last_end_line = Some(line_of(a.hi.saturating_sub(1).max(a.lo)));
    }

    let mut out = String::new();
    // open brackets: the bracket and the indentation of the line that opened it
    let mut stack: Vec<(u8, usize)> = Vec::new();
    // the last code line: its last token, and whether a statement ended there
    let mut prev: Option<(Tok, bool)> = None;
    for (li, line) in lines.iter().enumerate() {
        let first_tok = line.atoms.iter().find_map(|&i| atoms[i].tok().cloned());
        let last_tok = line.atoms.iter().rev().find_map(|&i| atoms[i].tok().cloned());
        let starts_with_closer = matches!(atoms[line.atoms[0]].tok(), Some(Tok::RBrace | Tok::RParen | Tok::RBracket));
        let indent = if starts_with_closer {
            stack.last().map_or(0, |e| e.1)
        } else {
            let base = stack.last().map_or(0, |e| e.1 + 4);
            let in_block = stack.last().map_or(true, |e| e.0 == b'{');
            let signature = matches!(first_tok, Some(Tok::Requires | Tok::Ensures | Tok::Uses | Tok::Arrow));
            let chained = matches!(atoms[line.atoms[0]].tok(), Some(Tok::Dot));
            let continued = match (&prev, &first_tok) {
                (Some((last, ended)), Some(_)) => !*ended && !matches!(last, Tok::LBrace | Tok::Comma | Tok::LParen | Tok::LBracket),
                _ => false,
            };
            if in_block && (signature || chained || continued) {
                base + 4
            } else {
                base
            }
        };

        // blank lines: at most one, none at the start of the file or of a block, or before its end
        if li > 0 {
            let after_open = line_ends_open(&lines[li - 1], &atoms);
            let blanks = if after_open || starts_with_closer { 0 } else { line.blank_before.min(1) };
            for _ in 0..blanks {
                out.push('\n');
            }
        }

        // the line itself
        let mut text = String::new();
        let mut prev_atom: Option<&Atom> = None;
        // the two tokens before the current one on this line (a line never starts with a binary
        // `-`, so the history starts afresh)
        let (mut before, mut last): (Option<Tok>, Option<Tok>) = (None, None);
        for &i in &line.atoms {
            let a = &atoms[i];
            if let Some(p) = prev_atom {
                let space = match (&p.kind, &a.kind) {
                    // a comment after code keeps its distance from it
                    (_, Kind::LineComment) => " ".repeat(gap(src, p.hi, a.lo).max(1)),
                    (Kind::BlockComment, _) | (_, Kind::BlockComment) => " ".into(),
                    (Kind::LineComment, _) => " ".into(),
                    (Kind::Tok(x), Kind::Tok(y)) => {
                        if spaced(x, p.lo, y, a.lo, before.as_ref(), &angles) {
                            " ".into()
                        } else {
                            String::new()
                        }
                    }
                };
                text.push_str(&space);
            }
            match a.tok() {
                // `List<Int>=` lexes as `>=`: the parser splits it into the generic `>` and `=`
                Some(Tok::Ge) if angles.contains(&a.lo) => text.push_str("> ="),
                _ => text.push_str(&src[a.lo..a.hi]),
            }
            if let Some(t) = a.tok() {
                before = last.take();
                last = Some(t.clone());
            }
            prev_atom = Some(a);
        }
        out.push_str(&" ".repeat(indent));
        out.push_str(text.trim_end());
        out.push('\n');

        // brackets opened and closed on this line
        for &i in &line.atoms {
            match atoms[i].tok() {
                Some(Tok::LBrace) => stack.push((b'{', indent)),
                Some(Tok::LParen) => stack.push((b'(', indent)),
                Some(Tok::LBracket) => stack.push((b'[', indent)),
                Some(Tok::RBrace | Tok::RParen | Tok::RBracket) => {
                    stack.pop();
                }
                _ => {}
            }
        }
        if let Some(t) = last_tok {
            let ended = line.atoms.last().map_or(false, |&i| {
                let end_line = line_of(atoms[i].hi.saturating_sub(1).max(atoms[i].lo));
                statement_ends.contains(&end_line)
            });
            // a type that ends the line with its generic `>` ends the declaration (the lexer
            // keeps the line going, since `>` is an operator; the parser ends it)
            let generic_end = line.atoms.iter().rev().find(|&&i| atoms[i].tok().is_some()).map_or(false, |&i| {
                matches!(atoms[i].tok(), Some(Tok::Gt | Tok::Shr)) && (angles.contains(&atoms[i].lo) || angles.contains(&(atoms[i].lo + 1)))
            });
            prev = Some((t, ended || generic_end));
        }
    }
    Ok(out)
}

/// Whether the line's last token is an opening brace (a block starts after it).
fn line_ends_open(line: &Line, atoms: &[Atom]) -> bool {
    line.atoms.iter().rev().find_map(|&i| atoms[i].tok()).map_or(false, |t| *t == Tok::LBrace)
}

/// The width of the blank space between two positions on one line.
fn gap(src: &str, from: usize, to: usize) -> usize {
    src.get(from..to).map_or(1, |s| s.chars().filter(|c| *c == ' ' || *c == '\t').count())
}

/// The comments between `from` and `to`, which hold only blank space and comments.
fn comments(src: &str, from: usize, to: usize, out: &mut Vec<Atom>) {
    let b = src.as_bytes();
    let mut i = from;
    while i + 1 < to {
        if b[i] == b'/' && b[i + 1] == b'/' {
            let end = src[i..to].find('\n').map_or(to, |n| i + n);
            out.push(Atom { kind: Kind::LineComment, lo: i, hi: end });
            i = end;
        } else if b[i] == b'/' && b[i + 1] == b'*' {
            // block comments nest
            let (mut j, mut depth) = (i + 2, 1);
            while j < to && depth > 0 {
                if j + 1 < to && b[j] == b'/' && b[j + 1] == b'*' {
                    depth += 1;
                    j += 2;
                } else if j + 1 < to && b[j] == b'*' && b[j + 1] == b'/' {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            out.push(Atom { kind: Kind::BlockComment, lo: i, hi: j });
            i = j;
        } else {
            i += 1;
        }
    }
}

/// Tokens after which an expression has produced a value: a `(` after one is a call, a `[`
/// indexing, and a `-` subtraction.
fn ends_value(t: &Tok) -> bool {
    matches!(
        t,
        Tok::Ident(_) | Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::FStr(_) | Tok::True | Tok::False | Tok::SelfValue | Tok::SelfType | Tok::RParen | Tok::RBracket | Tok::Question | Tok::Underscore
    )
}

/// Whether one space separates token `a` (at byte `alo`) from the next token `b` (at `blo`).
/// `before_a` is the token before `a`, to tell a unary `-` from a binary one.
fn spaced(a: &Tok, alo: usize, b: &Tok, blo: usize, before_a: Option<&Tok>, angles: &HashSet<usize>) -> bool {
    let generic_open = |t: &Tok, at: usize| *t == Tok::Lt && angles.contains(&at);
    let generic_close = |t: &Tok, at: usize| matches!(t, Tok::Gt | Tok::Shr | Tok::Ge) && angles.contains(&at);
    let unary_a = matches!(a, Tok::Bang) || (*a == Tok::Minus && !before_a.map_or(false, ends_value));
    // nothing before a comma, a closing bracket, `.`, `?`, `:` or a range
    if matches!(b, Tok::Comma | Tok::RParen | Tok::RBracket | Tok::Dot | Tok::Question | Tok::Colon | Tok::DotDot | Tok::DotDotEq) {
        return false;
    }
    // nothing after an opening bracket, `.`, a range or a unary operator
    if matches!(a, Tok::LParen | Tok::LBracket | Tok::Dot | Tok::DotDot | Tok::DotDotEq) || unary_a {
        return false;
    }
    // generic arguments: `List<Int>`, `fn largest<T: Ord>(...)`
    if generic_open(b, blo) || generic_open(a, alo) || generic_close(b, blo) {
        return false;
    }
    if generic_close(a, alo) {
        return !matches!(b, Tok::LParen);
    }
    match b {
        // a call, or a function pointer type `fn(...)`
        Tok::LParen => return !(ends_value(a) || *a == Tok::Fn),
        // indexing
        Tok::LBracket => return !ends_value(a),
        Tok::RBrace => return *a != Tok::LBrace,
        _ => {}
    }
    if *a == Tok::LBrace {
        return *b != Tok::RBrace;
    }
    // a unary minus is spaced from what comes before it like any operand
    if *b == Tok::Minus && !ends_value(a) {
        return true;
    }
    if *b == Tok::Bang {
        return !matches!(a, Tok::LParen | Tok::LBracket);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(s: &str) -> String {
        format(s).unwrap_or_else(|e| panic!("{:?}", e.iter().map(|d| d.message.clone()).collect::<Vec<_>>()))
    }

    #[test]
    fn spacing_and_indentation() {
        let src = "fn  main( )uses console{\nlet x=1+2*3\n  var xs:List<Int>=[1,2,3]\nif x>2&&!xs.is_empty(){println(xs[0])}\nfor i in 0..xs.len(){\nxs[i]+=-i\n}\n}\n";
        let want = "fn main() uses console {\n    let x = 1 + 2 * 3\n    var xs: List<Int> = [1, 2, 3]\n    if x > 2 && !xs.is_empty() { println(xs[0]) }\n    for i in 0..xs.len() {\n        xs[i] += -i\n    }\n}\n";
        assert_eq!(f(src), want);
        assert_eq!(f(want), want);
    }

    #[test]
    fn generics_continuations_and_blank_lines() {
        let src = "\n\nfn largest<T:Ord+Copy>(xs:List<List<T>>)->T\nrequires xs.len()>0\n{\n\n    let total=xs.len()+\n1\n\n\n    let ys=xs\n.len()\n\n}\n\n";
        let want = "fn largest<T: Ord + Copy>(xs: List<List<T>>) -> T\n    requires xs.len() > 0\n{\n    let total = xs.len() +\n        1\n\n    let ys = xs\n        .len()\n}\n";
        assert_eq!(f(src), want);
        assert_eq!(f(want), want);
    }

    #[test]
    fn comments_stay() {
        let src = "// head\nfn main() {   // trailing\n  /* block\n     comment */ let x = 1\n// last\n}\n";
        let want = "// head\nfn main() {   // trailing\n    /* block\n     comment */ let x = 1\n    // last\n}\n";
        assert_eq!(f(src), want);
        assert_eq!(f(want), want);
    }

    #[test]
    fn brackets_over_lines() {
        let src = "fn main() {\nlet p = foo(Point {\nx: 1,\ny: [\n1,\n2,\n],\n})\nmatch p {\nSome(v) => v,\nNone => {\n0\n}\n}\n}\n";
        let want = "fn main() {\n    let p = foo(Point {\n        x: 1,\n        y: [\n            1,\n            2,\n        ],\n    })\n    match p {\n        Some(v) => v,\n        None => {\n            0\n        }\n    }\n}\n";
        assert_eq!(f(src), want);
        assert_eq!(f(want), want);
    }

    #[test]
    fn syntax_errors_are_not_formatted() {
        assert!(format("fn main( {\n").is_err());
    }
}
