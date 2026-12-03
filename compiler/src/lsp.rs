// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra lsp`: a language server over standard input and output.
//!
//! It speaks the Language Server Protocol (JSON-RPC 2.0 with `Content-Length` framing) and gives
//! an editor what the command-line tools give a person:
//!
//! - diagnostics as you type, the same as `sigra check` (in Spanish with `SIGRA_LANG=es`), with
//!   the error code, the related places and the help;
//! - hover: the signature and effects of the function, type, field or variant under the cursor;
//! - go to definition;
//! - the symbols of a file (the outline);
//! - formatting with `sigra fmt`;
//! - completion of names, keywords, and fields and methods after `.`.
//!
//! The server analyses the text the editor holds, saved or not: an open file's text replaces the
//! file on disk for every analysis, including when another file imports it. Each open file is
//! analysed as the entry of a program, except that a file without `main` is a module, not an
//! error.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use crate::diag::{Diagnostic, Diags, Severity, SourceFile, Span};
use crate::intel::{Model, Symbol, Target};
use crate::json::Json;
use crate::locale::{self, Lang};
use crate::semantic::collect::SourceLoader;
use crate::semantic::types::Program;

const KEYWORDS: &[&str] = &[
    "fn", "let", "var", "if", "else", "while", "for", "in", "break", "continue", "return", "match", "struct", "enum", "impl", "import", "pub", "true", "false", "uses", "own", "mut", "self", "Self", "const", "as",
    "extern", "unsafe", "requires", "ensures", "test", "panics",
];

/// Run the server until the editor sends `exit`. Returns the process exit status: 0 after a
/// `shutdown` request, 1 otherwise (as the protocol asks).
pub fn serve(input: &mut dyn BufRead, output: &mut dyn Write) -> i32 {
    let mut s = Server { out: output, docs: HashMap::new(), uris: HashMap::new(), published: BTreeMap::new(), shutdown: false, lang: Lang::from_env() };
    loop {
        let body = match read_message(input) {
            Ok(Some(b)) => b,
            Ok(None) => return if s.shutdown { 0 } else { 1 },
            Err(e) => {
                eprintln!("sigra lsp: {}", e);
                return 1;
            }
        };
        let msg = match Json::parse_lenient(&body) {
            Ok(m) => m,
            Err(e) => {
                s.send(Json::obj(vec![("jsonrpc", Json::str("2.0")), ("id", Json::Null), ("error", error(-32700, &e))]));
                continue;
            }
        };
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("").to_string();
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Json::Null);
        if method == "exit" {
            return if s.shutdown { 0 } else { 1 };
        }
        // a compiler crash must not take the editor's server down
        let reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.handle(&method, &params, id.is_some())));
        let reply = reply.unwrap_or_else(|_| Err((-32603, format!("the compiler crashed while handling `{}`", method))));
        if let Some(id) = id {
            let mut pairs = vec![("jsonrpc", Json::str("2.0")), ("id", id)];
            match reply {
                Ok(v) => pairs.push(("result", v)),
                Err((code, text)) => pairs.push(("error", error(code, &text))),
            }
            s.send(Json::obj(pairs));
        }
    }
}

fn error(code: i64, message: &str) -> Json {
    Json::obj(vec![("code", Json::Int(code)), ("message", Json::str(message))])
}

/// Read one message: headers, a blank line, then `Content-Length` bytes. `None` at end of input.
fn read_message(input: &mut dyn BufRead) -> Result<Option<String>, String> {
    let mut length = None;
    let mut any = false;
    loop {
        let mut line = String::new();
        let n = input.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            return if any { Err("the input ended inside a message header".into()) } else { Ok(None) };
        }
        any = true;
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if length.is_some() {
                break;
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                length = Some(v.trim().parse::<usize>().map_err(|_| format!("bad Content-Length `{}`", v.trim()))?);
            }
        }
    }
    let mut buf = vec![0u8; length.unwrap_or(0)];
    input.read_exact(&mut buf).map_err(|e| e.to_string())?;
    String::from_utf8(buf).map(Some).map_err(|_| "a message is not UTF-8".into())
}

