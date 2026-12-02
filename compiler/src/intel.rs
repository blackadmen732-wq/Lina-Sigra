// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Sigra Code Intelligence: the structure of a program as data.
//!
//! Agents, editors and review tools should read facts about a program from the compiler instead
//! of reconstructing them from text. This module builds one [`Model`] of a program, and each
//! command prints a view of it:
//!
//! - `sigra symbols`: every module, function, method, type, field, variant and constant, with its
//!   signature, visibility, effects and location;
//! - `sigra graph`: modules and their imports, the call graph with call sites, which types each
//!   function uses and which types contain which;
//! - `sigra impact NAME`: what a change to a function or type can affect: its transitive callers,
//!   the entry points that reach it, what it depends on, and the files involved;
//! - `sigra index`: all of the above plus file hashes and a summary of the diagnostics, in one
//!   deterministic file that tools can read without running the compiler. `--check` reports
//!   whether the file still matches the sources.
//!
//! The model is built by tolerant analysis, so it also describes code that does not compile
//! yet; it then says `"complete": false`. JSON output carries `"version": 1`: later versions may
//! add fields, but existing fields keep their meaning.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::diag::{json_string, Diags, FileId, Span};
use crate::frontend::ast::{ExternBlock, ImplDecl, ItemKind};
use crate::semantic::types::*;

/// The version of the JSON formats written by this module.
pub const FORMAT_VERSION: i64 = 1;

// ----- JSON ----------------------------------------------------------------------------------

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

    /// The value as indented JSON text, ending with a line break.
    pub fn to_pretty(&self) -> String {
        let mut s = String::new();
        self.pretty(&mut s, 0);
        s.push('\n');
        s
    }
}

// ----- the model -----------------------------------------------------------------------------

/// What a function-level query is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Fn(FnId),
    Type(AdtId),
}

/// One named thing in the program.
#[derive(Clone, Debug)]
pub struct Symbol {
    /// Qualified name: `withdraw`, `Account.withdraw`, `ledger.Entry.amount` (items of the entry
    /// module are not prefixed with its name).
    pub name: String,
    /// `module`, `function`, `method`, `associated function`, `foreign function`, `struct`,
    /// `enum`, `field`, `variant` or `constant`.
    pub kind: &'static str,
    pub module: ModId,
    /// The type a method, field or variant belongs to.
    pub container: Option<String>,
    /// The declaration as the compiler sees it, e.g. `fn withdraw(mut self, amount: Int) -> Int`.
    pub signature: String,
    /// The part of the signature after the name, for one-line listings.
    detail: String,
    pub public: bool,
    /// Declared effects (functions only).
    pub effects: Option<Vec<String>>,
    /// The name.
    pub span: Span,
    /// The whole definition.
    pub extent: Span,
    /// The function or type a query about this symbol is about.
    pub target: Option<Target>,
}

/// Everything the tools know about one program.
pub struct Model<'p> {
    pub prog: &'p Program,
    root: PathBuf,
    entry_file: FileId,
    /// Whether every stage of analysis completed without errors.
    pub complete: bool,
    pub symbols: Vec<Symbol>,
    /// Functions outside the prelude (user and foreign), in declaration order.
    pub functions: Vec<FnId>,
    /// Types outside the prelude, in declaration order.
    pub types: Vec<AdtId>,
    /// Calls between `functions`, with the location of every call.
    pub calls: BTreeMap<(FnId, FnId), Vec<Span>>,
    /// Types (outside the prelude) that each function mentions in its signature or body.
    pub type_uses: BTreeMap<FnId, BTreeSet<AdtId>>,
    /// Types that each type contains in its fields or variant payloads.
    pub type_contains: BTreeMap<AdtId, BTreeSet<AdtId>>,
    /// Functions reachable from `main` or from a public function of an imported module.
    pub reachable: BTreeSet<FnId>,
    /// `main`, and the public functions of imported modules (other programs may call them).
    pub roots: BTreeSet<FnId>,
    /// Position of each function and type in declaration order, for stable output.
    fn_order: HashMap<FnId, usize>,
    type_order: HashMap<AdtId, usize>,
}

fn collect_adts(t: &Ty, out: &mut BTreeSet<AdtId>) {
    match t {
        Ty::List(e) => collect_adts(e, out),
        Ty::Adt(id, args) => {
            out.insert(*id);
            for a in args {
                collect_adts(a, out);
            }
        }
        _ => {}
    }
}

