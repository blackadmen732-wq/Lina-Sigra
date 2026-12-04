// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The lexer: source text to tokens.
//!
//! Statements end at the end of a line. The lexer emits a `Newline` token only where a line break
//! can end a statement: outside `(...)` and `[...]`, after a token that can end an expression, and
//! not when the next line starts with `.` (a method chain).

use crate::diag::{Diagnostic, FileId, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(u128),
    Float(f64),
    Str(String),
    FStr(Vec<FPart>),
    // keywords
    Fn,
    Let,
    Var,
    If,
    Else,
    While,
    For,
    In,
    Break,
    Continue,
    Return,
    Match,
    Struct,
    Enum,
    Impl,
    Import,
    Pub,
    True,
    False,
    Uses,
    Own,
    Mut,
    SelfValue,
    SelfType,
    Const,
    As,
    Extern,
    Unsafe,
    Requires,
    Ensures,
    Underscore,
    // punctuation
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Dot,
    DotDot,
    DotDotEq,
    Arrow,
    FatArrow,
    Question,
    Assign,
    PlusAssign,
    MinusAssign,
    StarAssign,
    SlashAssign,
    PercentAssign,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    AndAnd,
    OrOr,
    Bang,
    Amp,
    Pipe,
    Caret,
    Shl,
    Shr,
    Newline,
    Eof,
}

/// A piece of an f-string: literal text, or an embedded expression given by its byte range in
/// the source file (the parser lexes and parses it).
#[derive(Clone, Debug, PartialEq)]
pub enum FPart {
    Lit(String),
    Expr { lo: u32, hi: u32, spec: FSpec, span: Span },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FSpec {
    Display,
    Debug,
    Fixed(u8),
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
    /// A line break comes between this token and the one before it, whether or not it ended a
    /// statement. The parser uses it where a type ends a line with `>`, which on its own would
    /// continue the line.
    pub nl_before: bool,
}

/// Words reserved for planned features. Using one as a name is error E0207.
pub const RESERVED: &[&str] = &[
    "agent", "async", "await", "defer", "dyn", "loop", "move", "ref", "region", "scope", "spawn", "static",
    "super", "trait", "type", "where", "yield",
];

pub fn keyword(word: &str) -> Option<Tok> {
    Some(match word {
        "fn" => Tok::Fn,
        "let" => Tok::Let,
        "var" => Tok::Var,
        "if" => Tok::If,
        "else" => Tok::Else,
        "while" => Tok::While,
        "for" => Tok::For,
        "in" => Tok::In,
        "break" => Tok::Break,
        "continue" => Tok::Continue,
        "return" => Tok::Return,
        "match" => Tok::Match,
        "struct" => Tok::Struct,
        "enum" => Tok::Enum,
        "impl" => Tok::Impl,
        "import" => Tok::Import,
        "pub" => Tok::Pub,
        "true" => Tok::True,
        "false" => Tok::False,
        "uses" => Tok::Uses,
        "own" => Tok::Own,
        "mut" => Tok::Mut,
        "self" => Tok::SelfValue,
        "Self" => Tok::SelfType,
        "const" => Tok::Const,
        "as" => Tok::As,
        "extern" => Tok::Extern,
        "unsafe" => Tok::Unsafe,
        "requires" => Tok::Requires,
        "ensures" => Tok::Ensures,
        "_" => Tok::Underscore,
        _ => return None,
    })
}

/// A human-readable description of a token, for error messages.
pub fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => format!("`{}`", s),
        Tok::Int(v) => format!("`{}`", v),
        Tok::Float(v) => format!("`{}`", v),
        Tok::Str(_) => "a string".into(),
        Tok::FStr(_) => "an f-string".into(),
        Tok::Newline => "end of line".into(),
        Tok::Eof => "end of file".into(),
        other => format!("`{}`", spelling(other)),
    }
}

pub fn spelling(t: &Tok) -> &'static str {
    match t {
        Tok::Fn => "fn",
        Tok::Let => "let",
        Tok::Var => "var",
        Tok::If => "if",
        Tok::Else => "else",
        Tok::While => "while",
        Tok::For => "for",
        Tok::In => "in",
        Tok::Break => "break",
        Tok::Continue => "continue",
        Tok::Return => "return",
        Tok::Match => "match",
        Tok::Struct => "struct",
        Tok::Enum => "enum",
        Tok::Impl => "impl",
        Tok::Import => "import",
        Tok::Pub => "pub",
        Tok::True => "true",
        Tok::False => "false",
        Tok::Uses => "uses",
        Tok::Own => "own",
        Tok::Mut => "mut",
        Tok::SelfValue => "self",
        Tok::SelfType => "Self",
        Tok::Const => "const",
        Tok::As => "as",
        Tok::Extern => "extern",
        Tok::Unsafe => "unsafe",
        Tok::Requires => "requires",
        Tok::Ensures => "ensures",
        Tok::Underscore => "_",
        Tok::LParen => "(",
        Tok::RParen => ")",
        Tok::LBrace => "{",
        Tok::RBrace => "}",
        Tok::LBracket => "[",
        Tok::RBracket => "]",
        Tok::Comma => ",",
        Tok::Colon => ":",
        Tok::Dot => ".",
        Tok::DotDot => "..",
        Tok::DotDotEq => "..=",
        Tok::Arrow => "->",
        Tok::FatArrow => "=>",
        Tok::Question => "?",
        Tok::Assign => "=",
        Tok::PlusAssign => "+=",
        Tok::MinusAssign => "-=",
        Tok::StarAssign => "*=",
        Tok::SlashAssign => "/=",
        Tok::PercentAssign => "%=",
        Tok::EqEq => "==",
        Tok::NotEq => "!=",
        Tok::Lt => "<",
        Tok::Le => "<=",
        Tok::Gt => ">",
        Tok::Ge => ">=",
        Tok::Plus => "+",
        Tok::Minus => "-",
        Tok::Star => "*",
        Tok::Slash => "/",
        Tok::Percent => "%",
        Tok::AndAnd => "&&",
        Tok::OrOr => "||",
        Tok::Bang => "!",
        Tok::Amp => "&",
        Tok::Pipe => "|",
        Tok::Caret => "^",
        Tok::Shl => "<<",
        Tok::Shr => ">>",
        Tok::Newline => "newline",
        Tok::Eof => "end of file",
        Tok::Ident(_) | Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::FStr(_) => "literal",
    }
}