type Reply = Result<Json, (i64, String)>;

struct Server<'a> {
    out: &'a mut dyn Write,
    /// The text of each open document, by path.
    docs: HashMap<PathBuf, String>,
    /// The URI the editor used for each path, to send back unchanged.
    uris: HashMap<PathBuf, String>,
    /// For each analysed entry, the files that got diagnostics, to clear them later.
    published: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    shutdown: bool,
    lang: Lang,
}

/// Open documents first, then the disk.
struct Overlay<'a>(&'a HashMap<PathBuf, String>);

impl SourceLoader for Overlay<'_> {
    fn load(&mut self, path: &Path) -> Result<String, String> {
        match self.0.get(path) {
            Some(t) => Ok(t.clone()),
            None => std::fs::read_to_string(path).map_err(|e| e.to_string()),
        }
    }
}

impl Server<'_> {
    fn send(&mut self, msg: Json) {
        let body = msg.to_compact();
        let _ = write!(self.out, "Content-Length: {}\r\n\r\n{}", body.len(), body);
        let _ = self.out.flush();
    }

    fn notify(&mut self, method: &str, params: Json) {
        self.send(Json::obj(vec![("jsonrpc", Json::str("2.0")), ("method", Json::str(method)), ("params", params)]));
    }

    fn handle(&mut self, method: &str, params: &Json, is_request: bool) -> Reply {
        match method {
            "initialize" => Ok(Json::obj(vec![
                (
                    "capabilities",
                    Json::obj(vec![
                        ("textDocumentSync", Json::obj(vec![("openClose", Json::Bool(true)), ("change", Json::Int(1)), ("save", Json::obj(vec![("includeText", Json::Bool(true))]))])),
                        ("hoverProvider", Json::Bool(true)),
                        ("definitionProvider", Json::Bool(true)),
                        ("documentSymbolProvider", Json::Bool(true)),
                        ("documentFormattingProvider", Json::Bool(true)),
                        ("completionProvider", Json::obj(vec![("triggerCharacters", Json::strs(["."]))])),
                    ]),
                ),
                ("serverInfo", Json::obj(vec![("name", Json::str("sigra")), ("version", Json::str(env!("CARGO_PKG_VERSION")))])),
            ])),
            "shutdown" => {
                self.shutdown = true;
                Ok(Json::Null)
            }
            "textDocument/didOpen" => {
                let doc = params.get("textDocument").ok_or_else(bad)?;
                let path = self.path_of(doc)?;
                let text = doc.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
                self.docs.insert(path.clone(), text);
                self.check(&path);
                Ok(Json::Null)
            }
            "textDocument/didChange" => {
                let path = self.path_of(params.get("textDocument").ok_or_else(bad)?)?;
                // full synchronisation: the last change holds the whole text
                if let Some(t) = params.get("contentChanges").and_then(|c| c.as_array()).and_then(|c| c.last()).and_then(|c| c.get("text")).and_then(|t| t.as_str()) {
                    self.docs.insert(path.clone(), t.to_string());
                }
                self.check(&path);
                Ok(Json::Null)
            }
            "textDocument/didSave" => {
                let path = self.path_of(params.get("textDocument").ok_or_else(bad)?)?;
                if let Some(t) = params.get("text").and_then(|t| t.as_str()) {
                    self.docs.insert(path.clone(), t.to_string());
                }
                self.check(&path);
                Ok(Json::Null)
            }
            "textDocument/didClose" => {
                let path = self.path_of(params.get("textDocument").ok_or_else(bad)?)?;
                self.docs.remove(&path);
                // the file's own problems are shown while it is open
                for f in self.published.remove(&path).unwrap_or_default() {
                    if !self.published.values().any(|s| s.contains(&f)) {
                        let uri = self.uri_of(&f);
                        self.notify("textDocument/publishDiagnostics", Json::obj(vec![("uri", Json::str(uri)), ("diagnostics", Json::Arr(Vec::new()))]));
                    }
                }
                Ok(Json::Null)
            }
            "textDocument/hover" => self.at_position(params, |s, model, file, offset, text| {
                let found = resolve(model, file, offset, text);
                if found.is_empty() {
                    return Json::Null;
                }
                let mut md = String::new();
                for sym in found.iter().take(5) {
                    if !md.is_empty() {
                        md.push_str("\n---\n");
                    }
                    md.push_str(&format!("```sigra\n{}\n```\n{}", sym.signature, describe(sym)));
                }
                let _ = s;
                Json::obj(vec![("contents", Json::obj(vec![("kind", Json::str("markdown")), ("value", Json::str(md))]))])
            }),
            "textDocument/definition" => self.at_position(params, |s, model, file, offset, text| {
                let found = resolve(model, file, offset, text);
                Json::Arr(found.iter().map(|sym| s.location(model.prog, sym.span)).collect())
            }),
            "textDocument/documentSymbol" => {
                let path = self.path_of(params.get("textDocument").ok_or_else(bad)?)?;
                let Some((prog, complete)) = self.tolerant(&path) else { return Ok(Json::Arr(Vec::new())) };
                let model = Model::build(&prog, &path, complete);
                let Some(file) = file_id(&prog, &path) else { return Ok(Json::Arr(Vec::new())) };
                let list = model
                    .symbols
                    .iter()
                    .filter(|sym| sym.span.file == file && sym.kind != "module")
                    .map(|sym| {
                        let mut pairs = vec![("name", Json::str(sym.name.rsplit('.').next().unwrap_or(&sym.name))), ("kind", Json::Int(symbol_kind(sym.kind))), ("location", self.location(&prog, sym.extent))];
                        if let Some(c) = &sym.container {
                            pairs.push(("containerName", Json::str(c.clone())));
                        }
                        Json::obj(pairs)
                    })
                    .collect();
                Ok(Json::Arr(list))
            }
            "textDocument/formatting" => {
                let path = self.path_of(params.get("textDocument").ok_or_else(bad)?)?;
                let text = self.text(&path);
                match crate::fmt::format(&text) {
                    Ok(new) if new != text => {
                        let end = position(&text, text.len());
                        let range = Json::obj(vec![("start", pos_json(0, 0)), ("end", pos_json(end.0, end.1))]);
                        Ok(Json::Arr(vec![Json::obj(vec![("range", range), ("newText", Json::str(new))])]))
                    }
                    // unchanged, or the file does not parse (its diagnostics say why)
                    _ => Ok(Json::Arr(Vec::new())),
                }
            }
            "textDocument/completion" => self.at_position(params, |_, model, _, offset, text| completions(model, offset, text)),
            _ if is_request => Err((-32601, format!("`{}` is not supported", method))),
            // notifications the server does not need ($/cancelRequest, initialized, ...)
            _ => Ok(Json::Null),
        }
    }

    fn path_of(&mut self, doc: &Json) -> Result<PathBuf, (i64, String)> {
        let uri = doc.get("uri").and_then(|u| u.as_str()).ok_or_else(bad)?;
        let path = uri_to_path(uri).ok_or_else(|| (-32602, format!("only file: URIs are supported, not `{}`", uri)))?;
        self.uris.entry(path.clone()).or_insert_with(|| uri.to_string());
        Ok(path)
    }

    fn uri_of(&self, path: &Path) -> String {
        self.uris.get(path).cloned().unwrap_or_else(|| path_to_uri(path))
    }

    fn text(&self, path: &Path) -> String {
        self.docs.get(path).cloned().or_else(|| std::fs::read_to_string(path).ok()).unwrap_or_default()
    }

    fn location(&self, prog: &Program, span: Span) -> Json {
        let f = prog.sources.file(span.file);
        let path = PathBuf::from(&f.path);
        Json::obj(vec![("uri", Json::str(self.uri_of(&path))), ("range", range(f, span))])
    }

    /// The program with `path` as its entry, analysed as far as it goes even with errors.
    fn tolerant(&self, path: &Path) -> Option<(Program, bool)> {
        let mut diags = Diags::default();
        crate::semantic::analyze_tolerant_as(path, &mut Overlay(&self.docs), &mut diags, false).ok()
    }

    fn at_position(&mut self, params: &Json, f: impl FnOnce(&Self, &Model, crate::diag::FileId, usize, &str) -> Json) -> Reply {
        let path = self.path_of(params.get("textDocument").ok_or_else(bad)?)?;
        let pos = params.get("position").ok_or_else(bad)?;
        let line = pos.get("line").and_then(|l| l.as_i64()).unwrap_or(0).max(0) as usize;
        let character = pos.get("character").and_then(|c| c.as_i64()).unwrap_or(0).max(0) as usize;
        let Some((prog, complete)) = self.tolerant(&path) else { return Ok(Json::Null) };
        let Some(file) = file_id(&prog, &path) else { return Ok(Json::Null) };
        let text = prog.sources.file(file).text.clone();
        let offset = offset_of(&text, line, character);
        let model = Model::build(&prog, &path, complete);
        Ok(f(self, &model, file, offset, &text))
    }

    /// Analyse the program whose entry is `path` and publish its diagnostics, file by file.
    fn check(&mut self, path: &Path) {
        let mut diags = Diags::default();
        let prog = match crate::semantic::analyze_as(path, &mut Overlay(&self.docs), &mut diags, false) {
            Ok(p) => p,
            Err(_) => return,
        };
        // unused functions are judged from `main`; a module's are judged where it is imported
        if !diags.has_errors() && prog.main.is_some() {
            for w in crate::agent::unused_warnings(&prog) {
                diags.push(w);
            }
        }
        let mut by_file: BTreeMap<PathBuf, Vec<Json>> = BTreeMap::new();
        // every user file of the program gets a list, so fixed problems disappear
        for m in &prog.modules {
            if !m.is_prelude && !m.is_std {
                by_file.entry(PathBuf::from(&prog.sources.file(m.file).path)).or_default();
            }
        }
        for d in &diags.list {
            let f = prog.sources.file(d.span.file);
            by_file.entry(PathBuf::from(&f.path)).or_default().push(self.diagnostic(&prog, d));
        }
        let before = self.published.remove(path).unwrap_or_default();
        for old in before {
            by_file.entry(old).or_default();
        }
        self.published.insert(path.to_path_buf(), by_file.keys().cloned().collect());
        for (file, list) in by_file {
            let uri = self.uri_of(&file);
            self.notify("textDocument/publishDiagnostics", Json::obj(vec![("uri", Json::str(uri)), ("diagnostics", Json::Arr(list))]));
        }
    }

    fn diagnostic(&self, prog: &Program, d: &Diagnostic) -> Json {
        let d = locale::localize(d, self.lang);
        let w = locale::words(self.lang);
        let f = prog.sources.file(d.span.file);
        let mut message = d.message.clone();
        if let Some(l) = &d.label {
            message.push_str(&format!("\n{}", l));
        }
        for n in &d.notes {
            message.push_str(&format!("\n{}: {}", w.note, n));
        }
        if let Some(h) = &d.help {
            message.push_str(&format!("\n{}: {}", w.help, h));
        }
        if let Some(fx) = &d.fix {
            message.push_str(&format!("\n{}: {}: `{}`", w.fix, fx.message, fx.replacement));
        }
        let related: Vec<Json> = d.secondary.iter().map(|(s, text)| Json::obj(vec![("location", self.location(prog, *s)), ("message", Json::str(text.clone()))])).collect();
        let mut pairs = vec![
            ("range", range(f, d.span)),
            ("severity", Json::Int(if d.severity == Severity::Error { 1 } else { 2 })),
            ("code", Json::str(d.code)),
            ("source", Json::str("sigra")),
            ("message", Json::str(message)),
        ];
        if !related.is_empty() {
            pairs.push(("relatedInformation", Json::Arr(related)));
        }
        Json::obj(pairs)
    }
}

