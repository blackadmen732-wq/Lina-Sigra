// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! JSON for the agent-facing commands: a value type, a deterministic writer and a strict reader.
//!
//! The writer keeps object keys in insertion order, so the same data always gives the same text.
//! The reader accepts exactly the JSON grammar (RFC 8259), except that numbers must be whole and
//! fit in 64 bits, which is all the files Sigra reads (task files) need.

use std::fmt::Write as _;

use crate::diag::json_string;

/// A JSON value. Objects keep their keys in insertion order, so output is deterministic.
#[derive(Clone, Debug)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn obj(pairs: Vec<(&str, Json)>) -> Json {
        Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    pub fn str(s: impl Into<String>) -> Json {
        Json::Str(s.into())
    }

    pub fn strs<S: Into<String>>(items: impl IntoIterator<Item = S>) -> Json {
        Json::Arr(items.into_iter().map(|s| Json::Str(s.into())).collect())
    }

    fn is_scalar(&self) -> bool {
        !matches!(self, Json::Arr(_) | Json::Obj(_))
    }

    fn compact(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(n) => {
                let _ = write!(out, "{}", n);
            }
            Json::Str(s) => out.push_str(&json_string(s)),
            Json::Arr(items) => {
                out.push('[');
                for (i, x) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    x.compact(out);
                }
                out.push(']');
            }
            Json::Obj(pairs) => {
                out.push('{');
                for (i, (k, v)) in pairs.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&json_string(k));
                    out.push_str(": ");
                    v.compact(out);
                }
                out.push('}');
            }
        }
    }

    /// The layout: the top-level object has one key per line, and a list of records directly
    /// under it has one record per line. Everything deeper is written on the record's line, so
    /// each symbol, call or diagnostic is one line of text (easy to grep, cheap to read).
    fn pretty(&self, out: &mut String, level: usize) {
        let breaks = match self {
            Json::Obj(pairs) => level == 0 && !pairs.is_empty(),
            Json::Arr(items) => level <= 1 && items.iter().any(|x| !x.is_scalar()),
            _ => false,
        };
        if !breaks {
            self.compact(out);
            return;
        }
        let pad = "  ".repeat(level + 1);
        match self {
            Json::Arr(items) => {
                out.push_str("[\n");
                for (i, x) in items.iter().enumerate() {
                    out.push_str(&pad);
                    x.pretty(out, level + 1);
                    if i + 1 < items.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&"  ".repeat(level));
                out.push(']');
            }
            Json::Obj(pairs) => {
                out.push_str("{\n");
                for (i, (k, v)) in pairs.iter().enumerate() {
                    out.push_str(&pad);
                    out.push_str(&json_string(k));
                    out.push_str(": ");
                    v.pretty(out, level + 1);
                    if i + 1 < pairs.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&"  ".repeat(level));
                out.push('}');
            }
            _ => self.compact(out),
        }
    }

    /// The value on one line, with no line break at the end.
    pub fn to_compact(&self) -> String {
        let mut s = String::new();
        self.compact(&mut s);
        s
    }

    /// The value as indented JSON text, ending with a line break.
    pub fn to_pretty(&self) -> String {
        let mut s = String::new();
        self.pretty(&mut s, 0);
        s.push('\n');
        s
    }
}

// ----- reading ------------------------------------------------------------------------------

impl Json {
    /// Parse a complete JSON document.
    pub fn parse(text: &str) -> Result<Json, String> {
        Json::read(text, false)
    }

    /// Parse JSON from another program (an editor): numbers with a fraction or an exponent are
    /// accepted and read as `null`, since nothing Sigra reads from them needs one.
    pub fn parse_lenient(text: &str) -> Result<Json, String> {
        Json::read(text, true)
    }

    fn read(text: &str, lenient: bool) -> Result<Json, String> {
        let mut r = Reader { s: text.as_bytes(), i: 0, lenient };
        let v = r.value(0)?;
        r.ws();
        if r.i != r.s.len() {
            return Err(r.error("unexpected text after the JSON value"));
        }
        Ok(v)
    }

    /// The value of a key of an object.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(items) => Some(items),
            _ => None,
        }
    }
}

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
    lenient: bool,
}

