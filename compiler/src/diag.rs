// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Source files, spans and diagnostics.
//!
//! Every problem the compiler reports is a [`Diagnostic`] with a stable code (`E0501`), a primary
//! span, optional secondary spans, notes, a help line and, where possible, a machine-applicable
//! fix. Diagnostics render for people ([`render`]) and for tools and coding agents
//! ([`render_json`]).

use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct FileId(pub u32);

/// A byte range in one source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub file: FileId,
    pub lo: u32,
    pub hi: u32,
}

impl Span {
    pub fn new(file: FileId, lo: u32, hi: u32) -> Span {
        Span { file, lo, hi }
    }
    /// The smallest span covering both `self` and `other` (same file assumed).
    pub fn to(self, other: Span) -> Span {
        if self.file != other.file {
            return self;
        }
        Span { file: self.file, lo: self.lo.min(other.lo), hi: self.hi.max(other.hi) }
    }
}

pub struct SourceFile {
    pub path: String,
    pub text: String,
    line_starts: Vec<u32>,
}

impl SourceFile {
    pub fn new(path: String, text: String) -> SourceFile {
        let mut line_starts = vec![0u32];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i as u32 + 1);
            }
        }
        SourceFile { path, text, line_starts }
    }

    /// 1-based line and column (column counted in characters) of a byte offset.
    pub fn line_col(&self, offset: u32) -> (u32, u32) {
        let offset = offset.min(self.text.len() as u32);
        let line = match self.line_starts.binary_search(&offset) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        let start = self.line_starts[line] as usize;
        let mut end = offset as usize;
        while end > start && !self.text.is_char_boundary(end) {
            end -= 1;
        }
        let col = self.text[start..end].chars().count() as u32 + 1;
        (line as u32 + 1, col)
    }

    pub fn line_text(&self, line: u32) -> &str {
        let i = (line - 1) as usize;
        let start = self.line_starts[i] as usize;
        let end = self.line_starts.get(i + 1).map(|e| *e as usize).unwrap_or(self.text.len());
        self.text[start..end].trim_end_matches(['\n', '\r'])
    }

    pub fn line_count(&self) -> u32 {
        self.line_starts.len() as u32
    }
}