fn bad() -> (i64, String) {
    (-32602, "missing parameters".to_string())
}

fn file_id(prog: &Program, path: &Path) -> Option<crate::diag::FileId> {
    let want = path.display().to_string();
    prog.modules.iter().map(|m| m.file).find(|f| prog.sources.file(*f).path == want)
}

// ----- what is under the cursor ---------------------------------------------------------------

/// The symbols the position refers to: a call's callee, a declaration's own name, or the
/// declarations whose name is the word under the cursor.
fn resolve<'m>(model: &'m Model, file: crate::diag::FileId, offset: usize, text: &str) -> Vec<&'m Symbol> {
    let inside = |s: &Span| s.file == file && (s.lo as usize) <= offset && offset <= s.hi as usize;
    let Some((word, start)) = word_at(text, offset) else { return Vec::new() };
    // a declaration's name
    if let Some(sym) = model.symbols.iter().find(|s| inside(&s.span) && s.kind != "module") {
        return vec![sym];
    }
    // a call: the innermost call around the cursor whose callee has this name
    let mut best: Option<(u32, crate::semantic::types::FnId)> = None;
    for ((_, callee), sites) in &model.calls {
        for s in sites.iter().filter(|s| inside(s)) {
            let width = s.hi - s.lo;
            if best.map_or(true, |b| width < b.0) && model.fn_name(*callee).rsplit('.').next() == Some(word) {
                best = Some((width, *callee));
            }
        }
    }
    if let Some((_, f)) = best {
        if let Some(sym) = model.symbols.iter().find(|s| s.target == Some(Target::Fn(f)) && s.kind != "module" && s.kind != "struct" && s.kind != "enum") {
            return vec![sym];
        }
    }
    // the word: after `.` a member; otherwise an item
    let after_dot = text[..start].trim_end().ends_with('.');
    let member = |k: &str| matches!(k, "method" | "field" | "variant" | "associated function");
    let mut found: Vec<&Symbol> = model.symbols.iter().filter(|s| s.name.rsplit('.').next() == Some(word) && s.kind != "module").collect();
    if found.iter().any(|s| member(s.kind) == after_dot) {
        found.retain(|s| member(s.kind) == after_dot);
    }
    found
}

