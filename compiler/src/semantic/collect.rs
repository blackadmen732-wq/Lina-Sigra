// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Loading modules and collecting their items.
//!
//! 1. Load the prelude, the entry file and every file it imports (`import a.b` loads `a/b.sg`
//!    next to the importing file), rejecting import cycles.
//! 2. Declare every item in its module's scope.
//! 3. Resolve item signatures: struct fields, enum variants, function signatures, impl blocks,
//!    extern declarations; evaluate constants.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::diag::{Diagnostic, Diags, Span};
use crate::frontend::ast::{self, ExprKind, ItemKind, ParamMode, TypeExpr};
use crate::frontend::parser::parse_module;
use crate::semantic::builtins;
use crate::semantic::types::*;

pub const PRELUDE_SOURCE: &str = include_str!("../../../stdlib/prelude.sg");

/// The modules of the standard library, imported as `import std.NAME`.
pub const STD_MODULES: &[(&str, &str)] = &[
    ("time", include_str!("../../../stdlib/std/time.sg")),
    ("math", include_str!("../../../stdlib/std/math.sg")),
    ("path", include_str!("../../../stdlib/std/path.sg")),
    ("crypto", include_str!("../../../stdlib/std/crypto.sg")),
    ("json", include_str!("../../../stdlib/std/json.sg")),
    ("ui", include_str!("../../../stdlib/std/ui.sg")),
    ("http", include_str!("../../../stdlib/std/http.sg")),
];

const BUILTIN_TYPES: &[&str] = &["Int", "Float", "Bool", "String", "List", "Map", "Set", "Ptr", "Int8", "Int16", "Int32", "Int64", "UInt8", "UInt16", "UInt32", "UInt64", "Float32", "Float64"];

pub struct Source {
    pub path: String,
    pub text: String,
}

/// Where module sources come from: the file system, or (for tests and tools) memory.
pub trait SourceLoader {
    fn load(&mut self, path: &Path) -> Result<String, String>;
}

pub struct FsLoader;

impl SourceLoader for FsLoader {
    fn load(&mut self, path: &Path) -> Result<String, String> {
        std::fs::read_to_string(path).map_err(|e| e.to_string())
    }
}

/// An in-memory set of files, keyed by path.
pub struct MemLoader(pub HashMap<PathBuf, String>);

impl SourceLoader for MemLoader {
    fn load(&mut self, path: &Path) -> Result<String, String> {
        self.0.get(path).cloned().ok_or_else(|| "no such file".to_string())
    }
}

pub struct Collector<'a> {
    pub prog: Program,
    pub diags: &'a mut Diags,
    loader: &'a mut dyn SourceLoader,
    next_id: u32,
    by_path: HashMap<PathBuf, ModId>,
    /// The function of each `test` item, by (module, item index).
    test_ids: HashMap<(ModId, usize), FnId>,
    /// Whether the entry file must have `main` (or tests). False for a file opened in an editor,
    /// which may be a module.
    pub require_main: bool,
    /// Imports of dependencies (`[dependencies]` in sigra.toml).
    packages: Option<crate::packages::Resolver>,
}

fn suggest<'s>(name: &str, candidates: impl Iterator<Item = &'s str>) -> Option<String> {
    let mut best: Option<(usize, &str)> = None;
    for c in candidates {
        // a known name that the written one extends or abbreviates (`lenght` -> `len`)
        if c.len() >= 3 && name.len() > c.len() && name.starts_with(c) && best.map_or(true, |(bd, _)| bd > 1) {
            best = Some((1, c));
            continue;
        }
        let d = edit_distance(name, c);
        let limit = (name.len().max(c.len()) / 3).max(1);
        if d <= limit && best.map_or(true, |(bd, _)| d < bd) {
            best = Some((d, c));
        }
    }
    best.map(|(_, c)| c.to_string())
}