impl<'a> Reader<'a> {
    fn error(&self, what: &str) -> String {
        let line = self.s[..self.i.min(self.s.len())].iter().filter(|b| **b == b'\n').count() + 1;
        format!("invalid JSON at line {}: {}", line, what)
    }

    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) -> Result<(), String> {
        self.ws();
        if self.s.get(self.i) == Some(&c) {
            self.i += 1;
            Ok(())
        } else {
            Err(self.error(&format!("expected `{}`", c as char)))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > 128 {
            return Err(self.error("nested too deeply"));
        }
        self.ws();
        match self.s.get(self.i).copied() {
            Some(b'{') => {
                self.i += 1;
                let mut pairs: Vec<(String, Json)> = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(Json::Obj(pairs));
                }
                loop {
                    self.ws();
                    let key = self.string()?;
                    if pairs.iter().any(|(k, _)| *k == key) {
                        return Err(self.error(&format!("the key {:?} appears twice", key)));
                    }
                    self.eat(b':')?;
                    let v = self.value(depth + 1)?;
                    pairs.push((key, v));
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(Json::Obj(pairs));
                        }
                        _ => return Err(self.error("expected `,` or `}`")),
                    }
                }
            }
            Some(b'[') => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(Json::Arr(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(Json::Arr(items));
                        }
                        _ => return Err(self.error("expected `,` or `]`")),
                    }
                }
            }
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.word("true", Json::Bool(true)),
            Some(b'f') => self.word("false", Json::Bool(false)),
            Some(b'n') => self.word("null", Json::Null),
            Some(c) if c == b'-' || c.is_ascii_digit() => {
                let start = self.i;
                if c == b'-' {
                    self.i += 1;
                }
                while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                    self.i += 1;
                }
                if matches!(self.s.get(self.i), Some(b'.' | b'e' | b'E')) {
                    if !self.lenient {
                        return Err(self.error("only whole numbers are supported"));
                    }
                    // a number with a fraction or an exponent reads as null
                    while self.i < self.s.len() && matches!(self.s[self.i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                        self.i += 1;
                    }
                    return Ok(Json::Null);
                }
                let text = std::str::from_utf8(&self.s[start..self.i]).unwrap_or("");
                if text == "-" || (text.len() > 1 && text.trim_start_matches('-').starts_with('0') && text.trim_start_matches('-').len() > 1) {
                    return Err(self.error("invalid number"));
                }
                text.parse::<i64>().map(Json::Int).map_err(|_| self.error("the number does not fit in 64 bits"))
            }
            Some(_) => Err(self.error("expected a value")),
            None => Err(self.error("unexpected end of input")),
        }
    }

    fn word(&mut self, w: &str, v: Json) -> Result<Json, String> {
        if self.s[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            Ok(v)
        } else {
            Err(self.error("expected a value"))
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let digits = self.s.get(self.i..self.i + 4).ok_or_else(|| self.error("incomplete \\u escape"))?;
        let text = std::str::from_utf8(digits).map_err(|_| self.error("bad \\u escape"))?;
        let n = u32::from_str_radix(text, 16).map_err(|_| self.error("bad \\u escape"))?;
        self.i += 4;
        Ok(n)
    }

    fn string(&mut self) -> Result<String, String> {
        if self.s.get(self.i) != Some(&b'"') {
            return Err(self.error("expected a string"));
        }
        self.i += 1;
        let mut out = String::new();
        loop {
            let c = *self.s.get(self.i).ok_or_else(|| self.error("unterminated string"))?;
            match c {
                b'"' => {
                    self.i += 1;
                    return Ok(out);
                }
                b'\\' => {
                    let e = *self.s.get(self.i + 1).ok_or_else(|| self.error("unterminated string"))?;
                    self.i += 2;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let mut n = self.hex4()?;
                            if (0xD800..0xDC00).contains(&n) && self.s.get(self.i..self.i + 2) == Some(b"\\u") {
                                self.i += 2;
                                let low = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&low) {
                                    return Err(self.error("bad surrogate pair"));
                                }
                                n = 0x10000 + ((n - 0xD800) << 10) + (low - 0xDC00);
                            }
                            out.push(char::from_u32(n).ok_or_else(|| self.error("bad \\u escape"))?);
                        }
                        _ => return Err(self.error("bad escape in a string")),
                    }
                }
                c if c < 0x20 => return Err(self.error("control character in a string")),
                _ => {
                    let start = self.i;
                    let mut end = self.i + 1;
                    while end < self.s.len() && (self.s[end] & 0xC0) == 0x80 {
                        end += 1;
                    }
                    out.push_str(std::str::from_utf8(&self.s[start..end]).map_err(|_| self.error("invalid UTF-8"))?);
                    self.i = end;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Json;

    #[test]
    fn written_json_reads_back() {
        let v = Json::obj(vec![
            ("name", Json::str("a \"quoted\" name\nwith a line break and é")),
            ("count", Json::Int(-42)),
            ("flags", Json::Arr(vec![Json::Bool(true), Json::Bool(false), Json::Null])),
            ("nested", Json::obj(vec![("list", Json::strs(["x", "y"]))])),
        ]);
        let text = v.to_pretty();
        let back = Json::parse(&text).unwrap();
        assert_eq!(back.to_pretty(), text);
        assert_eq!(back.get("count").and_then(Json::as_i64), Some(-42));
        assert_eq!(back.get("nested").and_then(|n| n.get("list")).and_then(Json::as_array).map(|a| a.len()), Some(2));
    }

    #[test]
    fn the_reader_is_strict() {
        for bad in ["", "{", "[1,]", "{\"a\": 1,}", "{\"a\" 1}", "01", "1.5", "\"\\x\"", "{\"a\": 1, \"a\": 2}", "[1] 2", "tru"] {
            assert!(Json::parse(bad).is_err(), "accepted {:?}", bad);
        }
        assert_eq!(Json::parse("\"\\u00e9\\ud83d\\ude00\"").unwrap().as_str(), Some("é😀"));
        assert_eq!(Json::parse(" [ ] ").unwrap().as_array().map(|a| a.len()), Some(0));
    }
}