fn describe(sym: &Symbol) -> String {
    let mut out = String::from(sym.kind);
    if let Some(c) = &sym.container {
        out.push_str(&format!(" of `{}`", c));
    }
    if !sym.public {
        out.push_str(", private");
    }
    if let Some(e) = &sym.effects {
        if e.is_empty() && matches!(sym.kind, "function" | "method" | "associated function") {
            out.push_str(", no effects");
        }
    }
    out
}

/// The identifier around a byte offset, and where it starts.
fn word_at(text: &str, offset: usize) -> Option<(&str, usize)> {
    let offset = offset.min(text.len());
    let is_id = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let start = text[..offset].char_indices().rev().take_while(|(_, c)| is_id(*c)).last().map(|(i, _)| i).unwrap_or(offset);
    let end = text[offset..].char_indices().find(|(_, c)| !is_id(*c)).map(|(i, _)| offset + i).unwrap_or(text.len());
    if start == end {
        None
    } else {
        Some((&text[start..end], start))
    }
}

fn completions(model: &Model, offset: usize, text: &str) -> Json {
    let offset = offset.min(text.len());
    let start = word_at(text, offset).map(|(_, s)| s.min(offset)).unwrap_or(offset);
    let after_dot = text[..start].ends_with('.');
    let mut items: BTreeMap<String, Json> = BTreeMap::new();
    let mut add = |label: &str, kind: i64, detail: Option<&str>| {
        if label.is_empty() || items.contains_key(label) {
            return;
        }
        let mut pairs = vec![("label", Json::str(label)), ("kind", Json::Int(kind))];
        if let Some(d) = detail {
            pairs.push(("detail", Json::str(d)));
        }
        items.insert(label.to_string(), Json::obj(pairs));
    };
    for s in &model.symbols {
        let member = matches!(s.kind, "method" | "field" | "variant" | "associated function");
        if s.kind == "module" || member != after_dot {
            continue;
        }
        add(s.name.rsplit('.').next().unwrap_or(&s.name), completion_kind(s.kind), Some(&s.signature));
    }
    if after_dot {
        // methods of the built-in types
        for (_, name) in model.prog.builtin_methods.keys() {
            add(name, 2, None);
        }
    } else {
        for k in KEYWORDS {
            add(k, 14, None);
        }
        for f in &model.prog.fns {
            if f.module == 0 && f.self_mode.is_none() && !f.name.contains('.') {
                add(&f.name, 3, None);
            }
        }
    }
    Json::obj(vec![("isIncomplete", Json::Bool(false)), ("items", Json::Arr(items.into_values().collect()))])
}