fn ends_statement(t: &Tok) -> bool {
    matches!(
        t,
        Tok::Ident(_)
            | Tok::Int(_)
            | Tok::Float(_)
            | Tok::Str(_)
            | Tok::FStr(_)
            | Tok::True
            | Tok::False
            | Tok::SelfValue
            | Tok::SelfType
            | Tok::RParen
            | Tok::RBracket
            | Tok::RBrace
            | Tok::Question
            | Tok::Break
            | Tok::Continue
            | Tok::Return
    )
}

struct Lexer<'a> {
    text: &'a str,
    src: &'a [u8],
    pos: usize,
    end: usize,
    file: FileId,
    out: Vec<Token>,
    brackets: Vec<u8>,
    diags: Vec<Diagnostic>,
    /// A line break since the last token.
    line_break: bool,
}

/// Lex a whole file.
pub fn lex(text: &str, file: FileId) -> (Vec<Token>, Vec<Diagnostic>) {
    lex_range(text, file, 0, text.len(), false)
}

/// Lex `text[lo..hi]`. With `nested`, line breaks are never significant (used for the
/// expressions inside f-strings).
pub fn lex_range(text: &str, file: FileId, lo: usize, hi: usize, nested: bool) -> (Vec<Token>, Vec<Diagnostic>) {
    let mut lx = Lexer {
        text,
        src: text.as_bytes(),
        pos: lo,
        end: hi,
        file,
        out: Vec::new(),
        brackets: if nested { vec![b'('] } else { Vec::new() },
        diags: Vec::new(),
        line_break: false,
    };
    lx.run();
    let eof = Span::new(file, hi as u32, hi as u32);
    if !nested {
        if let Some(last) = lx.out.last() {
            if ends_statement(&last.tok) {
                lx.out.push(Token { tok: Tok::Newline, span: eof, nl_before: false });
            }
        }
    }
    lx.out.push(Token { tok: Tok::Eof, span: eof, nl_before: true });
    (lx.out, lx.diags)
}

impl<'a> Lexer<'a> {
    fn peek(&self, k: usize) -> u8 {
        let i = self.pos + k;
        if i < self.end {
            self.src[i]
        } else {
            0
        }
    }

    fn span(&self, lo: usize, hi: usize) -> Span {
        Span::new(self.file, lo as u32, hi as u32)
    }

    fn push(&mut self, tok: Tok, lo: usize) {
        let span = self.span(lo, self.pos);
        let nl_before = std::mem::take(&mut self.line_break);
        self.out.push(Token { tok, span, nl_before });
    }

    fn error(&mut self, code: &'static str, lo: usize, hi: usize, msg: impl Into<String>) -> Diagnostic {
        let d = Diagnostic::error(code, self.span(lo, hi.max(lo + 1).min(self.end.max(lo + 1))), msg);
        d
    }

    fn run(&mut self) {
        while self.pos < self.end {
            let c = self.src[self.pos];
            match c {
                b' ' | b'\t' | b'\r' => self.pos += 1,
                b'\n' => {
                    self.newline(self.pos);
                    self.pos += 1;
                }
                b'/' if self.peek(1) == b'/' => {
                    while self.pos < self.end && self.src[self.pos] != b'\n' {
                        self.pos += 1;
                    }
                }
                b'/' if self.peek(1) == b'*' => self.block_comment(),
                b'0'..=b'9' => self.number(),
                b'"' => {
                    let lo = self.pos;
                    let s = self.string();
                    self.missing_f(lo);
                    self.push(Tok::Str(s), lo);
                }
                b'\'' => self.char_literal(),
                b'f' if self.peek(1) == b'"' && !self.ident_char_before() => self.fstring(),
                c if c == b'_' || c.is_ascii_alphabetic() => self.ident(),
                _ => self.punct(),
            }
        }
    }

    fn ident_char_before(&self) -> bool {
        self.pos > 0 && {
            let b = self.src[self.pos - 1];
            b == b'_' || b.is_ascii_alphanumeric()
        }
    }

    fn newline(&mut self, at: usize) {
        self.line_break = true;
        if let Some(&top) = self.brackets.last() {
            if top != b'{' {
                return;
            }
        }
        match self.out.last() {
            Some(t) if ends_statement(&t.tok) => {}
            _ => return,
        }
        if self.next_line_starts_with_dot(at + 1) {
            return;
        }
        let span = self.span(at, at + 1);
        self.out.push(Token { tok: Tok::Newline, span, nl_before: false });
    }