#[derive(Default)]
pub struct SourceMap {
    pub files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn add(&mut self, path: impl Into<String>, text: impl Into<String>) -> FileId {
        self.files.push(SourceFile::new(path.into(), text.into()));
        FileId(self.files.len() as u32 - 1)
    }
    pub fn file(&self, id: FileId) -> &SourceFile {
        &self.files[id.0 as usize]
    }
    pub fn text(&self, span: Span) -> &str {
        let f = self.file(span.file);
        let hi = (span.hi as usize).min(f.text.len());
        let lo = (span.lo as usize).min(hi);
        &f.text[lo..hi]
    }
    /// `(path, line, column)` of the start of a span.
    pub fn location(&self, span: Span) -> (&str, u32, u32) {
        let f = self.file(span.file);
        let (l, c) = f.line_col(span.lo);
        (&f.path, l, c)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// A machine-applicable suggestion: replace the text at `span` with `replacement`.
#[derive(Clone, Debug)]
pub struct Fix {
    pub span: Span,
    pub replacement: String,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub label: Option<String>,
    pub secondary: Vec<(Span, String)>,
    pub notes: Vec<String>,
    pub help: Option<String>,
    pub fix: Option<Fix>,
}

impl Diagnostic {
    pub fn error(code: &'static str, span: Span, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            severity: Severity::Error,
            code,
            message: message.into(),
            span,
            label: None,
            secondary: Vec::new(),
            notes: Vec::new(),
            help: None,
            fix: None,
        }
    }
    pub fn warning(code: &'static str, span: Span, message: impl Into<String>) -> Diagnostic {
        let mut d = Diagnostic::error(code, span, message);
        d.severity = Severity::Warning;
        d
    }
    pub fn label(mut self, text: impl Into<String>) -> Self {
        self.label = Some(text.into());
        self
    }
    pub fn secondary(mut self, span: Span, text: impl Into<String>) -> Self {
        self.secondary.push((span, text.into()));
        self
    }
    pub fn note(mut self, text: impl Into<String>) -> Self {
        self.notes.push(text.into());
        self
    }
    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.help = Some(text.into());
        self
    }
    pub fn fix(mut self, span: Span, replacement: impl Into<String>, message: impl Into<String>) -> Self {
        self.fix = Some(Fix { span, replacement: replacement.into(), message: message.into() });
        self
    }
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

/// Collects diagnostics while a stage runs.
#[derive(Default)]
pub struct Diags {
    pub list: Vec<Diagnostic>,
}

impl Diags {
    pub fn push(&mut self, d: Diagnostic) {
        // The same error at the same place is reported once.
        if self.list.iter().any(|e| e.code == d.code && e.span == d.span && e.message == d.message) {
            return;
        }
        self.list.push(d);
    }
    pub fn has_errors(&self) -> bool {
        self.list.iter().any(|d| d.is_error())
    }
    pub fn error_count(&self) -> usize {
        self.list.iter().filter(|d| d.is_error()).count()
    }
}

fn snippet(out: &mut String, map: &SourceMap, span: Span, label: &str, marker: char, gutter: usize) {
    let f = map.file(span.file);
    let (line, col) = f.line_col(span.lo);
    let (end_line, end_col) = f.line_col(span.hi.max(span.lo));
    let text = f.line_text(line);
    let width = if end_line == line { (end_col.saturating_sub(col)).max(1) } else { (text.chars().count() as u32 + 1).saturating_sub(col).max(1) };
    let _ = writeln!(out, "{:>gutter$} |", "");
    let _ = writeln!(out, "{:>gutter$} | {}", line, text);
    let pad: String = text.chars().take(col as usize - 1).map(|c| if c == '\t' { '\t' } else { ' ' }).collect();
    let marks: String = std::iter::repeat(marker).take(width as usize).collect();
    if label.is_empty() {
        let _ = writeln!(out, "{:>gutter$} | {}{}", "", pad, marks);
    } else {
        let _ = writeln!(out, "{:>gutter$} | {}{} {}", "", pad, marks, label);
    }
}

/// Render a diagnostic for a terminal, in English.
pub fn render(map: &SourceMap, d: &Diagnostic) -> String {
    render_in(map, d, crate::locale::Lang::En)
}

/// Render a diagnostic for a terminal in the given language. The code stays the same in every
/// language.
pub fn render_in(map: &SourceMap, d: &Diagnostic, lang: crate::locale::Lang) -> String {
    let local;
    let d = if lang == crate::locale::Lang::En {
        d
    } else {
        local = crate::locale::localize(d, lang);
        &local
    };
    let w = crate::locale::words(lang);
    let mut out = String::new();
    let kind = match d.severity {
        Severity::Error => w.error,
        Severity::Warning => w.warning,
    };
    let _ = writeln!(out, "{}[{}]: {}", kind, d.code, d.message);
    let (path, line, col) = map.location(d.span);
    let mut max_line = line;
    for (s, _) in &d.secondary {
        max_line = max_line.max(map.location(*s).1);
    }
    let gutter = max_line.to_string().len();
    let _ = writeln!(out, "{:>gutter$}--> {}:{}:{}", "", path, line, col);
    snippet(&mut out, map, d.span, d.label.as_deref().unwrap_or(""), '^', gutter);
    for (s, text) in &d.secondary {
        let (p, l, c) = map.location(*s);
        if s.file != d.span.file {
            let _ = writeln!(out, "{:>gutter$}::: {}:{}:{}", "", p, l, c);
        }
        snippet(&mut out, map, *s, text, '-', gutter);
    }
    for n in &d.notes {
        let _ = writeln!(out, "{:>gutter$} = {}: {}", "", w.note, n);
    }
    if let Some(h) = &d.help {
        let _ = writeln!(out, "{:>gutter$} = {}: {}", "", w.help, h);
    }
    if let Some(fx) = &d.fix {
        let _ = writeln!(out, "{:>gutter$} = {}: {}: `{}`", "", w.fix, fx.message, fx.replacement);
    }
    out
}

pub fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_span(map: &SourceMap, s: Span) -> String {
    let f = map.file(s.file);
    let (l, c) = f.line_col(s.lo);
    let (el, ec) = f.line_col(s.hi);
    format!(
        "{{\"file\":{},\"line\":{},\"column\":{},\"end_line\":{},\"end_column\":{},\"byte_start\":{},\"byte_end\":{}}}",
        json_string(&f.path),
        l,
        c,
        el,
        ec,
        s.lo,
        s.hi
    )
}

/// One JSON object per diagnostic, in a JSON array. Stable field names; see `sigra explain`.
pub fn render_json(map: &SourceMap, diags: &[Diagnostic]) -> String {
    let mut out = String::from("[");
    for (i, d) in diags.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("\n  {");
        let sev = if d.is_error() { "error" } else { "warning" };
        let _ = write!(out, "\"severity\":\"{}\",\"code\":\"{}\",", sev, d.code);
        let _ = write!(out, "\"title\":{},", json_string(crate::codes::title(d.code)));
        let _ = write!(out, "\"message\":{},", json_string(&d.message));
        let _ = write!(out, "\"span\":{},", json_span(map, d.span));
        let _ = write!(out, "\"label\":{},", d.label.as_deref().map(json_string).unwrap_or_else(|| "null".into()));
        out.push_str("\"related\":[");
        for (j, (s, t)) in d.secondary.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            let _ = write!(out, "{{\"span\":{},\"label\":{}}}", json_span(map, *s), json_string(t));
        }
        out.push_str("],\"notes\":[");
        for (j, n) in d.notes.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            out.push_str(&json_string(n));
        }
        out.push_str("],");
        let _ = write!(out, "\"help\":{},", d.help.as_deref().map(json_string).unwrap_or_else(|| "null".into()));
        match &d.fix {
            Some(fx) => {
                let _ = write!(
                    out,
                    "\"fix\":{{\"span\":{},\"replacement\":{},\"message\":{}}}",
                    json_span(map, fx.span),
                    json_string(&fx.replacement),
                    json_string(&fx.message)
                );
            }
            None => out.push_str("\"fix\":null"),
        }
        out.push('}');
    }
    if !diags.is_empty() {
        out.push('\n');
    }
    out.push(']');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_and_column_are_one_based_and_count_characters() {
        let f = SourceFile::new("a.sg".into(), "ab\nçd x\n".into());
        assert_eq!(f.line_col(0), (1, 1));
        assert_eq!(f.line_col(3), (2, 1));
        // 'ç' is two bytes; 'x' is the 4th character of line 2
        assert_eq!(f.line_col(7), (2, 4));
        assert_eq!(f.line_text(2), "çd x");
    }

    #[test]
    fn json_escapes_control_characters() {
        assert_eq!(json_string("a\"b\\\n\u{1}"), "\"a\\\"b\\\\\\n\\u0001\"");
    }
}