fn symbol_kind(kind: &str) -> i64 {
    match kind {
        "module" => 2,
        "method" | "associated function" => 6,
        "field" => 8,
        "enum" => 10,
        "constant" => 14,
        "variant" => 22,
        "struct" => 23,
        _ => 12,
    }
}

fn completion_kind(kind: &str) -> i64 {
    match kind {
        "method" | "associated function" => 2,
        "field" => 5,
        "enum" => 13,
        "constant" => 21,
        "variant" => 20,
        "struct" => 22,
        _ => 3,
    }
}

// ----- positions: LSP counts lines from 0 and characters in UTF-16 units -------------------------

fn pos_json(line: usize, character: usize) -> Json {
    Json::obj(vec![("line", Json::Int(line as i64)), ("character", Json::Int(character as i64))])
}

/// Line and UTF-16 column of a byte offset.
fn position(text: &str, offset: usize) -> (usize, usize) {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &text[..offset];
    let line = before.matches('\n').count();
    let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
    (line, text[line_start..offset].encode_utf16().count())
}

/// Byte offset of a line and UTF-16 column (clamped to the line).
fn offset_of(text: &str, line: usize, character: usize) -> usize {
    let mut start = 0;
    for _ in 0..line {
        match text[start..].find('\n') {
            Some(i) => start += i + 1,
            None => return text.len(),
        }
    }
    let end = text[start..].find('\n').map(|i| start + i).unwrap_or(text.len());
    let mut units = 0;
    for (i, c) in text[start..end].char_indices() {
        if units >= character {
            return start + i;
        }
        units += c.len_utf16();
    }
    end
}