impl<'p> Model<'p> {
    /// Build the model. `entry` is the path the program was loaded from; file names in the output
    /// are relative to its directory.
    pub fn build(prog: &'p Program, entry: &Path, complete: bool) -> Model<'p> {
        let root = entry.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let mut m = Model {
            prog,
            root,
            entry_file: prog.module(prog.entry).file,
            complete,
            symbols: Vec::new(),
            functions: Vec::new(),
            types: Vec::new(),
            calls: BTreeMap::new(),
            type_uses: BTreeMap::new(),
            type_contains: BTreeMap::new(),
            reachable: BTreeSet::new(),
            roots: BTreeSet::new(),
            fn_order: HashMap::new(),
            type_order: HashMap::new(),
        };
        let mut fn_by_decl: HashMap<(ModId, usize, Option<usize>), FnId> = HashMap::new();
        for (i, f) in prog.fns.iter().enumerate() {
            if let FnKind::User(r) | FnKind::Extern(r, _) = &f.kind {
                fn_by_decl.insert((r.module, r.item, r.sub), i as FnId);
            }
        }
        let adt_by_name: HashMap<(ModId, u32), AdtId> = prog.adts.iter().enumerate().map(|(i, a)| ((a.module, a.span.lo), i as AdtId)).collect();
        let const_by_item: HashMap<(ModId, usize), ConstId> = prog.consts.iter().enumerate().map(|(i, c)| ((c.module, c.item), i as ConstId)).collect();

        for (mi, module) in prog.modules.iter().enumerate() {
            let mid = mi as ModId;
            if module.is_prelude {
                continue;
            }
            let len = prog.sources.file(module.file).text.len() as u32;
            m.symbols.push(Symbol {
                name: module.name.clone(),
                kind: "module",
                module: mid,
                container: None,
                signature: format!("module {}", module.name),
                detail: String::new(),
                public: true,
                effects: None,
                span: Span::new(module.file, 0, 0),
                extent: Span::new(module.file, 0, len),
                target: None,
            });
            for (ii, item) in module.ast.items.iter().enumerate() {
                match &item.kind {
                    ItemKind::Fn(f) => {
                        if let Some(&id) = fn_by_decl.get(&(mid, ii, None)) {
                            m.add_fn(id, f.name.span, item.span);
                        }
                    }
                    ItemKind::Test(f) => {
                        if let Some(&id) = fn_by_decl.get(&(mid, ii, None)) {
                            m.add_fn(id, f.name.span, item.span);
                        }
                    }
                    ItemKind::Impl(ImplDecl { methods, .. }) => {
                        for (j, f) in methods.iter().enumerate() {
                            if let Some(&id) = fn_by_decl.get(&(mid, ii, Some(j))) {
                                let extent = f.body.as_ref().map_or(f.span, |b| f.span.to(b.span));
                                m.add_fn(id, f.name.span, extent);
                            }
                        }
                    }
                    ItemKind::Extern(ExternBlock { fns, .. }) => {
                        for (j, f) in fns.iter().enumerate() {
                            if let Some(&id) = fn_by_decl.get(&(mid, ii, Some(j))) {
                                m.add_fn(id, f.name.span, f.span);
                            }
                        }
                    }
                    ItemKind::Struct(s) => {
                        if let Some(&a) = adt_by_name.get(&(mid, s.name.span.lo)) {
                            m.add_type(a, item.span);
                        }
                    }
                    ItemKind::Enum(e) => {
                        if let Some(&a) = adt_by_name.get(&(mid, e.name.span.lo)) {
                            m.add_type(a, item.span);
                        }
                    }
                    ItemKind::Const(_) => {
                        if let Some(&c) = const_by_item.get(&(mid, ii)) {
                            m.add_const(c, item.span);
                        }
                    }
                    ItemKind::Import(_) => {}
                }
            }
        }

        m.fn_order = m.functions.iter().enumerate().map(|(i, f)| (*f, i)).collect();
        m.type_order = m.types.iter().enumerate().map(|(i, a)| (*a, i)).collect();
        let known: BTreeSet<FnId> = m.functions.iter().copied().collect();
        for &f in &m.functions {
            let fd = prog.func(f);
            let mut used = BTreeSet::new();
            for p in &fd.params {
                collect_adts(&p.ty, &mut used);
            }
            collect_adts(&fd.ret, &mut used);
            if let Some(Owner::Adt(a)) = fd.owner {
                used.insert(a);
            }
            if let Some(b) = prog.bodies.get(&f) {
                for (callee, span) in &b.call_sites {
                    if known.contains(callee) {
                        m.calls.entry((f, *callee)).or_default().push(*span);
                    }
                }
                for l in &b.locals {
                    collect_adts(&l.ty, &mut used);
                }
                for t in b.expr_ty.values() {
                    collect_adts(t, &mut used);
                }
            }
            used.retain(|a| !prog.module(prog.adt(*a).module).is_prelude);
            if !used.is_empty() {
                m.type_uses.insert(f, used);
            }
        }
        for &a in &m.types {
            let adt = prog.adt(a);
            let mut inner = BTreeSet::new();
            for f in adt.fields() {
                collect_adts(&f.ty, &mut inner);
            }
            for v in adt.variants() {
                for t in &v.fields {
                    collect_adts(t, &mut inner);
                }
            }
            inner.remove(&a);
            inner.retain(|x| !prog.module(prog.adt(*x).module).is_prelude);
            if !inner.is_empty() {
                m.type_contains.insert(a, inner);
            }
        }
        m.reachable = crate::agent::reachable(prog).into_iter().filter(|f| known.contains(f)).collect();
        m.roots = m
            .functions
            .iter()
            .copied()
            .filter(|&f| Some(f) == prog.main || prog.func(f).is_test || (prog.func(f).is_user() && prog.func(f).is_pub && prog.func(f).module != prog.entry))
            .collect();
        m
    }

    fn qualify(&self, module: ModId, path: &str) -> String {
        if module == self.prog.entry {
            path.to_string()
        } else {
            format!("{}.{}", self.prog.module(module).name, path)
        }
    }

    /// The qualified name of a function or method. A test is named `test "what it checks"`.
    pub fn fn_name(&self, f: FnId) -> String {
        let fd = self.prog.func(f);
        if fd.is_test {
            return fd.name.clone();
        }
        match fd.owner {
            Some(Owner::Adt(a)) => format!("{}.{}", self.type_name(a), fd.ident),
            _ => self.qualify(fd.module, &fd.ident),
        }
    }

    /// The qualified name of a type.
    pub fn type_name(&self, a: AdtId) -> String {
        let adt = self.prog.adt(a);
        self.qualify(adt.module, &adt.name)
    }

    /// Functions in declaration order.
    fn in_order(&self, fns: impl IntoIterator<Item = FnId>) -> Vec<FnId> {
        let mut v: Vec<FnId> = fns.into_iter().collect();
        v.sort_by_key(|f| self.fn_order.get(f).copied().unwrap_or(usize::MAX));
        v.dedup();
        v
    }

    /// Types in declaration order.
    fn types_in_order(&self, ts: impl IntoIterator<Item = AdtId>) -> Vec<AdtId> {
        let mut v: Vec<AdtId> = ts.into_iter().collect();
        v.sort_by_key(|a| self.type_order.get(a).copied().unwrap_or(usize::MAX));
        v.dedup();
        v
    }

    /// The calls a function makes, in the order of their first call site.
    fn outgoing(&self, f: FnId) -> Vec<(FnId, &Vec<Span>)> {
        let mut v: Vec<(FnId, &Vec<Span>)> = self.calls.range((f, 0)..=(f, FnId::MAX)).map(|((_, to), sites)| (*to, sites)).collect();
        v.sort_by_key(|(_, sites)| sites.first().map(|s| (s.file.0, s.lo)));
        v
    }

    fn add_fn(&mut self, id: FnId, name_span: Span, extent: Span) {
        let prog = self.prog;
        let f = prog.func(id);
        let kind = match f.kind {
            FnKind::Extern(..) => "foreign function",
            _ if f.is_test => "test",
            _ if f.self_mode.is_some() => "method",
            _ if f.owner.is_some() => "associated function",
            _ => "function",
        };
        let container = match f.owner {
            Some(Owner::Adt(a)) => Some(self.type_name(a)),
            _ => None,
        };
        let (signature, detail) = if f.is_test {
            let mut sig = f.name.clone();
            let mut detail = String::new();
            if !f.effects.is_empty() {
                detail.push_str(&format!(" uses {}", f.effects.join(", ")));
            }
            if let Some(p) = prog.fn_decl(id).and_then(|d| d.test.as_ref()).and_then(|t| t.panics.as_ref()) {
                detail.push_str(&format!(" panics {:?}", p));
            }
            sig.push_str(&detail);
            (sig, detail)
        } else {
            let signature = prog.signature(id);
            let detail = signature.strip_prefix(&format!("fn {}", f.ident)).unwrap_or("").to_string();
            (signature, detail)
        };
        self.functions.push(id);
        self.symbols.push(Symbol {
            name: self.fn_name(id),
            kind,
            module: f.module,
            container,
            signature,
            detail,
            public: f.is_pub,
            effects: Some(f.effects.clone()),
            span: name_span,
            extent,
            target: Some(Target::Fn(id)),
        });
    }

    fn add_type(&mut self, a: AdtId, extent: Span) {
        let prog = self.prog;
        let adt = prog.adt(a);
        let g = &adt.generics;
        let params: Vec<String> = g
            .iter()
            .map(|gd| {
                let b = gd.bounds.names();
                if b.is_empty() {
                    gd.name.clone()
                } else {
                    format!("{}: {}", gd.name, b.join(" + "))
                }
            })
            .collect();
        let generics = if params.is_empty() { String::new() } else { format!("<{}>", params.join(", ")) };
        let tname = self.type_name(a);
        let keyword = if adt.is_enum() { "enum" } else { "struct" };
        self.types.push(a);
        self.symbols.push(Symbol {
            name: tname.clone(),
            kind: keyword,
            module: adt.module,
            container: None,
            signature: format!("{} {}{}", keyword, adt.name, generics),
            detail: generics,
            public: adt.is_pub,
            effects: None,
            span: adt.span,
            extent,
            target: Some(Target::Type(a)),
        });
        for f in adt.fields() {
            let ty = prog.display(&f.ty, g);
            self.symbols.push(Symbol {
                name: format!("{}.{}", tname, f.name),
                kind: "field",
                module: adt.module,
                container: Some(tname.clone()),
                signature: format!("{}: {}", f.name, ty),
                detail: format!(": {}", ty),
                public: f.is_pub,
                effects: None,
                span: f.span,
                extent: f.span,
                target: Some(Target::Type(a)),
            });
        }
        for v in adt.variants() {
            let payload = if v.fields.is_empty() { String::new() } else { format!("({})", v.fields.iter().map(|t| prog.display(t, g)).collect::<Vec<_>>().join(", ")) };
            self.symbols.push(Symbol {
                name: format!("{}.{}", tname, v.name),
                kind: "variant",
                module: adt.module,
                container: Some(tname.clone()),
                signature: format!("{}{}", v.name, payload),
                detail: payload,
                public: adt.is_pub,
                effects: None,
                span: v.span,
                extent: v.span,
                target: Some(Target::Type(a)),
            });
        }
    }

    fn add_const(&mut self, c: ConstId, extent: Span) {
        let k = &self.prog.consts[c as usize];
        let ty = self.prog.display(&k.ty, &[]);
        self.symbols.push(Symbol {
            name: self.qualify(k.module, &k.name),
            kind: "constant",
            module: k.module,
            container: None,
            signature: format!("const {}: {}", k.name, ty),
            detail: format!(": {}", ty),
            public: k.is_pub,
            effects: None,
            span: k.span,
            extent,
            target: None,
        });
    }

    // ----- locations ---------------------------------------------------------------------------

    /// A file name relative to the entry file's directory, with `/` separators.
    pub fn rel(&self, file: FileId) -> String {
        let p = Path::new(&self.prog.sources.file(file).path);
        let r = p.strip_prefix(&self.root).unwrap_or(p);
        r.to_string_lossy().replace('\\', "/")
    }

    fn line_col(&self, span: Span) -> (u32, u32) {
        self.prog.sources.file(span.file).line_col(span.lo)
    }

    fn location(&self, span: Span) -> Json {
        let (l, c) = self.line_col(span);
        Json::obj(vec![("file", Json::str(self.rel(span.file))), ("line", Json::Int(l as i64)), ("column", Json::Int(c as i64))])
    }

    /// The first and last line of a span.
    fn lines(&self, span: Span) -> (u32, u32) {
        let f = self.prog.sources.file(span.file);
        let (a, _) = f.line_col(span.lo);
        let (b, _) = f.line_col(if span.hi > span.lo { span.hi - 1 } else { span.lo });
        (a, b)
    }

    fn short_loc(&self, span: Span) -> String {
        let (l, _) = self.line_col(span);
        format!("{}:{}", self.rel(span.file), l)
    }

    fn fn_span(&self, f: FnId) -> Span {
        self.symbols.iter().find(|s| s.target == Some(Target::Fn(f)) && s.kind != "field" && s.kind != "variant").map_or(self.prog.func(f).span, |s| s.span)
    }

    fn type_span(&self, a: AdtId) -> Span {
        self.prog.adt(a).span
    }

    // ----- symbols ------------------------------------------------------------------------------

    fn symbol_json(&self, s: &Symbol) -> Json {
        let mut p = vec![("name", Json::str(&s.name)), ("kind", Json::str(s.kind)), ("module", Json::str(&self.prog.module(s.module).name))];
        if let Some(c) = &s.container {
            p.push(("container", Json::str(c)));
        }
        p.push(("signature", Json::str(&s.signature)));
        p.push(("public", Json::Bool(s.public)));
        if let Some(e) = &s.effects {
            p.push(("effects", Json::strs(e.iter().cloned())));
        }
        let (a, b) = self.lines(s.extent);
        p.push(("location", self.location(s.span)));
        p.push(("lines", Json::Arr(vec![Json::Int(a as i64), Json::Int(b as i64)])));
        Json::obj(p)
    }

    fn matching<'s>(&'s self, query: Option<&str>) -> impl Iterator<Item = &'s Symbol> {
        let q = query.map(|q| q.to_lowercase());
        self.symbols.iter().filter(move |s| q.as_ref().map_or(true, |q| s.name.to_lowercase().contains(q.as_str())))
    }

    /// `sigra symbols --json`.
    pub fn symbols_json(&self, query: Option<&str>) -> Json {
        Json::obj(vec![
            ("version", Json::Int(FORMAT_VERSION)),
            ("complete", Json::Bool(self.complete)),
            ("symbols", Json::Arr(self.matching(query).map(|s| self.symbol_json(s)).collect())),
        ])
    }

    /// `sigra symbols`: one line per symbol.
    pub fn symbols_text(&self, query: Option<&str>) -> String {
        let rows: Vec<(String, &Symbol)> = self
            .matching(query)
            .map(|s| {
                let (l, c) = self.line_col(s.span);
                (format!("{}:{}:{}", self.rel(s.span.file), l, c), s)
            })
            .collect();
        let width = rows.iter().map(|(at, _)| at.len()).max().unwrap_or(0);
        let mut out = String::new();
        for (at, s) in rows {
            let mut line = format!("{:<w$}  {:<20} {}{}", at, s.kind, s.name, s.detail, w = width);
            if s.kind == "module" {
                let _ = write!(line, " ({})", self.rel(s.span.file));
            }
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }

    // ----- graph --------------------------------------------------------------------------------

    fn imports(&self, m: ModId) -> Vec<String> {
        let mut v: Vec<String> = self
            .prog
            .module(m)
            .items
            .values()
            .filter_map(|r| match r {
                ItemRef::Module(c) if !self.prog.module(*c).is_prelude => Some(self.prog.module(*c).name.clone()),
                _ => None,
            })
            .collect();
        v.sort();
        v.dedup();
        v
    }

    fn modules_json(&self) -> Json {
        Json::Arr(
            self.prog
                .modules
                .iter()
                .enumerate()
                .filter(|(_, m)| !m.is_prelude)
                .map(|(i, m)| {
                    Json::obj(vec![
                        ("name", Json::str(&m.name)),
                        ("file", Json::str(self.rel(m.file))),
                        ("entry", Json::Bool(i as ModId == self.prog.entry)),
                        ("imports", Json::strs(self.imports(i as ModId))),
                    ])
                })
                .collect(),
        )
    }

    fn effects_used(&self, f: FnId) -> Vec<String> {
        let mut v: Vec<String> = self.prog.bodies.get(&f).map(|b| b.used_effects.clone()).unwrap_or_default();
        v.sort();
        v.dedup();
        v
    }

    fn functions_json(&self) -> Json {
        Json::Arr(
            self.functions
                .iter()
                .map(|&f| {
                    let fd = self.prog.func(f);
                    let kind = self.symbols.iter().find(|s| s.target == Some(Target::Fn(f))).map_or("function", |s| s.kind);
                    Json::obj(vec![
                        ("name", Json::str(self.fn_name(f))),
                        ("kind", Json::str(kind)),
                        ("module", Json::str(&self.prog.module(fd.module).name)),
                        ("public", Json::Bool(fd.is_pub)),
                        ("root", Json::Bool(self.roots.contains(&f))),
                        ("reachable", Json::Bool(self.reachable.contains(&f))),
                        ("effects", Json::strs(fd.effects.iter().cloned())),
                        ("effects_used", Json::strs(self.effects_used(f))),
                        ("location", self.location(self.fn_span(f))),
                    ])
                })
                .collect(),
        )
    }

    fn types_json(&self) -> Json {
        Json::Arr(
            self.types
                .iter()
                .map(|&a| {
                    let adt = self.prog.adt(a);
                    let args: Vec<Ty> = (0..adt.generics.len() as u32).map(Ty::Param).collect();
                    Json::obj(vec![
                        ("name", Json::str(self.type_name(a))),
                        ("kind", Json::str(if adt.is_enum() { "enum" } else { "struct" })),
                        ("module", Json::str(&self.prog.module(adt.module).name)),
                        ("public", Json::Bool(adt.is_pub)),
                        ("copy", Json::Bool(self.prog.is_copy(&Ty::Adt(a, args), &adt.generics))),
                        ("location", self.location(adt.span)),
                    ])
                })
                .collect(),
        )
    }

    fn calls_json(&self) -> Json {
        let mut out = Vec::new();
        for &from in &self.functions {
            for (to, sites) in self.outgoing(from) {
                out.push(Json::obj(vec![
                    ("from", Json::str(self.fn_name(from))),
                    ("to", Json::str(self.fn_name(to))),
                    ("sites", Json::Arr(sites.iter().map(|s| self.location(*s)).collect())),
                ]));
            }
        }
        Json::Arr(out)
    }

    fn type_uses_json(&self) -> Json {
        Json::Arr(
            self.functions
                .iter()
                .filter_map(|f| self.type_uses.get(f).map(|ts| (f, ts)))
                .map(|(f, ts)| Json::obj(vec![("function", Json::str(self.fn_name(*f))), ("types", Json::strs(self.types_in_order(ts.iter().copied()).into_iter().map(|a| self.type_name(a))))]))
                .collect(),
        )
    }

    fn type_contains_json(&self) -> Json {
        Json::Arr(
            self.types
                .iter()
                .filter_map(|a| self.type_contains.get(a).map(|ts| (a, ts)))
                .map(|(a, ts)| Json::obj(vec![("type", Json::str(self.type_name(*a))), ("contains", Json::strs(self.types_in_order(ts.iter().copied()).into_iter().map(|x| self.type_name(x))))]))
                .collect(),
        )
    }

    /// `sigra graph --json`.
    pub fn graph_json(&self) -> Json {
        Json::obj(vec![
            ("version", Json::Int(FORMAT_VERSION)),
            ("complete", Json::Bool(self.complete)),
            ("modules", self.modules_json()),
            ("functions", self.functions_json()),
            ("types", self.types_json()),
            ("calls", self.calls_json()),
            ("type_uses", self.type_uses_json()),
            ("type_contains", self.type_contains_json()),
        ])
    }

    fn effect_note(&self, f: FnId) -> String {
        let e = &self.prog.func(f).effects;
        if e.is_empty() {
            "pure".to_string()
        } else {
            format!("uses {}", e.join(", "))
        }
    }

    /// `sigra graph`: modules, functions and calls, for people.
    pub fn graph_text(&self) -> String {
        let mut out = String::new();
        for (mi, m) in self.prog.modules.iter().enumerate() {
            let mid = mi as ModId;
            if m.is_prelude {
                continue;
            }
            let imports = self.imports(mid);
            let _ = write!(out, "module {} ({})", m.name, self.rel(m.file));
            if !imports.is_empty() {
                let _ = write!(out, ", imports {}", imports.join(", "));
            }
            out.push('\n');
            for &f in self.functions.iter().filter(|&&f| self.prog.func(f).module == mid) {
                let mut notes = vec![self.effect_note(f)];
                if Some(f) == self.prog.main {
                    notes.push("entry point".into());
                } else if self.prog.func(f).is_test {
                    notes.push("test".into());
                } else if self.roots.contains(&f) {
                    notes.push("public API".into());
                }
                if !self.reachable.contains(&f) && matches!(self.prog.func(f).kind, FnKind::User(_)) {
                    notes.push("never called".into());
                }
                let _ = writeln!(out, "  {}  [{}]", self.fn_name(f), notes.join(", "));
                for (to, sites) in self.outgoing(f) {
                    let at: Vec<String> = sites.iter().map(|s| self.short_loc(*s)).collect();
                    let _ = writeln!(out, "    -> {}  ({})", self.fn_name(to), at.join(", "));
                }
            }
        }
        if !self.types.is_empty() {
            out.push_str("types\n");
            for &a in &self.types {
                let users: Vec<String> = self.in_order(self.type_uses.iter().filter(|(_, ts)| ts.contains(&a)).map(|(f, _)| *f)).into_iter().map(|f| self.fn_name(f)).collect();
                let _ = write!(out, "  {}", self.type_name(a));
                if let Some(inner) = self.type_contains.get(&a) {
                    let _ = write!(out, "  contains {}", self.types_in_order(inner.iter().copied()).into_iter().map(|x| self.type_name(x)).collect::<Vec<_>>().join(", "));
                }
                if users.is_empty() {
                    out.push_str("  (not used by any function)");
                } else {
                    let _ = write!(out, "  used by {}", users.join(", "));
                }
                out.push('\n');
            }
        }
        out
    }

    /// `sigra graph --dot`: the call graph for Graphviz, one cluster per module.
    pub fn graph_dot(&self) -> String {
        let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        let mut out = String::from("digraph sigra {\n  rankdir=LR;\n  node [shape=box, style=rounded, fontname=\"Helvetica\", fontsize=10];\n");
        for (mi, m) in self.prog.modules.iter().enumerate() {
            let mid = mi as ModId;
            if m.is_prelude {
                continue;
            }
            let _ = writeln!(out, "  subgraph {} {{\n    label={};", q(&format!("cluster_{}", m.name)), q(&format!("{} ({})", m.name, self.rel(m.file))));
            for &f in self.functions.iter().filter(|&&f| self.prog.func(f).module == mid) {
                let fd = self.prog.func(f);
                let label = format!("{}\\n{}", self.fn_name(f), self.effect_note(f));
                let mut attrs = vec![format!("label=\"{}\"", label.replace('"', "\\\""))];
                if matches!(fd.kind, FnKind::Extern(..)) {
                    attrs.push("shape=hexagon".into());
                } else if fd.is_test {
                    attrs.push("shape=note".into());
                } else if !self.reachable.contains(&f) {
                    attrs.push("style=\"rounded,dashed\"".into());
                }
                if self.roots.contains(&f) {
                    attrs.push("penwidth=2".into());
                }
                let _ = writeln!(out, "    {} [{}];", q(&self.fn_name(f)), attrs.join(", "));
            }
            out.push_str("  }\n");
        }
        for &from in &self.functions {
            for (to, _) in self.outgoing(from) {
                let _ = writeln!(out, "  {} -> {};", q(&self.fn_name(from)), q(&self.fn_name(to)));
            }
        }
        out.push_str("}\n");
        out
    }

    // ----- impact -------------------------------------------------------------------------------

    /// Find what NAME refers to: a function, a type, or a field or variant (which stands for its
    /// type). Exact names win; otherwise a unique name ending in `.NAME` is accepted.
    pub fn find(&self, name: &str) -> Result<&Symbol, String> {
        let candidates: Vec<&Symbol> = self.symbols.iter().filter(|s| s.target.is_some()).collect();
        let exact: Vec<&Symbol> = candidates.iter().copied().filter(|s| s.name == name).collect();
        let found = if exact.is_empty() {
            let suffix = format!(".{}", name);
            candidates.iter().copied().filter(|s| s.name.ends_with(&suffix)).collect()
        } else {
            exact
        };
        match found.len() {
            1 => Ok(found[0]),
            0 => {
                let lower = name.to_lowercase();
                let near: Vec<&str> = candidates.iter().filter(|s| s.name.to_lowercase().contains(&lower)).map(|s| s.name.as_str()).take(8).collect();
                if near.is_empty() {
                    Err(format!("no function or type named `{}` (list them with `sigra symbols`)", name))
                } else {
                    Err(format!("no function or type named `{}`; similar names: {}", name, near.join(", ")))
                }
            }
            _ => Err(format!("`{}` is ambiguous: {}", name, found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "))),
        }
    }

    /// Breadth-first distances from `start` along `next`, without `start` itself.
    fn distances(start: &[FnId], next: impl Fn(FnId) -> Vec<FnId>) -> BTreeMap<FnId, u32> {
        let mut dist: BTreeMap<FnId, u32> = BTreeMap::new();
        let mut queue: VecDeque<(FnId, u32)> = start.iter().map(|&s| (s, 0)).collect();
        let starts: BTreeSet<FnId> = start.iter().copied().collect();
        while let Some((f, d)) = queue.pop_front() {
            for n in next(f) {
                if starts.contains(&n) || dist.contains_key(&n) {
                    continue;
                }
                dist.insert(n, d + 1);
                queue.push_back((n, d + 1));
            }
        }
        dist
    }

    fn callers_of(&self, f: FnId) -> Vec<FnId> {
        self.calls.keys().filter(|(_, to)| *to == f).map(|(from, _)| *from).collect()
    }

    fn callees_of(&self, f: FnId) -> Vec<FnId> {
        self.calls.range((f, 0)..=(f, FnId::MAX)).map(|((_, to), _)| *to).collect()
    }

    fn ranked(&self, d: &BTreeMap<FnId, u32>) -> Vec<(FnId, u32)> {
        let mut v: Vec<(FnId, u32)> = d.iter().map(|(f, n)| (*f, *n)).collect();
        v.sort_by_key(|(f, n)| (*n, self.fn_order.get(f).copied().unwrap_or(usize::MAX)));
        v
    }

    fn ranked_json(&self, d: &BTreeMap<FnId, u32>) -> Json {
        Json::Arr(
            self.ranked(d)
                .into_iter()
                .map(|(f, n)| Json::obj(vec![("name", Json::str(self.fn_name(f))), ("depth", Json::Int(n as i64)), ("location", self.location(self.fn_span(f)))]))
                .collect(),
        )
    }

    /// `sigra impact`: what a change to NAME can affect.
    pub fn impact(&self, sym: &Symbol, json: bool) -> String {
        let target = sym.target.expect("find returns symbols with a target");
        let note = match (sym.kind, target) {
            ("field" | "variant", Target::Type(a)) => Some(format!("`{}` is a {} of `{}`; this is the impact of changing `{}`", sym.name, sym.kind, self.type_name(a), self.type_name(a))),
            _ => None,
        };
        match target {
            Target::Fn(f) => self.impact_fn(f, note, json),
            Target::Type(a) => self.impact_type(a, note, json),
        }
    }

    fn target_json(&self, t: Target) -> Json {
        let s = self.symbols.iter().find(|s| s.target == Some(t) && s.kind != "field" && s.kind != "variant").expect("targets have symbols");
        let (a, b) = self.lines(s.extent);
        Json::obj(vec![
            ("name", Json::str(&s.name)),
            ("kind", Json::str(s.kind)),
            ("signature", Json::str(&s.signature)),
            ("location", self.location(s.span)),
            ("lines", Json::Arr(vec![Json::Int(a as i64), Json::Int(b as i64)])),
        ])
    }

    fn files_of(&self, fns: impl Iterator<Item = FnId>, extra: &[Span]) -> Vec<String> {
        let mut files: BTreeSet<String> = fns.map(|f| self.rel(self.fn_span(f).file)).collect();
        for s in extra {
            files.insert(self.rel(s.file));
        }
        files.into_iter().collect()
    }

    fn impact_fn(&self, f: FnId, note: Option<String>, json: bool) -> String {
        let callers = Self::distances(&[f], |x| self.callers_of(x));
        let callees = Self::distances(&[f], |x| self.callees_of(x));
        let entry: Vec<String> = self.in_order(self.roots.iter().copied().filter(|r| *r == f || callers.contains_key(r))).into_iter().map(|r| self.fn_name(r)).collect();
        let types: Vec<String> = self.type_uses.get(&f).map(|ts| self.types_in_order(ts.iter().copied()).into_iter().map(|a| self.type_name(a)).collect()).unwrap_or_default();
        let files = self.files_of(std::iter::once(f).chain(callers.keys().copied()), &[]);
        let decl = self.prog.fn_decl(f);
        let src = |e: &crate::frontend::ast::Expr| self.prog.sources.text(e.span).to_string();
        let requires: Vec<String> = decl.map(|d| d.requires.iter().map(src).collect()).unwrap_or_default();
        let ensures: Vec<String> = decl.map(|d| d.ensures.iter().map(src).collect()).unwrap_or_default();
        let effects = self.prog.func(f).effects.clone();
        let tests = self.tests_among(callers.keys().copied());
        if json {
            let mut p = vec![("version", Json::Int(FORMAT_VERSION)), ("complete", Json::Bool(self.complete)), ("target", self.target_json(Target::Fn(f)))];
            if let Some(n) = note {
                p.push(("note", Json::str(n)));
            }
            p.extend(vec![
                ("effects", Json::strs(effects)),
                ("requires", Json::strs(requires)),
                ("ensures", Json::strs(ensures)),
                ("callers", self.ranked_json(&callers)),
                ("callees", self.ranked_json(&callees)),
                ("entry_points", Json::strs(entry)),
                ("tests", Json::strs(tests.clone())),
                ("types", Json::strs(types)),
                ("files", Json::strs(files)),
            ]);
            return Json::obj(p).to_pretty();
        }
        let mut out = String::new();
        let _ = writeln!(out, "{}  ({}, {})", self.prog.signature(f).replacen(&format!("fn {}", self.prog.func(f).ident), &format!("fn {}", self.fn_name(f)), 1), self.symbol_kind(Target::Fn(f)), self.short_loc(self.fn_span(f)));
        if let Some(n) = note {
            let _ = writeln!(out, "  note: {}", n);
        }
        for r in &requires {
            let _ = writeln!(out, "  requires {}", r);
        }
        for e in &ensures {
            let _ = writeln!(out, "  ensures {}", e);
        }
        self.list_text(&mut out, "called by", &callers);
        self.list_text(&mut out, "calls", &callees);
        let _ = writeln!(out, "  reached from: {}", if entry.is_empty() { "nothing (no entry point reaches it)".to_string() } else { entry.join(", ") });
        let _ = writeln!(out, "  tested by: {}", if tests.is_empty() { "no test".to_string() } else { tests.join(", ") });
        if !types.is_empty() {
            let _ = writeln!(out, "  works with types: {}", types.join(", "));
        }
        let _ = writeln!(out, "  files to recheck after a change: {}", files.join(", "));
        out
    }

    fn impact_type(&self, a: AdtId, note: Option<String>, json: bool) -> String {
        let users: Vec<FnId> = self.in_order(self.type_uses.iter().filter(|(_, ts)| ts.contains(&a)).map(|(f, _)| *f));
        let callers = Self::distances(&users, |x| self.callers_of(x));
        // types that contain this one, directly or through other types
        let mut containing: BTreeMap<AdtId, u32> = BTreeMap::new();
        let mut queue: VecDeque<(AdtId, u32)> = VecDeque::from([(a, 0)]);
        while let Some((t, d)) = queue.pop_front() {
            for (outer, inner) in &self.type_contains {
                if inner.contains(&t) && *outer != a && !containing.contains_key(outer) {
                    containing.insert(*outer, d + 1);
                    queue.push_back((*outer, d + 1));
                }
            }
        }
        let contains: Vec<String> = self.type_contains.get(&a).map(|ts| self.types_in_order(ts.iter().copied()).into_iter().map(|x| self.type_name(x)).collect()).unwrap_or_default();
        let entry: Vec<String> = self.in_order(self.roots.iter().copied().filter(|r| users.contains(r) || callers.contains_key(r))).into_iter().map(|r| self.fn_name(r)).collect();
        let tests = self.tests_among(users.iter().copied().chain(callers.keys().copied()));
        let mut extra = vec![self.type_span(a)];
        extra.extend(containing.keys().map(|t| self.type_span(*t)));
        let files = self.files_of(users.iter().copied().chain(callers.keys().copied()), &extra);
        let mut containing_v: Vec<(AdtId, u32)> = containing.into_iter().collect();
        containing_v.sort_by_key(|(t, d)| (*d, self.type_order.get(t).copied().unwrap_or(usize::MAX)));
        if json {
            let mut p = vec![("version", Json::Int(FORMAT_VERSION)), ("complete", Json::Bool(self.complete)), ("target", self.target_json(Target::Type(a)))];
            if let Some(n) = note {
                p.push(("note", Json::str(n)));
            }
            p.extend(vec![
                ("used_by", Json::Arr(users.iter().map(|&f| Json::obj(vec![("name", Json::str(self.fn_name(f))), ("location", self.location(self.fn_span(f)))])).collect())),
                ("callers", self.ranked_json(&callers)),
                ("containing_types", Json::Arr(containing_v.iter().map(|(t, d)| Json::obj(vec![("name", Json::str(self.type_name(*t))), ("depth", Json::Int(*d as i64))])).collect())),
                ("contains", Json::strs(contains)),
                ("entry_points", Json::strs(entry)),
                ("tests", Json::strs(tests.clone())),
                ("files", Json::strs(files)),
            ]);
            return Json::obj(p).to_pretty();
        }
        let mut out = String::new();
        let sym = self.symbols.iter().find(|s| s.target == Some(Target::Type(a)) && s.kind != "field" && s.kind != "variant");
        let keyword = sym.map_or("type", |s| s.kind);
        let _ = writeln!(out, "{} {}{}  ({})", keyword, self.type_name(a), sym.map_or(String::new(), |s| s.detail.clone()), self.short_loc(self.type_span(a)));
        if let Some(n) = note {
            let _ = writeln!(out, "  note: {}", n);
        }
        let _ = writeln!(out, "  used by: {}", if users.is_empty() { "no function".to_string() } else { users.iter().map(|f| self.fn_name(*f)).collect::<Vec<_>>().join(", ") });
        self.list_text(&mut out, "callers of those", &callers);
        if !containing_v.is_empty() {
            let _ = writeln!(out, "  contained in: {}", containing_v.iter().map(|(t, _)| self.type_name(*t)).collect::<Vec<_>>().join(", "));
        }
        if !contains.is_empty() {
            let _ = writeln!(out, "  contains: {}", contains.join(", "));
        }
        let _ = writeln!(out, "  reached from: {}", if entry.is_empty() { "nothing".to_string() } else { entry.join(", ") });
        let _ = writeln!(out, "  tested by: {}", if tests.is_empty() { "no test".to_string() } else { tests.join(", ") });
        let _ = writeln!(out, "  files to recheck after a change: {}", files.join(", "));
        out
    }

    /// The tests among some functions, in declaration order.
    fn tests_among(&self, fns: impl IntoIterator<Item = FnId>) -> Vec<String> {
        self.in_order(fns.into_iter().filter(|f| self.prog.func(*f).is_test)).into_iter().map(|f| self.fn_name(f)).collect()
    }

    fn symbol_kind(&self, t: Target) -> &'static str {
        self.symbols.iter().find(|s| s.target == Some(t) && s.kind != "field" && s.kind != "variant").map_or("function", |s| s.kind)
    }

    fn list_text(&self, out: &mut String, label: &str, d: &BTreeMap<FnId, u32>) {
        if d.is_empty() {
            let _ = writeln!(out, "  {}: nothing", label);
            return;
        }
        let parts: Vec<String> = self.ranked(d).into_iter().map(|(f, n)| if n == 1 { self.fn_name(f) } else { format!("{} (depth {})", self.fn_name(f), n) }).collect();
        let _ = writeln!(out, "  {}: {}", label, parts.join(", "));
    }

    // ----- index --------------------------------------------------------------------------------

    /// Content hashes of the program's source files (the prelude excluded).
    pub fn file_hashes(&self) -> Vec<(String, String)> {
        self.prog
            .modules
            .iter()
            .filter(|m| !m.is_prelude)
            .map(|m| (self.rel(m.file), format!("fnv1a64:{:016x}", crate::backend::toolchain::fnv1a(self.prog.sources.file(m.file).text.as_bytes()))))
            .collect()
    }

    /// `sigra index`: the whole model in one deterministic document.
    pub fn index_json(&self, diags: &Diags) -> Json {
        let files = Json::Arr(
            self.prog
                .modules
                .iter()
                .filter(|m| !m.is_prelude)
                .zip(self.file_hashes())
                .map(|(m, (path, hash))| {
                    Json::obj(vec![
                        ("path", Json::str(path)),
                        ("module", Json::str(&m.name)),
                        ("hash", Json::str(hash)),
                        ("lines", Json::Int(self.prog.sources.file(m.file).text.lines().count() as i64)),
                    ])
                })
                .collect(),
        );
        let (footprint, foreign) = crate::driver::footprint(self.prog);
        let mut ds: Vec<&crate::diag::Diagnostic> = diags.list.iter().collect();
        ds.sort_by_key(|d| (self.rel(d.span.file), d.span.lo, d.code));
        let diagnostics = Json::Arr(
            ds.iter()
                .map(|d| {
                    let (l, c) = self.line_col(d.span);
                    Json::obj(vec![
                        ("severity", Json::str(if d.is_error() { "error" } else { "warning" })),
                        ("code", Json::str(d.code)),
                        ("message", Json::str(&d.message)),
                        ("file", Json::str(self.rel(d.span.file))),
                        ("line", Json::Int(l as i64)),
                        ("column", Json::Int(c as i64)),
                    ])
                })
                .collect(),
        );
        Json::obj(vec![
            ("format", Json::str("sigra-index")),
            ("version", Json::Int(FORMAT_VERSION)),
            ("compiler", Json::str(crate::driver::VERSION)),
            ("entry", Json::str(self.rel(self.entry_file))),
            ("complete", Json::Bool(self.complete)),
            ("files", files),
            ("modules", self.modules_json()),
            ("symbols", Json::Arr(self.symbols.iter().map(|s| self.symbol_json(s)).collect())),
            ("functions", self.functions_json()),
            ("types", self.types_json()),
            ("calls", self.calls_json()),
            ("type_uses", self.type_uses_json()),
            ("type_contains", self.type_contains_json()),
            (
                "effects",
                Json::obj(vec![
                    ("footprint", Json::strs(footprint.iter().cloned())),
                    ("trusted_foreign_functions", Json::strs(foreign.iter().map(|f| self.fn_name(*f)))),
                ]),
            ),
            ("diagnostics", diagnostics),
        ])
    }
}