/// The number of single-letter insertions, deletions, substitutions and swaps of two adjacent
/// letters that turn `a` into `b`, ignoring ASCII case (`mian` is one edit from `main`).
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let same = |x: char, y: char| x.eq_ignore_ascii_case(&y);
    // d[i][j]: the distance between the first i letters of a and the first j of b
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=b.len() {
        d[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = if same(a[i - 1], b[j - 1]) { 0 } else { 1 };
            let mut v = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && same(a[i - 1], b[j - 2]) && same(a[i - 2], b[j - 1]) {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[a.len()][b.len()]
}

pub fn suggest_name<'s>(name: &str, candidates: impl Iterator<Item = &'s str>) -> Option<String> {
    suggest(name, candidates)
}

impl<'a> Collector<'a> {
    pub fn new(diags: &'a mut Diags, loader: &'a mut dyn SourceLoader) -> Collector<'a> {
        let prog = Program {
            sources: Default::default(),
            modules: Vec::new(),
            adts: Vec::new(),
            fns: Vec::new(),
            consts: Vec::new(),
            methods: HashMap::new(),
            builtin_methods: HashMap::new(),
            builtin_fns: HashMap::new(),
            prelude: 0,
            entry: 0,
            option: 0,
            result: 0,
            main: None,
            bodies: HashMap::new(),
        };
        Collector { prog, diags, loader, next_id: 0, by_path: HashMap::new(), test_ids: HashMap::new(), require_main: true, packages: None }
    }

    fn err(&mut self, d: Diagnostic) {
        self.diags.push(d);
    }

    /// Load everything reachable from `entry`. Returns `None` if the entry file cannot be read.
    pub fn load(&mut self, entry: &Path) -> Result<(), String> {
        // the prelude is module 0
        let file = self.prog.sources.add("<prelude>", PRELUDE_SOURCE);
        let (ast, d) = parse_module(PRELUDE_SOURCE, file, &mut self.next_id);
        for x in d {
            self.err(x);
        }
        self.prog.modules.push(ModuleInfo { name: "prelude".into(), path: "<prelude>".into(), file, ast, items: HashMap::new(), is_prelude: true, is_std: false });

        let text = self.loader.load(entry).map_err(|e| format!("cannot read {}: {}", entry.display(), e))?;
        let name = entry.file_stem().and_then(|s| s.to_str()).unwrap_or("main").to_string();
        self.packages = Some(crate::packages::Resolver::new(entry));
        let mut stack = Vec::new();
        let id = self.load_module(entry.to_path_buf(), name, Some(text), &mut stack, None);
        self.prog.entry = id.unwrap_or(0);
        Ok(())
    }

    fn load_module(&mut self, path: PathBuf, name: String, text: Option<String>, stack: &mut Vec<PathBuf>, from: Option<Span>) -> Option<ModId> {
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if let Some(pos) = stack.iter().position(|p| *p == key) {
            let cycle: Vec<String> = stack[pos..].iter().chain(std::iter::once(&key)).map(|p| p.file_name().unwrap_or_default().to_string_lossy().to_string()).collect();
            if let Some(span) = from {
                self.err(Diagnostic::error("E0309", span, format!("import cycle: {}", cycle.join(" -> "))).help("move the shared items into a module that both can import"));
            }
            return None;
        }
        if let Some(id) = self.by_path.get(&key) {
            return Some(*id);
        }
        let text = match text {
            Some(t) => t,
            None => match self.loader.load(&path) {
                Ok(t) => t,
                Err(e) => {
                    if let Some(span) = from {
                        self.err(Diagnostic::error("E0308", span, format!("module not found: cannot read `{}` ({})", path.display(), e)).help("`import a.b` loads `a/b.sg` from the directory of the importing file"));
                    }
                    return None;
                }
            },
        };
        let file = self.prog.sources.add(path.display().to_string(), text.clone());
        let (ast, d) = parse_module(&text, file, &mut self.next_id);
        for x in d {
            self.err(x);
        }
        let id = self.prog.modules.len() as ModId;
        self.by_path.insert(key.clone(), id);
        let imports: Vec<(usize, ast::ImportDecl, Span)> = ast
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| match &it.kind {
                ItemKind::Import(im) => Some((i, im.clone(), it.span)),
                _ => None,
            })
            .collect();
        let is_std = path.starts_with("<std>");
        self.prog.modules.push(ModuleInfo { name, path: path.display().to_string(), file, ast, items: HashMap::new(), is_prelude: false, is_std });
        stack.push(key);
        let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        for (_, im, span) in imports {
            let child_name = im.path.last().unwrap().name.clone();
            let local = im.local_name().clone();
            // `import std.NAME` is the standard library, compiled into the compiler
            let (p, text) = if im.path[0].name == "std" && im.path.len() > 1 {
                let name = im.path[1..].iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(".");
                match STD_MODULES.iter().find(|(n, _)| *n == name) {
                    Some((n, src)) => (PathBuf::from(format!("<std>/{}.sg", n)), Some(src.to_string())),
                    None => {
                        let all: Vec<String> = STD_MODULES.iter().map(|(n, _)| format!("std.{}", n)).collect();
                        self.err(Diagnostic::error("E0308", span, format!("the standard library has no module `std.{}`", name)).help(format!("its modules: {}", all.join(", "))));
                        continue;
                    }
                }
            } else {
                let mut p = dir.clone();
                for seg in &im.path {
                    p.push(&seg.name);
                }
                p.set_extension("sg");
                // `import NAME...` where NAME is a dependency of this file's project
                let segs: Vec<String> = im.path.iter().map(|s| s.name.clone()).collect();
                let dep = match (&mut self.packages, is_std) {
                    (Some(r), false) => r.resolve(&dir, &segs),
                    _ => Ok(None),
                };
                match dep {
                    Ok(Some(d)) => {
                        // the module the import would load without the dependency
                        if p.is_file() {
                            self.err(
                                Diagnostic::error("E0308", span, format!("`{}` is both a dependency in sigra.toml and a module next to this file", segs[0]))
                                    .help("rename the module, or the dependency in sigra.toml"),
                            );
                            continue;
                        }
                        (d, None)
                    }
                    Ok(None) => (p, None),
                    Err(e) => {
                        self.err(Diagnostic::error("E0308", span, e));
                        continue;
                    }
                }
            };
            if let Some(child) = self.load_module(p, child_name, text, stack, Some(span)) {
                if child == id {
                    continue;
                }
                let items = &mut self.prog.modules[id as usize].items;
                if items.contains_key(&local.name) {
                    self.err(Diagnostic::error("E0303", local.span, format!("`{}` is imported or defined twice", local.name)));
                } else {
                    items.insert(local.name.clone(), ItemRef::Module(child));
                }
            }
        }
        stack.pop();
        Some(id)
    }

    // ----- pass 1: declare items -----------------------------------------------------------

    pub fn declare(&mut self) {
        for m in 0..self.prog.modules.len() as ModId {
            let items = self.prog.modules[m as usize].ast.items.clone();
            let mut test_names: HashSet<String> = HashSet::new();
            for (i, item) in items.iter().enumerate() {
                match &item.kind {
                    ItemKind::Test(f) => {
                        let meta = f.test.as_ref().expect("test items carry their name");
                        if !test_names.insert(meta.name.clone()) {
                            self.err(Diagnostic::error("E0303", meta.name_span, format!("there is already a test named {:?} in this module", meta.name)).help("give every test a name that says what it checks"));
                            continue;
                        }
                        let id = self.push_fn_placeholder(m, &f.name, false, f.span, FnKind::User(DeclRef { module: m, item: i, sub: None }), None);
                        let def = &mut self.prog.fns[id as usize];
                        def.is_test = true;
                        def.name = format!("test {:?}", meta.name);
                        self.test_ids.insert((m, i), id);
                    }
                    ItemKind::Fn(f) => {
                        let id = self.push_fn_placeholder(m, &f.name, item.is_pub, f.span, FnKind::User(DeclRef { module: m, item: i, sub: None }), None);
                        self.define(m, &f.name, ItemRef::Fn(id));
                    }
                    ItemKind::Struct(s) => {
                        let id = self.push_adt(m, &s.name, item.is_pub, AdtKind::Struct(Vec::new()));
                        self.prog.adts[id as usize].c_layout = s.c_layout;
                        self.prog.adts[id as usize].opaque = s.opaque;
                        self.define(m, &s.name, ItemRef::Adt(id));
                    }
                    ItemKind::Enum(e) => {
                        let id = self.push_adt(m, &e.name, item.is_pub, AdtKind::Enum(Vec::new()));
                        self.define(m, &e.name, ItemRef::Adt(id));
                    }
                    ItemKind::Const(c) => {
                        self.prog.consts.push(ConstDef { name: c.name.name.clone(), module: m, ty: Ty::Error, value: None, is_pub: item.is_pub, span: c.name.span, item: i });
                        let id = self.prog.consts.len() as ConstId - 1;
                        self.define(m, &c.name, ItemRef::Const(id));
                    }
                    ItemKind::Extern(ex) => {
                        for (j, f) in ex.fns.iter().enumerate() {
                            let id = self.push_fn_placeholder(m, &f.name, f.is_pub, f.span, FnKind::Extern(DeclRef { module: m, item: i, sub: Some(j) }, f.name.name.clone()), None);
                            self.define(m, &f.name, ItemRef::Fn(id));
                        }
                    }
                    ItemKind::Import(_) | ItemKind::Impl(_) => {}
                }
            }
        }
        let prelude = &self.prog.modules[0].items;
        self.prog.option = match prelude.get("Option") {
            Some(ItemRef::Adt(a)) => *a,
            _ => 0,
        };
        self.prog.result = match prelude.get("Result") {
            Some(ItemRef::Adt(a)) => *a,
            _ => 0,
        };
    }

    fn push_fn_placeholder(&mut self, m: ModId, name: &ast::Ident, is_pub: bool, span: Span, kind: FnKind, owner: Option<Owner>) -> FnId {
        let modname = &self.prog.modules[m as usize];
        let display = if modname.is_prelude || m == self.prog.entry { name.name.clone() } else { format!("{}.{}", modname.name, name.name) };
        self.prog.fns.push(FnDef {
            ident: name.name.clone(),
            name: display,
            module: m,
            owner,
            generics: Vec::new(),
            impl_generics: 0,
            params: Vec::new(),
            self_mode: None,
            ret: Ty::Unit,
            effects: Vec::new(),
            is_pub,
            span,
            kind,
            is_test: false,
        });
        self.prog.fns.len() as FnId - 1
    }

    fn push_adt(&mut self, m: ModId, name: &ast::Ident, is_pub: bool, kind: AdtKind) -> AdtId {
        self.prog.adts.push(AdtDef { name: name.name.clone(), module: m, generics: Vec::new(), kind, is_pub, span: name.span, c_layout: false, opaque: false });
        self.prog.adts.len() as AdtId - 1
    }

    fn define(&mut self, m: ModId, name: &ast::Ident, r: ItemRef) {
        if BUILTIN_TYPES.contains(&name.name.as_str()) || (m != 0 && (name.name == "Option" || name.name == "Result")) {
            self.err(Diagnostic::error("E0303", name.span, format!("`{}` is a built-in type and cannot be redefined", name.name)));
            return;
        }
        let items = &mut self.prog.modules[m as usize].items;
        if items.contains_key(&name.name) {
            self.err(Diagnostic::error("E0303", name.span, format!("`{}` is defined more than once in this module", name.name)).label("second definition"));
            return;
        }
        items.insert(name.name.clone(), r);
    }

    // ----- pass 2: signatures --------------------------------------------------------------

    pub fn resolve_signatures(&mut self) {
        builtins::register(&mut self.prog);
        // Type parameters first, so that types can refer to each other, and to themselves, in any
        // order.
        for m in 0..self.prog.modules.len() as ModId {
            let items = self.prog.modules[m as usize].ast.items.clone();
            for item in &items {
                let (name, gs) = match &item.kind {
                    ItemKind::Struct(s) => (&s.name, &s.generics),
                    ItemKind::Enum(e) => (&e.name, &e.generics),
                    _ => continue,
                };
                if let Some(ItemRef::Adt(id)) = self.prog.modules[m as usize].items.get(&name.name).copied() {
                    if self.prog.adts[id as usize].span == name.span {
                        let generics = self.resolve_generics(m, gs, &[]);
                        self.prog.adts[id as usize].generics = generics;
                    }
                }
            }
        }
        for m in 0..self.prog.modules.len() as ModId {
            let items = self.prog.modules[m as usize].ast.items.clone();
            for (i, item) in items.iter().enumerate() {
                match &item.kind {
                    ItemKind::Struct(s) => self.resolve_struct(m, s),
                    ItemKind::Enum(e) => self.resolve_enum(m, e),
                    _ => {}
                }
                let _ = i;
            }
        }
        for m in 0..self.prog.modules.len() as ModId {
            let items = self.prog.modules[m as usize].ast.items.clone();
            for (i, item) in items.iter().enumerate() {
                match &item.kind {
                    ItemKind::Fn(f) => {
                        if let Some(ItemRef::Fn(id)) = self.prog.modules[m as usize].items.get(&f.name.name).copied() {
                            if matches!(self.prog.fns[id as usize].kind, FnKind::User(r) if r.item == i) {
                                self.resolve_fn(id, m, f, &[], None, None);
                            }
                        }
                    }
                    ItemKind::Extern(ex) => {
                        for f in &ex.fns {
                            if let Some(ItemRef::Fn(id)) = self.prog.modules[m as usize].items.get(&f.name.name).copied() {
                                if matches!(self.prog.fns[id as usize].kind, FnKind::Extern(..)) {
                                    self.resolve_fn(id, m, f, &[], None, None);
                                    self.check_extern_signature(id, f);
                                }
                            }
                        }
                    }
                    ItemKind::Impl(im) => self.resolve_impl(m, i, im),
                    ItemKind::Test(f) => {
                        if let Some(&id) = self.test_ids.get(&(m, i)) {
                            self.resolve_fn(id, m, f, &[], None, None);
                        }
                    }
                    _ => {}
                }
            }
        }
        for c in 0..self.prog.consts.len() {
            let mut visiting = HashSet::new();
            self.eval_const(c as ConstId, &mut visiting);
        }
        self.check_c_structs();
        self.check_main();
    }

    fn resolve_generics(&mut self, m: ModId, gs: &[ast::GenericParam], outer: &[GenericDef]) -> Vec<GenericDef> {
        let mut out: Vec<GenericDef> = outer.to_vec();
        for gp in gs {
            if out.iter().any(|g| g.name == gp.name.name) {
                self.err(Diagnostic::error("E0303", gp.name.span, format!("generic parameter `{}` is declared twice", gp.name.name)));
            }
            let mut bounds = Bounds::default();
            for b in &gp.bounds {
                match Bounds::from_name(&b.name) {
                    Some(x) => bounds = bounds.union(x),
                    None => {
                        let mut d = Diagnostic::error("E0302", b.span, format!("unknown bound `{}`", b.name)).help("the bounds in Sigra 0.3 are Copy, Clone, Eq, Ord and Show");
                        // Rust's trait names for the same bounds
                        let same = match b.name.as_str() {
                            "PartialOrd" => Some("Ord"),
                            "PartialEq" => Some("Eq"),
                            "Debug" | "Display" | "ToString" => Some("Show"),
                            _ => None,
                        };
                        if let Some(s) = same {
                            d = d.fix(b.span, s, format!("use `{}`", s));
                        }
                        self.err(d);
                    }
                }
            }
            out.push(GenericDef { name: gp.name.name.clone(), bounds });
        }
        let _ = m;
        out
    }

    fn resolve_struct(&mut self, m: ModId, s: &ast::StructDecl) {
        let Some(ItemRef::Adt(id)) = self.prog.modules[m as usize].items.get(&s.name.name).copied() else { return };
        if self.prog.adts[id as usize].span != s.name.span {
            return;
        }
        let generics = self.prog.adts[id as usize].generics.clone();
        let mut fields: Vec<FieldDef> = Vec::new();
        for f in &s.fields {
            if fields.iter().any(|x| x.name == f.name.name) {
                self.err(Diagnostic::error("E0303", f.name.span, format!("field `{}` is declared twice", f.name.name)));
                continue;
            }
            let ty = self.resolve_type(&f.ty, m, &generics, None);
            if s.c_layout && !self.c_value(&ty) {
                self.err(
                    Diagnostic::error("E0401", f.ty.span(), format!("a field of a C struct cannot be `{}`", self.prog.display(&ty, &generics)))
                        .note("a struct in an `extern \"C\"` block has C's layout, so its fields are numbers, `Bool`, raw pointers, C function pointers or other C structs"),
                );
            }
            fields.push(FieldDef { name: f.name.name.clone(), ty, is_pub: f.is_pub, span: f.name.span });
        }
        if s.c_layout && !s.generics.is_empty() {
            self.err(Diagnostic::error("E0401", s.name.span, "a C struct cannot be generic"));
        }
        self.prog.adts[id as usize].kind = AdtKind::Struct(fields);
    }

    fn c_value(&self, t: &Ty) -> bool {
        is_c_value(&self.prog, t)
    }

    /// A C struct may not contain itself: C would need infinite memory, and Sigra's boxing of
    /// recursive fields would change the layout.
    fn check_c_structs(&mut self) {
        for id in 0..self.prog.adts.len() as AdtId {
            if !self.prog.adts[id as usize].c_layout {
                continue;
            }
            let mut stack = vec![id];
            let mut seen = HashSet::new();
            let mut cyclic = false;
            while let Some(a) = stack.pop() {
                for f in self.prog.adts[a as usize].fields() {
                    if let Ty::Adt(b, _) = &f.ty {
                        if *b == id {
                            cyclic = true;
                        } else if self.prog.adts[*b as usize].c_layout && seen.insert(*b) {
                            stack.push(*b);
                        }
                    }
                }
            }
            if cyclic {
                let (name, span) = (self.prog.adts[id as usize].name.clone(), self.prog.adts[id as usize].span);
                self.err(Diagnostic::error("E0401", span, format!("the C struct `{}` contains itself", name)).help("C structs hold their fields by value; a pointer field needs the raw pointers of a later Bridge step"));
            }
        }
    }

    fn resolve_enum(&mut self, m: ModId, e: &ast::EnumDecl) {
        let Some(ItemRef::Adt(id)) = self.prog.modules[m as usize].items.get(&e.name.name).copied() else { return };
        if self.prog.adts[id as usize].span != e.name.span {
            return;
        }
        let generics = self.prog.adts[id as usize].generics.clone();
        let mut variants: Vec<VariantDef> = Vec::new();
        for v in &e.variants {
            if variants.iter().any(|x| x.name == v.name.name) {
                self.err(Diagnostic::error("E0303", v.name.span, format!("variant `{}` is declared twice", v.name.name)));
                continue;
            }
            let fields = v.fields.iter().map(|t| self.resolve_type(t, m, &generics, None)).collect();
            variants.push(VariantDef { name: v.name.name.clone(), fields, span: v.name.span });
        }
        if variants.is_empty() {
            self.err(Diagnostic::error("E0201", e.name.span, format!("enum `{}` has no variants", e.name.name)).help("an enum needs at least one variant"));
        }
        self.prog.adts[id as usize].kind = AdtKind::Enum(variants);
    }

    fn resolve_fn(&mut self, id: FnId, m: ModId, f: &ast::FnDecl, outer: &[GenericDef], self_ty: Option<&Ty>, owner: Option<Owner>) {
        let generics = self.resolve_generics(m, &f.generics, outer);
        let mut params = Vec::new();
        let mut self_mode = None;
        for (i, p) in f.params.iter().enumerate() {
            match &p.ty {
                None => {
                    if i != 0 || self_ty.is_none() {
                        self.err(Diagnostic::error("E0313", p.name.span, "`self` is only allowed as the first parameter of a method in an `impl` block"));
                        continue;
                    }
                    self_mode = Some(p.mode);
                }
                Some(te) => {
                    if params.iter().any(|x: &ParamDef| x.name == p.name.name) {
                        self.err(Diagnostic::error("E0303", p.name.span, format!("parameter `{}` is declared twice", p.name.name)));
                    }
                    let ty = self.resolve_type(te, m, &generics, self_ty);
                    params.push(ParamDef { name: p.name.name.clone(), mode: p.mode, ty, span: p.span });
                }
            }
        }
        let ret = match &f.ret {
            Some(te) => self.resolve_type(te, m, &generics, self_ty),
            None => Ty::Unit,
        };
        let mut effects = Vec::new();
        for e in &f.effects {
            let name = e.name();
            if !KNOWN_EFFECTS.contains(&name.as_str()) {
                let mut d = Diagnostic::error("E0602", e.span, format!("unknown effect `{}`", name));
                if let Some(s) = suggest(&name, KNOWN_EFFECTS.iter().copied()) {
                    d = d.help(format!("did you mean `{}`?", s)).fix(e.span, s, "use the known effect");
                } else {
                    d = d.help(format!("known effects: {}", KNOWN_EFFECTS.join(", ")));
                }
                self.err(d);
                continue;
            }
            if effects.contains(&name) {
                self.err(Diagnostic::error("E0303", e.span, format!("effect `{}` is listed twice", name)).label("listed again here").help("remove the repeated name from the `uses` clause"));
                continue;
            }
            effects.push(name);
        }
        let fd = &mut self.prog.fns[id as usize];
        fd.impl_generics = outer.len();
        fd.generics = generics;
        fd.params = params;
        fd.self_mode = self_mode;
        fd.ret = ret;
        fd.effects = effects;
        if owner.is_some() {
            fd.owner = owner;
        }
    }

    fn check_extern_signature(&mut self, id: FnId, f: &ast::FnDecl) {
        let fd = self.prog.fns[id as usize].clone();
        let scalar = |t: &Ty| matches!(t, Ty::Int | Ty::Float | Ty::Prim(_) | Ty::Bool | Ty::Error);
        let pointer = |t: &Ty| matches!(t, Ty::Ptr(_) | Ty::CFn(..));
        // `Option<extern "C" fn(...)>`: a function pointer that may be null (`None`)
        let option = self.prog.option;
        let optional_fn = |t: &Ty| matches!(t, Ty::Adt(o, a) if *o == option && matches!(a.as_slice(), [Ty::CFn(..)]));
        for (p, ap) in fd.params.iter().zip(f.params.iter()) {
            // numbers, Bool, pointers and C structs by value (a `mut` C struct as a pointer); a
            // String as a C string; a list of numbers as a pointer and a length, writable when `mut`
            let ok = match (&p.ty, p.mode) {
                (t, ParamMode::Borrow) if scalar(t) || *t == Ty::Str || pointer(t) || optional_fn(t) => true,
                // a `mut` number or pointer: C gets a pointer to the variable (an out-parameter)
                (t, ParamMode::Mut) if scalar(t) || pointer(t) => true,
                (Ty::Adt(..), ParamMode::Borrow | ParamMode::Mut) => self.c_value(&p.ty),
                (Ty::List(el), ParamMode::Borrow | ParamMode::Mut) => matches!(**el, Ty::Int | Ty::Float | Ty::Prim(_) | Ty::Error),
                _ => false,
            };
            if !ok {
                self.err(
                    Diagnostic::error("E0401", ap.span, format!("a foreign function cannot take `{}` here", self.prog.display(&p.ty, &fd.generics)))
                        .note("Sigra Bridge passes numbers, `Bool`, pointers, C function pointers and structs declared in an `extern \"C\"` block by value (a `mut` struct as a pointer C may write through), a `String` as a C string (`const char *`), and a `List` of numbers as a pointer and a length (`mut` lets C change the elements)"),
                );
            }
        }
        let ret_ok = scalar(&fd.ret)
            || fd.ret == Ty::Unit
            || fd.ret == Ty::Str
            || pointer(&fd.ret)
            || optional_fn(&fd.ret)
            || fd.ret == Ty::Adt(self.prog.option, vec![Ty::Str])
            || (matches!(fd.ret, Ty::Adt(..)) && self.c_value(&fd.ret));
        if !ret_ok {
            let span = f.ret.as_ref().map(|t| t.span()).unwrap_or(f.span);
            self.err(Diagnostic::error(
                "E0401",
                span,
                "foreign functions may return a number, `Bool`, a pointer, a C struct, a `String` (a copy of a C string), an `Option<String>` (`None` for a null pointer), an `Option<extern \"C\" fn(...)>` or nothing",
            ));
        }
        if !fd.generics.is_empty() {
            self.err(Diagnostic::error("E0401", f.name.span, "foreign functions cannot be generic"));
        }
    }

    fn resolve_impl(&mut self, m: ModId, item: usize, im: &ast::ImplDecl) {
        let TypeExpr::Path { path, args, span } = &im.target else {
            self.err(Diagnostic::error("E0302", im.target.span(), "an impl block must name a struct or enum"));
            return;
        };
        // the prelude adds methods written in Sigra to `List<T>` and `String`
        if self.prog.modules[m as usize].is_prelude && path.len() == 1 && matches!(path[0].name.as_str(), "List" | "String" | "Int" | "Float" | "Set" | "Map") {
            let impl_generics = self.resolve_generics(m, &im.generics, &[]);
            let (bt, self_ty, want) = match path[0].name.as_str() {
                "List" => (BuiltinTy::List, Ty::list(Ty::Param(0)), 1),
                "Set" => (BuiltinTy::Set, Ty::set(Ty::Param(0)), 1),
                "Map" => (BuiltinTy::Map, Ty::map(Ty::Param(0), Ty::Param(1)), 2),
                "Int" => (BuiltinTy::Int, Ty::Int, 0),
                "Float" => (BuiltinTy::Float, Ty::Float, 0),
                _ => (BuiltinTy::Str, Ty::Str, 0),
            };
            if impl_generics.len() != want || args.len() != want {
                self.err(Diagnostic::error("E0310", *span, "an impl block must cover the type with all its generic parameters"));
                return;
            }
            for (j, f) in im.methods.iter().enumerate() {
                let id = self.push_fn_placeholder(m, &f.name, f.is_pub, f.span, FnKind::User(DeclRef { module: m, item, sub: Some(j) }), Some(Owner::Builtin(bt)));
                self.prog.fns[id as usize].name = format!("{}.{}", path[0].name, f.name.name);
                self.resolve_fn(id, m, f, &impl_generics, Some(&self_ty), Some(Owner::Builtin(bt)));
                let key = (bt, f.name.name.clone());
                if self.prog.builtin_methods.contains_key(&key) {
                    self.err(Diagnostic::error("E0303", f.name.span, format!("`{}` already has a method named `{}`", path[0].name, f.name.name)));
                    continue;
                }
                self.prog.builtin_methods.insert(key, id);
            }
            return;
        }
        let target = if path.len() == 1 { self.prog.modules[m as usize].items.get(&path[0].name).copied() } else { None };
        let adt_id = match target {
            Some(ItemRef::Adt(id)) => id,
            _ => {
                let msg = if BUILTIN_TYPES.contains(&path[0].name.as_str()) || path.len() > 1 {
                    "methods can only be added to structs and enums defined in the same module".to_string()
                } else {
                    format!("unknown type `{}`", path.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join("."))
                };
                self.err(Diagnostic::error("E0302", *span, msg));
                return;
            }
        };
        let impl_generics = self.resolve_generics(m, &im.generics, &[]);
        let adt_generics = self.prog.adts[adt_id as usize].generics.len();
        let args_ok = args.len() == impl_generics.len()
            && args.iter().enumerate().all(|(i, a)| matches!(a, TypeExpr::Path { path, args, .. } if args.is_empty() && path.len() == 1 && path[0].name == impl_generics[i].name));
        if adt_generics != impl_generics.len() || !args_ok {
            let name = &self.prog.adts[adt_id as usize].name;
            let params: Vec<String> = self.prog.adts[adt_id as usize].generics.iter().map(|g| g.name.clone()).collect();
            let expected = if params.is_empty() { format!("impl {}", name) } else { format!("impl<{0}> {1}<{0}>", params.join(", "), name) };
            self.err(Diagnostic::error("E0310", *span, "an impl block must cover the type with all its generic parameters").help(format!("write `{}`", expected)));
            return;
        }
        // Bounds declared on the type apply inside its impl blocks too.
        let mut impl_generics = impl_generics;
        for (i, g) in impl_generics.iter_mut().enumerate() {
            g.bounds = g.bounds.union(self.prog.adts[adt_id as usize].generics[i].bounds);
        }
        let self_ty = Ty::Adt(adt_id, (0..adt_generics as u32).map(Ty::Param).collect());
        for (j, f) in im.methods.iter().enumerate() {
            let id = self.push_fn_placeholder(m, &f.name, f.is_pub, f.span, FnKind::User(DeclRef { module: m, item, sub: Some(j) }), Some(Owner::Adt(adt_id)));
            let adt_name = self.prog.adts[adt_id as usize].name.clone();
            self.prog.fns[id as usize].name = format!("{}.{}", adt_name, f.name.name);
            self.resolve_fn(id, m, f, &impl_generics, Some(&self_ty), Some(Owner::Adt(adt_id)));
            let key = (adt_id, f.name.name.clone());
            if self.prog.methods.contains_key(&key) {
                self.err(Diagnostic::error("E0303", f.name.span, format!("`{}` already has a method named `{}`", adt_name, f.name.name)));
                continue;
            }
            self.prog.methods.insert(key, id);
        }
    }

    /// Resolve a type written in the source.
    pub fn resolve_type(&mut self, te: &TypeExpr, m: ModId, generics: &[GenericDef], self_ty: Option<&Ty>) -> Ty {
        resolve_type(&self.prog, &mut *self.diags, te, m, generics, self_ty)
    }

    // ----- constants -----------------------------------------------------------------------

    fn eval_const(&mut self, id: ConstId, visiting: &mut HashSet<ConstId>) -> Option<ConstValue> {
        if let Some(v) = &self.prog.consts[id as usize].value {
            return Some(v.clone());
        }
        if !visiting.insert(id) {
            let span = self.prog.consts[id as usize].span;
            self.err(Diagnostic::error("E0416", span, "constant refers to itself"));
            return None;
        }
        let c = self.prog.consts[id as usize].clone();
        let ItemKind::Const(decl) = &self.prog.modules[c.module as usize].ast.items[c.item].kind.clone() else { return None };
        // the declared type comes first: literals in the value take it (`const MASK: UInt8 = 0xF0`)
        let declared = decl.ty.as_ref().map(|te| self.resolve_type(te, c.module, &[], None));
        let value = self.const_expr(&decl.value, c.module, visiting, declared.as_ref());
        visiting.remove(&id);
        let (value, vty) = value?;
        let ty = match declared {
            Some(t) => {
                if t != vty && !t.is_error() {
                    let d = Diagnostic::error("E0401", decl.value.span, format!("mismatched types: the constant is declared `{}` but its value is `{}`", self.prog.display(&t, &[]), self.prog.display(&vty, &[])));
                    self.err(d);
                    return None;
                }
                t
            }
            None => vty,
        };
        let cd = &mut self.prog.consts[id as usize];
        cd.ty = ty;
        cd.value = Some(value.clone());
        Some(value)
    }

    /// The value and type of a constant named in another constant's value.
    fn const_ref(&mut self, c: ConstId, visiting: &mut HashSet<ConstId>) -> Option<(ConstValue, Ty)> {
        let v = self.eval_const(c, visiting)?;
        Some((v, self.prog.consts[c as usize].ty.clone()))
    }

    /// Evaluate a constant expression. Constants are typed like the code: a number literal takes
    /// the sized type it is expected to have, both operands of an operator have the same type,
    /// and every result must fit in its type.
    fn const_expr(&mut self, e: &ast::Expr, m: ModId, visiting: &mut HashSet<ConstId>, hint: Option<&Ty>) -> Option<(ConstValue, Ty)> {
        use ConstValue as V;
        let bad = |s: &mut Self, msg: &str| {
            s.err(Diagnostic::error("E0416", e.span, msg.to_string()).help("constants are built from literals, operators and other constants"));
            None
        };
        let overflow = |s: &mut Self, t: &Ty| {
            let name = s.prog.display(t, &[]);
            s.err(Diagnostic::error("E0415", e.span, format!("constant expression overflows `{}` or divides by zero", name)));
            None
        };
        match &e.kind {
            ExprKind::Int(v) => {
                let t = match hint {
                    Some(Ty::Prim(p)) if !p.is_float() => Ty::Prim(*p),
                    _ => Ty::Int,
                };
                let (lo, hi) = int_range(&t).expect("an integer type");
                if *v < lo || *v > hi {
                    let msg = match &t {
                        Ty::Prim(p) => format!("{} does not fit in `{}`, whose values go from {} to {}", v, p.name(), lo, hi),
                        _ => "integer literal does not fit in `Int` (64-bit)".to_string(),
                    };
                    self.err(Diagnostic::error("E0415", e.span, msg));
                    return None;
                }
                // a UInt64 above Int's range is kept as its two's-complement bits
                Some((V::Int(*v as i64), t))
            }
            ExprKind::Float(f) => {
                if hint == Some(&Ty::Prim(Prim::F32)) {
                    let r = *f as f32;
                    if f.is_finite() && r.is_infinite() {
                        self.err(Diagnostic::error("E0415", e.span, format!("{:e} does not fit in `Float32`, whose largest value is about 3.4e38", f)));
                        return None;
                    }
                    return Some((V::Float(r as f64), Ty::Prim(Prim::F32)));
                }
                Some((V::Float(*f), Ty::Float))
            }
            ExprKind::Bool(b) => Some((V::Bool(*b), Ty::Bool)),
            ExprKind::Str(s) => Some((V::Str(s.clone()), Ty::Str)),
            ExprKind::Name(n) => {
                let r = self.prog.modules[m as usize].items.get(&n.name).copied().or_else(|| self.prog.modules[0].items.get(&n.name).copied());
                match r {
                    Some(ItemRef::Const(c)) => self.const_ref(c, visiting),
                    _ => bad(self, &format!("`{}` is not a constant", n.name)),
                }
            }
            ExprKind::Field { base, name } => {
                if let ExprKind::Name(mname) = &base.kind {
                    if let Some(ItemRef::Module(mm)) = self.prog.modules[m as usize].items.get(&mname.name).copied() {
                        if let Some(ItemRef::Const(c)) = self.prog.modules[mm as usize].items.get(&name.name).copied() {
                            if !self.prog.consts[c as usize].is_pub {
                                self.err(Diagnostic::error("E0307", name.span, format!("constant `{}` is private to module `{}`", name.name, mname.name)));
                            }
                            return self.const_ref(c, visiting);
                        }
                    }
                }
                bad(self, "not a constant")
            }
            ExprKind::Unary { op, expr } => {
                let (v, t) = self.const_expr(expr, m, visiting, hint)?;
                match (op, v) {
                    (ast::UnOp::Neg, V::Int(i)) => {
                        if let Ty::Prim(p) = &t {
                            if !p.is_signed() {
                                self.err(Diagnostic::error("E0403", e.span, format!("`-` cannot be applied to `{}`: unsigned numbers have no negative values", p.name())));
                                return None;
                            }
                        }
                        let r = -int_value(i, &t);
                        let (lo, hi) = int_range(&t).expect("an integer type");
                        if r < lo || r > hi {
                            return overflow(self, &t);
                        }
                        Some((V::Int(r as i64), t))
                    }
                    (ast::UnOp::Neg, V::Float(f)) => Some((V::Float(-f), t)),
                    (ast::UnOp::Not, V::Bool(b)) => Some((V::Bool(!b), t)),
                    _ => bad(self, "invalid operand for this operator in a constant"),
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                use ast::BinOp::*;
                // operands of arithmetic take the constant's type; a literal takes its partner's
                let operand_hint = if matches!(op, Eq | Ne | Lt | Le | Gt | Ge | And | Or) { None } else { hint };
                let ((a, ta), (b, tb)) = if is_num_lit(lhs) && !is_num_lit(rhs) {
                    let r = self.const_expr(rhs, m, visiting, operand_hint)?;
                    let l = self.const_expr(lhs, m, visiting, Some(&r.1))?;
                    (l, r)
                } else {
                    let l = self.const_expr(lhs, m, visiting, operand_hint)?;
                    let r = self.const_expr(rhs, m, visiting, Some(&l.1))?;
                    (l, r)
                };
                if ta != tb {
                    let msg = format!("operands of different types in a constant: `{}` and `{}`", self.prog.display(&ta, &[]), self.prog.display(&tb, &[]));
                    return bad(self, &msg);
                }
                let t = ta;
                match (a, b) {
                    (V::Int(x), V::Int(y)) => {
                        let (lo, hi) = int_range(&t).expect("an integer type");
                        let bits = int_bits(&t);
                        let (x, y) = (int_value(x, &t), int_value(y, &t));
                        let r = match op {
                            Add => Some(x + y),
                            Sub => Some(x - y),
                            Mul => x.checked_mul(y),
                            // `MIN % -1` overflows at run time, so it does here too
                            Div | Rem if y == 0 || (x == lo && y == -1 && lo < 0) => None,
                            Div => Some(x / y),
                            Rem => Some(x % y),
                            BitAnd => Some(x & y),
                            BitOr => Some(x | y),
                            BitXor => Some(x ^ y),
                            // bits shifted out of the type are lost, as at run time
                            Shl => (0..bits as i128).contains(&y).then(|| wrap_bits((x as u128) << y, bits, lo < 0)),
                            Shr => (0..bits as i128).contains(&y).then(|| x >> y),
                            Eq => return Some((V::Bool(x == y), Ty::Bool)),
                            Ne => return Some((V::Bool(x != y), Ty::Bool)),
                            Lt => return Some((V::Bool(x < y), Ty::Bool)),
                            Le => return Some((V::Bool(x <= y), Ty::Bool)),
                            Gt => return Some((V::Bool(x > y), Ty::Bool)),
                            Ge => return Some((V::Bool(x >= y), Ty::Bool)),
                            And | Or => return bad(self, "`&&` and `||` need Bool operands"),
                        };
                        match r {
                            Some(v) if v >= lo && v <= hi => Some((V::Int(v as i64), t)),
                            _ => overflow(self, &t),
                        }
                    }
                    (V::Float(x), V::Float(y)) => {
                        // Float32 arithmetic rounds every result to single precision
                        let single = t == Ty::Prim(Prim::F32);
                        let round = |v: f64| if single { v as f32 as f64 } else { v };
                        let v = match op {
                            Add => round(x + y),
                            Sub => round(x - y),
                            Mul => round(x * y),
                            Div => round(x / y),
                            Rem => round(x % y),
                            Eq => return Some((V::Bool(x == y), Ty::Bool)),
                            Ne => return Some((V::Bool(x != y), Ty::Bool)),
                            Lt => return Some((V::Bool(x < y), Ty::Bool)),
                            Le => return Some((V::Bool(x <= y), Ty::Bool)),
                            Gt => return Some((V::Bool(x > y), Ty::Bool)),
                            Ge => return Some((V::Bool(x >= y), Ty::Bool)),
                            _ => return bad(self, "invalid operator for a float in a constant"),
                        };
                        Some((V::Float(v), t))
                    }
                    (V::Bool(x), V::Bool(y)) => Some((
                        V::Bool(match op {
                            And => x && y,
                            Or => x || y,
                            Eq => x == y,
                            Ne => x != y,
                            _ => return bad(self, "invalid operator for Bool in a constant"),
                        }),
                        Ty::Bool,
                    )),
                    (V::Str(x), V::Str(y)) if *op == Add => Some((V::Str(x + &y), Ty::Str)),
                    _ => bad(self, "invalid operator for these operands in a constant"),
                }
            }
            _ => bad(self, "this expression is not allowed in a constant"),
        }
    }

    fn check_main(&mut self) {
        let entry = self.prog.entry;
        if self.prog.modules.len() <= 1 {
            return;
        }
        match self.prog.modules[entry as usize].items.get("main").copied() {
            Some(ItemRef::Fn(id)) => {
                self.prog.main = Some(id);
                let f = self.prog.fns[id as usize].clone();
                let ok_ret = match &f.ret {
                    Ty::Unit | Ty::Error => true,
                    Ty::Adt(a, args) if *a == self.prog.result => args.first() == Some(&Ty::Unit),
                    _ => false,
                };
                if !f.params.is_empty() || !f.generics.is_empty() || !ok_ret || !f.is_user() {
                    self.err(
                        Diagnostic::error("E0312", f.span, "`main` must take no parameters and return nothing or `Result<(), E>`")
                            .help("read command-line arguments with `args()` (which needs `uses env`)"),
                    );
                }
            }
            _ => {
                // a file with tests and no `main` is a test suite: `sigra test` runs it
                let has_tests = self.prog.fns.iter().any(|f| f.is_test && f.module == entry);
                if !has_tests && self.require_main {
                    let file = self.prog.modules[entry as usize].file;
                    let span = Span::new(file, 0, 0);
                    self.err(Diagnostic::error("E0312", span, "this program has no `main` function").help("add `fn main() uses console { println(\"hello\") }`"));
                }
            }
        }
    }
}