fn range(f: &SourceFile, span: Span) -> Json {
    let (l0, c0) = position(&f.text, span.lo as usize);
    let (l1, c1) = position(&f.text, span.hi.max(span.lo) as usize);
    Json::obj(vec![("start", pos_json(l0, c0)), ("end", pos_json(l1, c1))])
}

// ----- file URIs ------------------------------------------------------------------------------

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // an authority (`file://host/...`) other than localhost is not a local file
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let mut s = String::from_utf8(out).ok()?;
    // `file:///c:/x` on Windows
    if s.len() > 2 && s.as_bytes()[2] == b':' && s.as_bytes()[1].is_ascii_alphabetic() {
        s.remove(0);
    }
    Some(PathBuf::from(s))
}

pub fn path_to_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    let s = path.display().to_string().replace('\\', "/");
    if !s.starts_with('/') {
        out.push('/');
    }
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_utf16_units() {
        let t = "let a = \"ñ😀\"\nb";
        let off = t.find('b').unwrap();
        assert_eq!(position(t, off), (1, 0));
        let close = t.rfind('"').unwrap();
        assert_eq!(position(t, close), (0, 12));
        assert_eq!(offset_of(t, 0, 12), close);
        assert_eq!(offset_of(t, 1, 0), off);
        assert_eq!(offset_of(t, 5, 0), t.len());
    }

    #[test]
    fn uris_round_trip() {
        let p = PathBuf::from("/tmp/a dir/ñ.sg");
        let u = path_to_uri(&p);
        assert_eq!(u, "file:///tmp/a%20dir/%C3%B1.sg");
        assert_eq!(uri_to_path(&u), Some(p));
        assert_eq!(uri_to_path("untitled:Untitled-1"), None);
    }

    #[test]
    fn words_under_the_cursor() {
        assert_eq!(word_at("x.withdraw(1)", 4), Some(("withdraw", 2)));
        assert_eq!(word_at("x.withdraw(1)", 10), Some(("withdraw", 2)));
        assert_eq!(word_at("a + b", 2), None);
    }
}