    /// Does the next significant character (skipping blank space, line breaks and comments)
    /// start a `.method` continuation?
    fn next_line_starts_with_dot(&self, mut i: usize) -> bool {
        while i < self.end {
            let c = self.src[i];
            if c == b' ' || c == b'\t' || c == b'\r' || c == b'\n' {
                i += 1;
            } else if c == b'/' && i + 1 < self.end && self.src[i + 1] == b'/' {
                while i < self.end && self.src[i] != b'\n' {
                    i += 1;
                }
            } else if c == b'/' && i + 1 < self.end && self.src[i + 1] == b'*' {
                let mut depth = 0;
                while i < self.end {
                    if self.src[i] == b'/' && i + 1 < self.end && self.src[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if self.src[i] == b'*' && i + 1 < self.end && self.src[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            } else {
                return c == b'.' && !(i + 1 < self.end && self.src[i + 1] == b'.');
            }
        }
        false
    }

    fn block_comment(&mut self) {
        let lo = self.pos;
        let mut depth = 0;
        let mut saw_newline = None;
        while self.pos < self.end {
            if self.peek(0) == b'/' && self.peek(1) == b'*' {
                depth += 1;
                self.pos += 2;
            } else if self.peek(0) == b'*' && self.peek(1) == b'/' {
                depth -= 1;
                self.pos += 2;
                if depth == 0 {
                    if let Some(at) = saw_newline {
                        self.newline(at);
                    }
                    return;
                }
            } else {
                if self.src[self.pos] == b'\n' && saw_newline.is_none() {
                    saw_newline = Some(self.pos);
                }
                self.pos += 1;
            }
        }
        let d = self.error("E0105", lo, lo + 2, "unterminated block comment").label("this comment is never closed");
        self.diags.push(d);
    }

    fn ident(&mut self) {
        let lo = self.pos;
        while self.pos < self.end && (self.src[self.pos] == b'_' || self.src[self.pos].is_ascii_alphanumeric()) {
            self.pos += 1;
        }
        let word = &self.text[lo..self.pos];
        let tok = keyword(word).unwrap_or_else(|| Tok::Ident(word.to_string()));
        self.push(tok, lo);
    }

    fn number(&mut self) {
        let lo = self.pos;
        let radix = if self.peek(0) == b'0' {
            match self.peek(1) {
                b'x' | b'X' => 16,
                b'o' | b'O' => 8,
                b'b' | b'B' => 2,
                _ => 10,
            }
        } else {
            10
        };
        if radix != 10 {
            self.pos += 2;
            let start = self.pos;
            while self.pos < self.end && (self.src[self.pos] == b'_' || self.src[self.pos].is_ascii_alphanumeric()) {
                self.pos += 1;
            }
            let digits: String = self.text[start..self.pos].chars().filter(|c| *c != '_').collect();
            match u128::from_str_radix(&digits, radix) {
                Ok(v) if !digits.is_empty() => self.push(Tok::Int(v), lo),
                _ => {
                    let d = self.error("E0104", lo, self.pos, format!("invalid base-{} literal `{}`", radix, &self.text[lo..self.pos]));
                    self.diags.push(d);
                    self.push(Tok::Int(0), lo);
                }
            }
            return;
        }
        let mut is_float = false;
        while self.pos < self.end && (self.src[self.pos].is_ascii_digit() || self.src[self.pos] == b'_') {
            self.pos += 1;
        }
        if self.peek(0) == b'.' && self.peek(1).is_ascii_digit() {
            is_float = true;
            self.pos += 1;
            while self.pos < self.end && (self.src[self.pos].is_ascii_digit() || self.src[self.pos] == b'_') {
                self.pos += 1;
            }
        }
        if matches!(self.peek(0), b'e' | b'E')
            && (self.peek(1).is_ascii_digit() || (matches!(self.peek(1), b'+' | b'-') && self.peek(2).is_ascii_digit()))
        {
            is_float = true;
            self.pos += 2;
            while self.pos < self.end && self.src[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }
        if self.pos < self.end && (self.src[self.pos] == b'_' || self.src[self.pos].is_ascii_alphabetic()) {
            let bad_lo = self.pos;
            while self.pos < self.end && (self.src[self.pos] == b'_' || self.src[self.pos].is_ascii_alphanumeric()) {
                self.pos += 1;
            }
            let d = self
                .error("E0104", lo, self.pos, format!("invalid number literal `{}`", &self.text[lo..self.pos]))
                .label(format!("`{}` is not a valid suffix", &self.text[bad_lo..self.pos]));
            self.diags.push(d);
            self.push(Tok::Int(0), lo);
            return;
        }
        let digits: String = self.text[lo..self.pos].chars().filter(|c| *c != '_').collect();
        if is_float {
            match digits.parse::<f64>() {
                Ok(v) if v.is_finite() => self.push(Tok::Float(v), lo),
                _ => {
                    let d = self.error("E0104", lo, self.pos, "float literal is out of range");
                    self.diags.push(d);
                    self.push(Tok::Float(0.0), lo);
                }
            }
        } else {
            match digits.parse::<u128>() {
                Ok(v) => self.push(Tok::Int(v), lo),
                Err(_) => {
                    let d = self.error("E0104", lo, self.pos, "integer literal is too large");
                    self.diags.push(d);
                    self.push(Tok::Int(0), lo);
                }
            }
        }
    }

    /// Reads an escape after `\`; `self.pos` is at the backslash.
    fn escape(&mut self, out: &mut String) {
        let lo = self.pos;
        let c = self.peek(1);
        self.pos += 2;
        match c {
            b'n' => out.push('\n'),
            b'r' => out.push('\r'),
            b't' => out.push('\t'),
            b'0' => out.push('\0'),
            b'\\' => out.push('\\'),
            b'"' => out.push('"'),
            b'\'' => out.push('\''),
            b'u' if self.peek(0) == b'{' => {
                let start = self.pos + 1;
                let mut i = start;
                while i < self.end && self.src[i].is_ascii_hexdigit() && i - start < 7 {
                    i += 1;
                }
                let ok = i < self.end && self.src[i] == b'}' && i > start && i - start <= 6;
                let value = if ok { u32::from_str_radix(&self.text[start..i], 16).ok().and_then(char::from_u32) } else { None };
                match value {
                    Some(ch) => {
                        out.push(ch);
                        self.pos = i + 1;
                    }
                    None => {
                        let hi = if i < self.end && self.src[i] == b'}' { i + 1 } else { i };
                        let d = self.error("E0103", lo, hi, "invalid unicode escape").help("write `\\u{...}` with 1 to 6 hex digits naming a Unicode scalar value");
                        self.diags.push(d);
                        self.pos = hi.max(self.pos);
                    }
                }
            }
            0 | b'\n' => {
                self.pos -= 1;
                let d = self.error("E0103", lo, lo + 1, "a string cannot end with `\\`");
                self.diags.push(d);
            }
            _ => {
                let ch_len = self.text[lo + 1..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                self.pos = lo + 1 + ch_len;
                let d = self
                    .error("E0103", lo, self.pos, format!("unknown escape `{}`", &self.text[lo..self.pos]))
                    .help("valid escapes are \\n \\r \\t \\0 \\\\ \\\" \\' and \\u{...}");
                self.diags.push(d);
            }
        }
    }

    /// Reads a character literal such as `'a'` or `'\n'`; `self.pos` is at the opening quote. It
    /// holds one ASCII character, and its value is that character's byte, an `Int`. Text in single
    /// quotes that is longer is a string written with the wrong quotes: that is an error with a
    /// fix, and the token is read as the string, so the rest of the line still checks.
    fn char_literal(&mut self) {
        let lo = self.pos;
        // a Rust lifetime after `&`: `&'static str`, `&'a T`
        if lo > 0 && self.src[lo - 1] == b'&' && self.peek(1).is_ascii_alphabetic() {
            let mut end = lo + 1;
            while end < self.end && (self.src[end] == b'_' || self.src[end].is_ascii_alphanumeric()) {
                end += 1;
            }
            if self.src.get(end) != Some(&b'\'') {
                let cut = if self.src.get(end) == Some(&b' ') { end + 1 } else { end };
                let d = self.error("E0203", lo, end, "Sigra has no lifetimes").help("the ownership rules (§8) need no lifetime names; write the type itself").fix(self.span(lo, cut), "", "remove the lifetime");
                self.diags.push(d);
                self.pos = cut;
                return;
            }
        }
        let close = self.src[lo + 1..self.end].iter().position(|&c| c == b'\n').map_or(self.end, |n| lo + 1 + n);
        // the first unescaped closing quote on this line
        let mut i = lo + 1;
        let mut end = None;
        while i < close {
            match self.src[i] {
                b'\\' => i += 2,
                b'\'' => {
                    end = Some(i);
                    break;
                }
                _ => i += 1,
            }
        }
        let Some(end) = end else {
            self.pos = close;
            let d = self.error("E0107", lo, close, "unterminated character literal").help("a character literal is one character in single quotes, such as 'a' or '\\n'; strings use double quotes: \"text\"");
            self.diags.push(d);
            self.push(Tok::Int(0), lo);
            return;
        };
        self.pos = lo + 1;
        let mut value = String::new();
        while self.pos < end {
            if self.src[self.pos] == b'\\' {
                self.escape(&mut value);
            } else {
                let ch = self.text[self.pos..].chars().next().unwrap_or('?');
                self.pos += ch.len_utf8().max(1);
                value.push(ch);
            }
        }
        self.pos = end + 1;
        let mut chars = value.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii() => self.push(Tok::Int(c as u128), lo),
            (Some(c), None) => {
                let d = self.error("E0107", lo, self.pos, format!("`{}` is not an ASCII character", c)).help("a character literal holds one ASCII character, whose value is its byte; put other text in a string: \"text\"");
                self.diags.push(d);
                self.push(Tok::Int(0), lo);
            }
            (None, _) => {
                let d = self.error("E0107", lo, self.pos, "empty character literal").help("a character literal holds one character, such as 'a'");
                self.diags.push(d);
                self.push(Tok::Int(0), lo);
            }
            _ => {
                let inner = &self.text[lo + 1..end];
                let fixed = format!("\"{}\"", inner.replace("\\'", "'").replace('"', "\\\""));
                let d = self.error("E0107", lo, self.pos, "strings use double quotes").help("single quotes hold one character, such as 'a'").fix(self.span(lo, self.pos), fixed, "use double quotes");
                self.diags.push(d);
                self.push(Tok::Str(value), lo);
            }
        }
    }

    /// Warns about a plain string that reads like a format string, `"{name} has {count}"`: the
    /// braces are printed as they are. Only when every brace is part of such a `{...}` group, so
    /// that adding the `f` is exactly the fix.
    fn missing_f(&mut self, lo: usize) {
        // the closing quote may be missing, so step back to a character boundary
        let mut end = self.pos.saturating_sub(1).max(lo + 1).min(self.text.len());
        while !self.text.is_char_boundary(end) {
            end -= 1;
        }
        let raw = &self.text[lo + 1..end.max(lo + 1)];
        let (mut groups, mut i, b) = (0, 0, raw.as_bytes());
        while i < b.len() {
            match b[i] {
                b'{' => {
                    let Some(n) = raw[i + 1..].find('}') else { return };
                    let inner = &raw[i + 1..i + 1 + n];
                    let first = inner.bytes().next().unwrap_or(b' ');
                    // an expression, then optionally `:?` or `:.2`; not `{a: 1}` or prose
                    let (expr, spec) = inner.split_once(':').unwrap_or((inner, ""));
                    let spec_ok = spec.is_empty() || spec == "?" || (spec.len() > 1 && spec.starts_with('.') && spec[1..].bytes().all(|c| c.is_ascii_digit()));
                    let expr_ok = expr.bytes().all(|c| c.is_ascii_alphanumeric() || b"_.[]() +-*/%".contains(&c));
                    if !(first == b'_' || first.is_ascii_alphabetic()) || !spec_ok || !expr_ok {
                        return;
                    }
                    groups += 1;
                    i += n + 2;
                }
                b'}' => return,
                b'\\' => i += 2,
                _ => i += 1,
            }
        }
        if groups > 0 {
            let at = self.span(lo, lo);
            let d = Diagnostic::warning("W0108", self.span(lo, self.pos), "this string has `{...}` but is not an f-string").label("printed as it is, braces included").help("only `f\"...\"` replaces `{name}` with a value").fix(at, "f", "make it an f-string");
            self.diags.push(d);
        }
    }

    /// Reads a plain string literal; `self.pos` is at the opening quote.
    fn string(&mut self) -> String {
        let lo = self.pos;
        self.pos += 1;
        let mut out = String::new();
        loop {
            if self.pos >= self.end || self.src[self.pos] == b'\n' {
                let d = self.error("E0102", lo, self.pos, "unterminated string literal").label("the string starts here and the line ends before its closing `\"`");
                self.diags.push(d);
                return out;
            }
            match self.src[self.pos] {
                b'"' => {
                    self.pos += 1;
                    return out;
                }
                b'\\' => self.escape(&mut out),
                _ => {
                    let ch = self.text[self.pos..].chars().next().unwrap();
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
    }

    /// Reads `f"..."`; `self.pos` is at the `f`.
    fn fstring(&mut self) {
        let lo = self.pos;
        self.pos += 2;
        let mut parts = Vec::new();
        let mut lit = String::new();
        loop {
            if self.pos >= self.end || self.src[self.pos] == b'\n' {
                let d = self.error("E0102", lo, self.pos, "unterminated f-string").label("the string starts here and the line ends before its closing `\"`");
                self.diags.push(d);
                break;
            }
            match self.src[self.pos] {
                b'"' => {
                    self.pos += 1;
                    break;
                }
                b'\\' => self.escape(&mut lit),
                b'{' if self.peek(1) == b'{' => {
                    lit.push('{');
                    self.pos += 2;
                }
                b'}' if self.peek(1) == b'}' => {
                    lit.push('}');
                    self.pos += 2;
                }
                b'}' => {
                    let d = self.error("E0106", self.pos, self.pos + 1, "unmatched `}` in f-string").help("write `}}` for a literal brace");
                    self.diags.push(d);
                    self.pos += 1;
                }
                b'{' => {
                    if !lit.is_empty() {
                        parts.push(FPart::Lit(std::mem::take(&mut lit)));
                    }
                    let open = self.pos;
                    let expr_lo = self.pos + 1;
                    let mut i = expr_lo;
                    let mut depth = 0i32;
                    let mut colon = None;
                    let mut closed = false;
                    while i < self.end && self.src[i] != b'\n' {
                        match self.src[i] {
                            b'"' => {
                                i += 1;
                                while i < self.end && self.src[i] != b'"' && self.src[i] != b'\n' {
                                    if self.src[i] == b'\\' {
                                        i += 1;
                                    }
                                    i += 1;
                                }
                                if i >= self.end || self.src[i] == b'\n' {
                                    // the nested string is unterminated: so is the interpolation
                                    break;
                                }
                            }
                            b'(' | b'[' | b'{' => depth += 1,
                            b')' | b']' => depth -= 1,
                            b'}' => {
                                if depth == 0 {
                                    closed = true;
                                    break;
                                }
                                depth -= 1;
                            }
                            b':' if depth == 0 && colon.is_none() => colon = Some(i),
                            _ => {}
                        }
                        i += 1;
                    }
                    if !closed {
                        let d = self.error("E0106", open, open + 1, "unclosed `{` in f-string").help("close the expression with `}`, or write `{{` for a literal brace");
                        self.diags.push(d);
                        self.pos = i;
                        // give up on this string; the rest of the line is part of the error
                        self.push(Tok::FStr(parts), lo);
                        return;
                    }
                    let expr_hi = colon.unwrap_or(i);
                    let spec = match colon {
                        None => Some(FSpec::Display),
                        Some(c) => {
                            let s = &self.text[c + 1..i];
                            if s == "?" {
                                Some(FSpec::Debug)
                            } else if let Some(d) = s.strip_prefix('.') {
                                d.parse::<u8>().ok().filter(|n| *n <= 17).map(FSpec::Fixed)
                            } else {
                                None
                            }
                        }
                    };
                    let span = self.span(open, i + 1);
                    match spec {
                        None => {
                            let c = colon.unwrap();
                            let d = Diagnostic::error("E0106", self.span(c, i), format!("unsupported format specification `{}`", &self.text[c..i]))
                                .help("use `{x}`, `{x:?}` or `{x:.N}` with N from 0 to 17");
                            self.diags.push(d);
                        }
                        Some(spec) => {
                            if self.text[expr_lo..expr_hi].trim().is_empty() {
                                let d = Diagnostic::error("E0106", span, "empty expression in f-string").help("write `{{` for a literal brace");
                                self.diags.push(d);
                            } else {
                                parts.push(FPart::Expr { lo: expr_lo as u32, hi: expr_hi as u32, spec, span });
                            }
                        }
                    }
                    self.pos = i + 1;
                }
                _ => {
                    let ch = self.text[self.pos..].chars().next().unwrap();
                    lit.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
        if !lit.is_empty() {
            parts.push(FPart::Lit(lit));
        }
        self.push(Tok::FStr(parts), lo);
    }

    fn punct(&mut self) {
        let lo = self.pos;
        let (c0, c1, c2) = (self.peek(0), self.peek(1), self.peek(2));
        if (c0, c1, c2) == (b':', b':', b'<') {
            // Rust's turbofish: `s.parse::<i64>()`, `Vec::<Int>::new()`
            let mut depth = 0;
            let mut end = lo + 2;
            while end < self.end && !matches!(self.text.as_bytes()[end], b'\n' | b'(' | b')' | b'{' | b'}') {
                match self.text.as_bytes()[end] {
                    b'<' => depth += 1,
                    b'>' => depth -= 1,
                    _ => {}
                }
                end += 1;
                if depth == 0 {
                    break;
                }
            }
            if depth == 0 {
                let ty = self.text[lo + 3..end - 1].trim().to_string();
                let parse = match self.out.last() {
                    Some(Token { tok: Tok::Ident(n), span, .. }) if n == "parse" => Some(*span),
                    _ => None,
                };
                let target = match ty.as_str() {
                    "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8" | "usize" | "isize" | "Int" | "int" => Some("parse_int"),
                    "f64" | "f32" | "Float" | "float" => Some("parse_float"),
                    _ => None,
                };
                let mut d = self.error("E0101", lo, end, "Sigra has no `::<T>` type arguments on calls").help("the type comes from the method or from the variable's declared type: `s.parse_int()`, `let xs: List<Int> = List.new()`");
                d = match (parse, target) {
                    (Some(p), Some(t)) => d.fix(Span::new(self.file, p.lo, end as u32), t, format!("use `{}`", t)),
                    _ => d.fix(self.span(lo, end), "", "remove the type arguments"),
                };
                self.diags.push(d);
                self.pos = end;
                return;
            }
        }
        if (c0, c1) == (b':', b'=') {
            // Go's `x := 5`
            let line_start = self.text[..lo].rfind('\n').map_or(0, |p| p + 1);
            let name = self.text[line_start..lo].trim();
            let mut d = self.error("E0201", lo, lo + 2, "Sigra declares variables with `let` or `var`").help("`let x = 5` names a value that never changes, `var x = 5` a variable");
            if !name.is_empty() && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric()) {
                let from = line_start + (self.text[line_start..lo].len() - self.text[line_start..lo].trim_start().len());
                d = d.fix(self.span(from, lo + 2), format!("var {} =", name), "declare it with `var`");
            }
            self.diags.push(d);
            self.pos += 2;
            self.push(Tok::Assign, lo);
            return;
        }
        if (c0, c1, c2) == (b'=', b'=', b'=') || (c0, c1, c2) == (b'!', b'=', b'=') {
            // JavaScript's strict equality
            let op = if c0 == b'=' { "==" } else { "!=" };
            let d = self.error("E0101", lo, lo + 3, format!("Sigra writes this comparison `{}`", op)).help("`==` compares values of the same type; there is no loose equality to avoid").fix(self.span(lo, lo + 3), op, format!("write `{}`", op));
            self.diags.push(d);
            self.pos += 3;
            self.push(if c0 == b'=' { Tok::EqEq } else { Tok::NotEq }, lo);
            return;
        }
        if c0 == b'#' && c1 == b'[' {
            // a Rust attribute line: `#[derive(Debug, Clone, PartialEq)]`, `#[allow(...)]`
            let eol = self.src[lo..self.end].iter().position(|&c| c == b'\n').map_or(self.end, |n| lo + n);
            let line_start = self.text[..lo].rfind('\n').map_or(0, |p| p + 1);
            let alone = self.text[line_start..lo].trim().is_empty() && self.text[lo..eol].trim_end().ends_with(']');
            let mut d = self.error("E0101", lo, eol, "Sigra has no attributes").help("structs and enums already compare with `==`, clone and print (`{x}`, `{x:?}`) without being asked (§11.5); tests are `test` items (§4.5)");
            if alone {
                let cut = if eol < self.end { eol + 1 } else { eol };
                d = d.fix(self.span(line_start, cut), "", "remove the attribute line");
            }
            self.diags.push(d);
            self.pos = eol;
            return;
        }
        if c0 == b'!' && (c1 == b'[' || c1 == b'(') {
            // a Rust macro call: `vec![1, 2]`, `println!("{}", x)`
            if let Some(Token { tok: Tok::Ident(n), span, .. }) = self.out.last() {
                let (n, span) = (n.clone(), *span);
                let known = matches!(n.as_str(), "vec" | "println" | "print" | "panic" | "assert" | "format");
                if known && span.hi as usize == lo {
                    let d = if n == "vec" {
                        self.error("E0101", span.lo as usize, lo + 1, "Sigra has no macros").help("a list is written `[1, 2, 3]`").fix(Span::new(self.file, span.lo, lo as u32 + 1), "", "write the list literal")
                    } else if n == "format" {
                        // the `!` goes first; the call then becomes an f-string
                        self.error("E0101", lo, lo + 1, "Sigra has no macros").help("build a string with an f-string: `f\"x = {x}\"`").fix(self.span(lo, lo + 1), "", "remove the `!`")
                    } else {
                        self.error("E0101", lo, lo + 1, "Sigra has no macros").help(format!("`{}` is a function: `{}(...)`", n, n)).fix(self.span(lo, lo + 1), "", "remove the `!`")
                    };
                    self.diags.push(d);
                    if n == "vec" {
                        self.out.pop();
                    }
                    self.pos += 1;
                    return;
                }
            }
        }
        if (c0, c1) == (b':', b':') {
            // Rust and C++ paths: `Map::new()`, `Shape::Circle`, `std::time`
            let d = self.error("E0101", lo, lo + 2, "unexpected `::`").help("Sigra writes paths with `.`: `Map.new()`, `Shape.Circle`, `std.time`").fix(self.span(lo, lo + 2), ".", "use `.`");
            self.diags.push(d);
            self.pos += 2;
            self.push(Tok::Dot, lo);
            return;
        }
        let (tok, len) = match (c0, c1, c2) {
            (b'.', b'.', b'=') => (Tok::DotDotEq, 3),
            (b'.', b'.', _) => (Tok::DotDot, 2),
            (b'-', b'>', _) => (Tok::Arrow, 2),
            (b'=', b'>', _) => (Tok::FatArrow, 2),
            (b'=', b'=', _) => (Tok::EqEq, 2),
            (b'!', b'=', _) => (Tok::NotEq, 2),
            (b'<', b'=', _) => (Tok::Le, 2),
            (b'>', b'=', _) => (Tok::Ge, 2),
            (b'<', b'<', _) => (Tok::Shl, 2),
            (b'>', b'>', _) => (Tok::Shr, 2),
            (b'&', b'&', _) => (Tok::AndAnd, 2),
            (b'|', b'|', _) => (Tok::OrOr, 2),
            (b'+', b'=', _) => (Tok::PlusAssign, 2),
            (b'-', b'=', _) => (Tok::MinusAssign, 2),
            (b'*', b'=', _) => (Tok::StarAssign, 2),
            (b'/', b'=', _) => (Tok::SlashAssign, 2),
            (b'%', b'=', _) => (Tok::PercentAssign, 2),
            (b'(', _, _) => (Tok::LParen, 1),
            (b')', _, _) => (Tok::RParen, 1),
            (b'{', _, _) => (Tok::LBrace, 1),
            (b'}', _, _) => (Tok::RBrace, 1),
            (b'[', _, _) => (Tok::LBracket, 1),
            (b']', _, _) => (Tok::RBracket, 1),
            (b',', _, _) => (Tok::Comma, 1),
            (b':', _, _) => (Tok::Colon, 1),
            (b'.', _, _) => (Tok::Dot, 1),
            (b'?', _, _) => (Tok::Question, 1),
            (b'=', _, _) => (Tok::Assign, 1),
            (b'<', _, _) => (Tok::Lt, 1),
            (b'>', _, _) => (Tok::Gt, 1),
            (b'+', _, _) => (Tok::Plus, 1),
            (b'-', _, _) => (Tok::Minus, 1),
            (b'*', _, _) => (Tok::Star, 1),
            (b'/', _, _) => (Tok::Slash, 1),
            (b'%', _, _) => (Tok::Percent, 1),
            (b'!', _, _) => (Tok::Bang, 1),
            (b'&', _, _) => (Tok::Amp, 1),
            (b'|', _, _) => (Tok::Pipe, 1),
            (b'^', _, _) => (Tok::Caret, 1),
            _ => {
                let ch = self.text[self.pos..].chars().next().unwrap_or('?');
                self.pos += ch.len_utf8().max(1);
                let mut d = self.error("E0101", lo, self.pos, format!("unexpected character `{}`", ch.escape_default()));
                let line_start = self.text[..lo].rfind('\n').map_or(0, |p| p + 1);
                let c_for = (ch == ';' && !self.text[line_start..lo].contains(';')).then(|| c_style_for(&self.text[line_start..])).flatten();
                if let Some((from, to, text)) = c_for {
                    // `for (int i = 0; i < n; i++) {` as a range loop
                    d = self.error("E0201", line_start + from, line_start + to, "Sigra has no C-style `for` loops").help("a counting loop is `for i in a..b` (`a..=b` to include `b`)").fix(self.span(line_start + from, line_start + to), text, "write a range loop");
                } else if ch == ';' {
                    // `a.insert(1); a.insert(2)`: another statement follows on the same line
                    let line_end = self.text[self.pos..].find('\n').map_or(self.text.len(), |p| self.pos + p);
                    let rest = &self.text[self.pos..line_end];
                    let next = rest.trim_start();
                    if !next.is_empty() && !next.starts_with('}') && !next.starts_with("//") {
                        let indent: String = self.text[line_start..].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
                        let to = self.pos + (rest.len() - next.len());
                        d = d.help("Sigra statements end at the end of a line; put each statement on its own line").fix(self.span(lo, to), format!("\n{}", indent), "start a new line");
                    } else {
                        d = d.help("Sigra statements end at the end of a line; remove the `;`").fix(self.span(lo, self.pos), "", "remove the semicolon");
                    }
                } else if !ch.is_ascii() {
                    d = d.help("identifiers are ASCII; put other text inside a string literal");
                }
                self.diags.push(d);
                return;
            }
        };
        self.pos += len;
        match tok {
            Tok::LParen => self.brackets.push(b'('),
            Tok::LBracket => self.brackets.push(b'['),
            Tok::LBrace => self.brackets.push(b'{'),
            Tok::RParen | Tok::RBracket | Tok::RBrace => {
                self.brackets.pop();
            }
            _ => {}
        }
        self.push(tok, lo);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> Vec<Tok> {
        let (t, d) = lex(src, FileId(0));
        assert!(d.is_empty(), "unexpected diagnostics: {:?}", d);
        t.into_iter().map(|t| t.tok).collect()
    }

    #[test]
    fn newlines_end_statements_only_where_they_can() {
        use Tok::*;
        assert_eq!(toks("let x = 1\nlet y = x +\n 2\n"), vec![
            Let, Ident("x".into()), Assign, Int(1), Newline,
            Let, Ident("y".into()), Assign, Ident("x".into()), Plus, Int(2), Newline, Eof
        ]);
        // inside parentheses line breaks are ignored
        assert_eq!(toks("f(1,\n2)"), vec![Ident("f".into()), LParen, Int(1), Comma, Int(2), RParen, Newline, Eof]);
        // a leading dot continues the previous line
        assert_eq!(toks("x\n  .len()\n"), vec![Ident("x".into()), Dot, Ident("len".into()), LParen, RParen, Newline, Eof]);
    }

    #[test]
    fn ranges_methods_and_floats() {
        use Tok::*;
        assert_eq!(toks("0..10"), vec![Int(0), DotDot, Int(10), Newline, Eof]);
        assert_eq!(toks("1..=n"), vec![Int(1), DotDotEq, Ident("n".into()), Newline, Eof]);
        assert_eq!(toks("5.abs()"), vec![Int(5), Dot, Ident("abs".into()), LParen, RParen, Newline, Eof]);
        assert_eq!(toks("2.5e3 1_000 0xff 0b101"), vec![Float(2500.0), Int(1000), Int(255), Int(5), Newline, Eof]);
    }

    #[test]
    fn fstrings_keep_expression_ranges() {
        let src = "f\"a{x + 1}b{{c}}{y:.2}{z:?}\"";
        let (t, d) = lex(src, FileId(0));
        assert!(d.is_empty());
        match &t[0].tok {
            Tok::FStr(parts) => {
                assert_eq!(parts.len(), 5);
                assert_eq!(parts[0], FPart::Lit("a".into()));
                if let FPart::Expr { lo, hi, spec, .. } = &parts[1] {
                    assert_eq!(&src[*lo as usize..*hi as usize], "x + 1");
                    assert_eq!(*spec, FSpec::Display);
                } else {
                    panic!()
                }
                assert_eq!(parts[2], FPart::Lit("b{c}".into()));
                assert!(matches!(parts[3], FPart::Expr { spec: FSpec::Fixed(2), .. }));
                assert!(matches!(parts[4], FPart::Expr { spec: FSpec::Debug, .. }));
            }
            other => panic!("{:?}", other),
        }
    }

    #[test]
    fn errors_have_codes() {
        let (_, d) = lex("let s = \"abc\nlet t = 1;", FileId(0));
        let codes: Vec<_> = d.iter().map(|d| d.code).collect();
        assert_eq!(codes, vec!["E0102", "E0101"]);
        let (_, d) = lex("/* never closed", FileId(0));
        assert_eq!(d[0].code, "E0105");
        let (_, d) = lex("\"\\q\" 99999999999999999999999999999999999999999 12ab", FileId(0));
        let codes: Vec<_> = d.iter().map(|d| d.code).collect();
        assert_eq!(codes, vec!["E0103", "E0104", "E0104"]);
    }
}

/// A C, C++, Java, JavaScript or Go counting loop header on `line`, `for (int i = 0; i < n; i++) {`
/// or `for i := 0; i <= n; i += 1 {`, as `for i in 0..n {` (`..=` for `<=`). Returns the byte
/// range of the header in `line` (from `for` to the `{`) and the new text. Only loops that count
/// up by one, with the variable compared on the left.
pub fn c_style_for(line: &str) -> Option<(usize, usize, String)> {
    let from = line.len() - line.trim_start().len();
    let rest = line[from..].strip_prefix("for")?;
    let brace = rest.find('{')?;
    let mut head = rest[..brace].trim();
    if head.starts_with('(') && head.ends_with(')') {
        head = head[1..head.len() - 1].trim();
    }
    let parts: Vec<&str> = head.split(';').map(|p| p.trim()).collect();
    let [init, cond, step] = parts.as_slice() else { return None };
    // init: `[var|let|int|auto|size_t|long|let mut] i = a` or `i := a`
    let (lhs, start) = init.split_once(":=").or_else(|| init.split_once('='))?;
    let var = lhs.split_whitespace().last()?.trim_start_matches("mut ");
    let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c == '_' || c.is_ascii_alphanumeric()) && !s.starts_with(|c: char| c.is_ascii_digit());
    if !ident(var) {
        return None;
    }
    let start = start.trim();
    let (op, end) = ["<=", "<"].iter().find_map(|op| cond.strip_prefix(var)?.trim_start().strip_prefix(op).map(|e| (*op, e.trim())))?;
    let step = step.replace(' ', "");
    if ![format!("{}++", var), format!("++{}", var), format!("{}+=1", var), format!("{0}={0}+1", var)].contains(&step) {
        return None;
    }
    if start.is_empty() || end.is_empty() || start.contains(['{', '}', '"']) || end.contains(['{', '}', '"']) {
        return None;
    }
    let range = if op == "<=" { "..=" } else { ".." };
    Some((from, from + 3 + brace + 1, format!("for {} in {}{}{} {{", var, start, range, end)))
}