/// Resolve a written type in module `m` with the given generic parameters in scope.
pub fn resolve_type(prog: &Program, diags: &mut Diags, te: &TypeExpr, m: ModId, generics: &[GenericDef], self_ty: Option<&Ty>) -> Ty {
    let (path, args, span) = match te {
        TypeExpr::Unit(_) => return Ty::Unit,
        TypeExpr::Path { path, args, span } => (path, args, *span),
        TypeExpr::Fn { params, ret, .. } => {
            let ps = params.iter().map(|p| resolve_type(prog, diags, p, m, generics, self_ty)).collect();
            let r = ret.as_ref().map_or(Ty::Unit, |rt| resolve_type(prog, diags, rt, m, generics, self_ty));
            return Ty::Fn(ps, Box::new(r));
        }
        TypeExpr::CFn { params, ret, .. } => {
            // a C function pointer: C data in, C data (or nothing) out
            let mut ps = Vec::new();
            for p in params {
                let t = resolve_type(prog, diags, p, m, generics, self_ty);
                if !is_c_value(prog, &t) {
                    diags.push(
                        Diagnostic::error("E0401", p.span(), format!("a C function pointer cannot take `{}`", prog.display(&t, generics)))
                            .note("C passes numbers, `Bool`, raw pointers, C function pointers and structs declared in an `extern \"C\"` block; pass other data through a `Ptr`"),
                    );
                }
                ps.push(t);
            }
            let r = match ret {
                Some(rt) => {
                    let t = resolve_type(prog, diags, rt, m, generics, self_ty);
                    if t != Ty::Unit && !is_c_value(prog, &t) {
                        diags.push(Diagnostic::error("E0401", rt.span(), format!("a C function pointer cannot return `{}`", prog.display(&t, generics))).note("a C function returns C data: a number, `Bool`, a pointer, a C struct or nothing"));
                    }
                    t
                }
                None => Ty::Unit,
            };
            return Ty::CFn(ps, Box::new(r));
        }
    };
    let arity = |diags: &mut Diags, name: &str, want: usize| -> bool {
        if args.len() != want {
            diags.push(Diagnostic::error("E0310", span, format!("`{}` takes {} type argument{}, but {} were given", name, want, if want == 1 { "" } else { "s" }, args.len())));
            false
        } else {
            true
        }
    };
    if path.len() == 1 {
        let name = path[0].name.as_str();
        if name == "Self" {
            return match self_ty {
                Some(t) => t.clone(),
                None => {
                    diags.push(Diagnostic::error("E0313", span, "`Self` is only available inside an `impl` block"));
                    Ty::Error
                }
            };
        }
        if let Some(i) = generics.iter().rposition(|g| g.name == name) {
            if !args.is_empty() {
                diags.push(Diagnostic::error("E0310", span, format!("generic parameter `{}` takes no type arguments", name)));
            }
            return Ty::Param(i as u32);
        }
        if let Some(p) = Prim::from_name(name) {
            if !arity(diags, name, 0) {
                return Ty::Error;
            }
            return Ty::Prim(p);
        }
        match name {
            // `Int64` and `Float64` are other names for `Int` and `Float`
            "Int" | "Float" | "Bool" | "String" | "Int64" | "Float64" => {
                if !arity(diags, name, 0) {
                    return Ty::Error;
                }
                return match name {
                    "Int" | "Int64" => Ty::Int,
                    "Float" | "Float64" => Ty::Float,
                    "Bool" => Ty::Bool,
                    _ => Ty::Str,
                };
            }
            "List" => {
                if !arity(diags, name, 1) {
                    return Ty::Error;
                }
                return Ty::list(resolve_type(prog, diags, &args[0], m, generics, self_ty));
            }
            "Map" => {
                if !arity(diags, name, 2) {
                    return Ty::Error;
                }
                let k = resolve_type(prog, diags, &args[0], m, generics, self_ty);
                return Ty::map(k, resolve_type(prog, diags, &args[1], m, generics, self_ty));
            }
            "Set" => {
                if !arity(diags, name, 1) {
                    return Ty::Error;
                }
                return Ty::set(resolve_type(prog, diags, &args[0], m, generics, self_ty));
            }
            "Ptr" => {
                if !arity(diags, name, 1) {
                    return Ty::Error;
                }
                let t = resolve_pointee(prog, diags, &args[0], m, generics, self_ty);
                return Ty::ptr(t);
            }
            _ => {}
        }
        let found = prog.modules[m as usize].items.get(name).copied().or_else(|| prog.modules[0].items.get(name).copied());
        return match found {
            Some(ItemRef::Adt(id)) => adt_type(prog, diags, id, args, span, m, generics, self_ty),
            Some(_) => {
                diags.push(Diagnostic::error("E0302", span, format!("`{}` is not a type", name)));
                Ty::Error
            }
            None => {
                let mut d = Diagnostic::error("E0302", span, format!("unknown type `{}`", name));
                let mut cands: Vec<String> = vec!["Int".into(), "Float".into(), "Bool".into(), "String".into(), "List".into(), "Option".into(), "Result".into()];
                cands.extend(generics.iter().map(|g| g.name.clone()));
                cands.extend(prog.modules[m as usize].items.iter().filter(|(_, r)| matches!(r, ItemRef::Adt(_))).map(|(n, _)| n.clone()));
                if let Some(s) = suggest(name, cands.iter().map(|s| s.as_str())) {
                    d = d.help(format!("did you mean `{}`?", s)).fix(path[0].span, s, "use the known type");
                } else if name == "Str" || name == "str" {
                    d = d.help("the string type is `String`").fix(path[0].span, "String", "use `String`");
                } else if matches!(name, "i64" | "int" | "i32" | "u32" | "u64" | "usize" | "isize" | "long" | "Integer" | "Long") {
                    d = d.help("the integer type is `Int` (64-bit, signed)").fix(path[0].span, "Int", "use `Int`");
                } else if matches!(name, "f64" | "float" | "Double" | "f32") {
                    d = d.help("the floating-point type is `Float` (64-bit)").fix(path[0].span, "Float", "use `Float`");
                } else if matches!(name, "Vec" | "VecDeque" | "list" | "ArrayList" | "vector" | "Array") {
                    d = d.help("the growable sequence type is `List<T>`").fix(path[0].span, "List", "use `List`");
                } else if matches!(name, "HashMap" | "BTreeMap" | "dict" | "Dict" | "map" | "unordered_map" | "Dictionary") {
                    d = d.help("the map type is `Map<K, V>`, kept in insertion order").fix(path[0].span, "Map", "use `Map`");
                } else if matches!(name, "HashSet" | "BTreeSet" | "set" | "unordered_set") {
                    d = d.help("the set type is `Set<T>`, kept in insertion order").fix(path[0].span, "Set", "use `Set`");
                } else if matches!(name, "bool" | "Boolean") {
                    d = d.help("the boolean type is `Bool`").fix(path[0].span, "Bool", "use `Bool`");
                }
                diags.push(d);
                Ty::Error
            }
        };
    }
    // module.Type
    let mut cur = m;
    for (i, seg) in path[..path.len() - 1].iter().enumerate() {
        match prog.modules[cur as usize].items.get(&seg.name) {
            Some(ItemRef::Module(next)) => cur = *next,
            _ => {
                diags.push(Diagnostic::error("E0302", seg.span, format!("`{}` is not an imported module", path[..=i].iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join("."))));
                return Ty::Error;
            }
        }
    }
    let last = path.last().unwrap();
    match prog.modules[cur as usize].items.get(&last.name).copied() {
        Some(ItemRef::Adt(id)) => {
            if !prog.adts[id as usize].is_pub {
                diags.push(Diagnostic::error("E0307", last.span, format!("type `{}` is private to module `{}`", last.name, prog.modules[cur as usize].name)).help("mark it `pub` to export it"));
            }
            adt_type(prog, diags, id, args, span, m, generics, self_ty)
        }
        _ => {
            diags.push(Diagnostic::error("E0302", last.span, format!("module `{}` has no type `{}`", prog.modules[cur as usize].name, last.name)));
            Ty::Error
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn adt_type(prog: &Program, diags: &mut Diags, id: AdtId, args: &[TypeExpr], span: Span, m: ModId, generics: &[GenericDef], self_ty: Option<&Ty>) -> Ty {
    let want = prog.adts[id as usize].generics.len();
    let name = &prog.adts[id as usize].name;
    if prog.adts[id as usize].opaque {
        diags.push(Diagnostic::error("E0401", span, format!("`{}` is an opaque C type, known only by name: use it behind a pointer, `Ptr<{}>`", name, name)));
        return Ty::Error;
    }
    if args.len() != want {
        diags.push(Diagnostic::error("E0310", span, format!("`{}` takes {} type argument{}, but {} were given", name, want, if want == 1 { "" } else { "s" }, args.len())));
        return Ty::Error;
    }
    Ty::Adt(id, args.iter().map(|a| resolve_type(prog, diags, a, m, generics, self_ty)).collect())
}

/// The type a `Ptr` points to: C data, that is a number, `Bool`, a C struct, an opaque C type
/// (allowed only here) or another `Ptr`.
fn resolve_pointee(prog: &Program, diags: &mut Diags, te: &TypeExpr, m: ModId, generics: &[GenericDef], self_ty: Option<&Ty>) -> Ty {
    if let TypeExpr::Path { path, args, .. } = te {
        if args.is_empty() {
            let mut cur = m;
            let mut found = None;
            for (i, seg) in path.iter().enumerate() {
                let item = prog.modules[cur as usize].items.get(&seg.name).copied().or_else(|| if path.len() == 1 { prog.modules[0].items.get(&seg.name).copied() } else { None });
                match item {
                    Some(ItemRef::Module(next)) if i + 1 < path.len() => cur = next,
                    Some(ItemRef::Adt(id)) if i + 1 == path.len() => found = Some(id),
                    _ => break,
                }
            }
            if let Some(id) = found.filter(|id| prog.adts[*id as usize].opaque) {
                return Ty::Adt(id, Vec::new());
            }
        }
    }
    let t = resolve_type(prog, diags, te, m, generics, self_ty);
    if !is_c_value(prog, &t) {
        diags.push(
            Diagnostic::error("E0401", te.span(), format!("a `Ptr` cannot point to `{}`", prog.display(&t, generics)))
                .note("a raw pointer points to C data: a number, `Bool`, a struct or opaque type declared in an `extern \"C\"` block, another `Ptr` or a C function pointer"),
        );
        return Ty::Error;
    }
    t
}

/// A type that C code can hold by value: a number, `Bool`, a raw pointer, a C function pointer,
/// or a C struct (not an opaque one, whose size C does not show).
pub fn is_c_value(prog: &Program, t: &Ty) -> bool {
    match t {
        Ty::Int | Ty::Float | Ty::Prim(_) | Ty::Bool | Ty::Ptr(_) | Ty::CFn(..) | Ty::Error => true,
        Ty::Adt(a, args) => args.is_empty() && prog.adts[*a as usize].c_layout && !prog.adts[*a as usize].opaque,
        _ => false,
    }
}

/// The range of an integer type.
fn int_range(t: &Ty) -> Option<(i128, i128)> {
    match t {
        Ty::Int => Some((i64::MIN as i128, i64::MAX as i128)),
        Ty::Prim(p) if !p.is_float() => Some(p.range()),
        _ => None,
    }
}

fn int_bits(t: &Ty) -> u32 {
    match t {
        Ty::Prim(p) => p.bits(),
        _ => 64,
    }
}

/// The value of an integer constant of type `t` (a `UInt64` is stored as its bits).
fn int_value(v: i64, t: &Ty) -> i128 {
    if *t == Ty::Prim(Prim::U64) {
        v as u64 as i128
    } else {
        v as i128
    }
}

/// The low `bits` bits of `v`, read as a signed or unsigned number.
fn wrap_bits(v: u128, bits: u32, signed: bool) -> i128 {
    let m = v & ((1u128 << bits) - 1);
    if signed && m >> (bits - 1) == 1 {
        m as i128 - (1i128 << bits)
    } else {
        m as i128
    }
}

/// A number literal, possibly negated.
fn is_num_lit(e: &ast::Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Float(_) => true,
        ExprKind::Unary { op: ast::UnOp::Neg, expr } => is_num_lit(expr),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_distance_counts_a_swap_of_neighbours_once() {
        assert_eq!(edit_distance("mian", "main"), 1);
        assert_eq!(edit_distance("lenght", "length"), 1);
        assert_eq!(edit_distance("Point", "point"), 0);
        assert_eq!(edit_distance("abc", ""), 3);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
        assert_eq!(suggest_name("pirntln", ["println", "print"].into_iter()), Some("println".to_string()));
    }
}
