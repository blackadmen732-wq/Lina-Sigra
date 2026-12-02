// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Sigra Gate: what a change did to a program, and whether to accept it.
//!
//! `sigra gate FILE` compares the program now with a baseline, a git revision (`HEAD` by
//! default) or an older copy of the program, and reports what the change did:
//!
//! - files and lines touched;
//! - functions, types and constants added, removed or changed (signature, visibility, effects,
//!   contracts, body);
//! - effects the program gained or lost, each new one with the call path that explains it;
//! - foreign functions it started or stopped trusting;
//! - calls added or removed, functions that became unreachable;
//! - errors, and warnings that are new or fixed.
//!
//! Then it decides. The change fails the gate when the program has errors, gains an effect or a
//! foreign function nobody approved, or loses or changes a contract clause. Deleting a failing
//! `ensures` is not a fix. Optional rules fail public API changes, new warnings, or a change that is
//! larger than its budget (files, lines, functions): change only what is necessary. Every reason
//! names the flag that approves it.
//!
//! Both versions are analysed with the tolerant analysis of [`crate::intel`], so the gate also
//! describes changes to programs that do not compile.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::diag::{Diags, FileId, Span};
use crate::frontend::lexer::{lex, FPart, Tok};
use crate::intel::{Json, Model, Target, FORMAT_VERSION};
use crate::semantic::collect::SourceLoader;
use crate::semantic::types::*;

// ----- loading a baseline from git ----------------------------------------------------------

/// Loads source files as they are in a git revision.
pub struct GitLoader {
    rev: String,
    top: PathBuf,
    cwd: PathBuf,
}

pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().map_err(|e| format!("cannot run git: {}", e))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub(crate) fn absolute(cwd: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    }
}

/// Remove `.` and `..` without touching the file system.
pub(crate) fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

impl GitLoader {
    /// A loader for revision `rev` of the repository that contains `entry`.
    pub fn new(rev: &str, entry: &Path) -> Result<GitLoader, String> {
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let dir = absolute(&cwd, entry).parent().map(Path::to_path_buf).unwrap_or_else(|| cwd.clone());
        let top = git(&dir, &["rev-parse", "--show-toplevel"]).map_err(|_| format!("{} is not in a git repository; compare with an older copy using --base-file", entry.display()))?;
        let top = PathBuf::from(top.trim());
        let top = std::fs::canonicalize(&top).unwrap_or(top);
        git(&top, &["rev-parse", "--verify", "--quiet", &format!("{}^{{commit}}", rev)]).map_err(|_| format!("`{}` is not a commit in this repository", rev))?;
        Ok(GitLoader { rev: rev.to_string(), top, cwd })
    }

    fn repo_path(&self, path: &Path) -> Result<String, String> {
        let abs = normalize(&absolute(&self.cwd, path));
        // git reports the top level with symlinks resolved; resolve the directory part the same way
        let abs = match (abs.parent(), abs.file_name()) {
            (Some(dir), Some(name)) => std::fs::canonicalize(dir).map(|d| d.join(name)).unwrap_or_else(|_| abs.clone()),
            _ => abs.clone(),
        };
        let rel = abs.strip_prefix(&self.top).map_err(|_| format!("{} is outside the git repository", path.display()))?;
        Ok(rel.to_string_lossy().replace('\\', "/"))
    }
}

impl SourceLoader for GitLoader {
    fn load(&mut self, path: &Path) -> Result<String, String> {
        let rel = self.repo_path(path)?;
        let spec = format!("{}:{}", self.rev, rel);
        let out = Command::new("git").arg("-C").arg(&self.top).args(["show", &spec]).output().map_err(|e| format!("cannot run git: {}", e))?;
        if !out.status.success() {
            return Err(format!("it does not exist in {}", self.rev));
        }
        String::from_utf8(out.stdout).map_err(|_| "it is not UTF-8 text".to_string())
    }
}

// ----- what one version of a program looks like ------------------------------------------------

#[derive(Clone, Debug)]
pub struct FnFacts {
    pub kind: &'static str,
    /// The signature without its `uses` clause.
    pub signature: String,
    pub public: bool,
    /// Public and outside the entry module: other programs may call it.
    pub api: bool,
    pub effects: Vec<String>,
    pub requires: Vec<String>,
    pub ensures: Vec<String>,
    /// The body as tokens, without layout and comments.
    pub body: Vec<String>,
    pub file: String,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct TypeFacts {
    pub signature: String,
    pub public: bool,
    pub api: bool,
    pub copy: bool,
    /// (name, type, public)
    pub fields: Vec<(String, String, bool)>,
    /// (name, payload)
    pub variants: Vec<(String, String)>,
    pub file: String,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct ConstFacts {
    pub signature: String,
    pub public: bool,
    pub api: bool,
    pub tokens: Vec<String>,
    pub file: String,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct DiagFacts {
    pub error: bool,
    pub code: &'static str,
    pub message: String,
    pub file: String,
    pub line: u32,
}

/// The facts the gate compares, for one version of a program.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Whether the program could be loaded at all (false: it does not exist in the baseline).
    pub exists: bool,
    pub complete: bool,
    /// File path (relative to the entry's directory) to text.
    pub files: BTreeMap<String, String>,
    pub functions: BTreeMap<String, FnFacts>,
    pub fn_order: Vec<String>,
    pub types: BTreeMap<String, TypeFacts>,
    pub type_order: Vec<String>,
    pub constants: BTreeMap<String, ConstFacts>,
    pub calls: BTreeSet<(String, String)>,
    pub reachable: BTreeSet<String>,
    pub footprint: BTreeSet<String>,
    pub foreign: BTreeSet<String>,
    /// For each effect in the footprint: a shortest call path from `main` to what performs it.
    pub effect_paths: BTreeMap<String, Vec<String>>,
    pub diagnostics: Vec<DiagFacts>,
}

/// Tokens of a piece of source, without layout and comments, in a form without positions.
fn token_keys(text: &str) -> Vec<String> {
    let (toks, _) = lex(text, FileId(u32::MAX));
    toks.iter()
        .filter(|t| !matches!(t.tok, Tok::Newline | Tok::Eof))
        .map(|t| match &t.tok {
            Tok::FStr(parts) => {
                let mut s = String::from("f\"");
                for p in parts {
                    match p {
                        FPart::Lit(l) => s.push_str(l),
                        FPart::Expr { lo, hi, spec, .. } => {
                            let expr: String = text.get(*lo as usize..*hi as usize).unwrap_or("").chars().filter(|c| !c.is_whitespace()).collect();
                            let _ = write!(s, "{{{}:{:?}}}", expr, spec);
                        }
                    }
                }
                s
            }
            other => format!("{:?}", other),
        })
        .collect()
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Snapshot {
    pub fn from_model(model: &Model, diags: &Diags) -> Snapshot {
        let prog = model.prog;
        let loc = |span: Span| -> (String, u32) { (model.rel(span.file), prog.sources.file(span.file).line_col(span.lo).0) };
        let mut snap = Snapshot { exists: true, complete: model.complete, ..Snapshot::default() };
        for m in prog.modules.iter().filter(|m| !m.is_library()) {
            snap.files.insert(model.rel(m.file), prog.sources.file(m.file).text.clone());
        }
        for sym in &model.symbols {
            match (sym.kind, sym.target) {
                ("field" | "variant", _) => {}
                (_, Some(Target::Fn(f))) => {
                    let fd = prog.func(f);
                    let decl = prog.fn_decl(f);
                    let text = |s: Span| squash(prog.sources.text(s));
                    let signature = if fd.is_test {
                        // the name and the expected panic; effects are compared separately
                        match decl.and_then(|d| d.test.as_ref()).and_then(|t| t.panics.as_ref()) {
                            Some(p) => format!("{} panics {:?}", fd.name, p),
                            None => fd.name.clone(),
                        }
                    } else {
                        let signature = prog.signature(f);
                        match signature.find(" uses ") {
                            Some(i) => signature[..i].to_string(),
                            None => signature,
                        }
                    };
                    let (file, line) = loc(sym.span);
                    snap.fn_order.push(sym.name.clone());
                    snap.functions.insert(
                        sym.name.clone(),
                        FnFacts {
                            kind: sym.kind,
                            signature,
                            public: fd.is_pub,
                            api: fd.is_pub && fd.module != prog.entry,
                            effects: fd.effects.clone(),
                            requires: decl.map(|d| d.requires.iter().map(|e| text(e.span)).collect()).unwrap_or_default(),
                            ensures: decl.map(|d| d.ensures.iter().map(|e| text(e.span)).collect()).unwrap_or_default(),
                            body: decl.and_then(|d| d.body.as_ref()).map(|b| token_keys(prog.sources.text(b.span))).unwrap_or_default(),
                            file,
                            line,
                        },
                    );
                }
                (_, Some(Target::Type(a))) => {
                    let adt = prog.adt(a);
                    let g = &adt.generics;
                    let args: Vec<Ty> = (0..g.len() as u32).map(Ty::Param).collect();
                    let (file, line) = loc(sym.span);
                    snap.type_order.push(sym.name.clone());
                    snap.types.insert(
                        sym.name.clone(),
                        TypeFacts {
                            signature: sym.signature.clone(),
                            public: adt.is_pub,
                            api: adt.is_pub && adt.module != prog.entry,
                            copy: prog.is_copy(&Ty::Adt(a, args), g),
                            fields: adt.fields().iter().map(|f| (f.name.clone(), prog.display(&f.ty, g), f.is_pub)).collect(),
                            variants: adt.variants().iter().map(|v| (v.name.clone(), v.fields.iter().map(|t| prog.display(t, g)).collect::<Vec<_>>().join(", "))).collect(),
                            file,
                            line,
                        },
                    );
                }
                ("constant", None) => {
                    let (file, line) = loc(sym.span);
                    snap.constants.insert(
                        sym.name.clone(),
                        ConstFacts {
                            signature: sym.signature.clone(),
                            public: sym.public,
                            api: sym.public && sym.module != prog.entry,
                            tokens: token_keys(prog.sources.text(sym.extent)),
                            file,
                            line,
                        },
                    );
                }
                _ => {}
            }
        }
        for ((from, to), _) in &model.calls {
            snap.calls.insert((model.fn_name(*from), model.fn_name(*to)));
        }
        snap.reachable = model.reachable.iter().map(|f| model.fn_name(*f)).collect();
        let (footprint, foreign) = crate::driver::footprint(prog);
        snap.footprint = footprint;
        snap.foreign = foreign.iter().map(|f| model.fn_name(*f)).collect();
        snap.effect_paths = effect_paths(model, &snap.footprint);
        for d in &diags.list {
            let (file, line) = loc(d.span);
            snap.diagnostics.push(DiagFacts { error: d.is_error(), code: d.code, message: d.message.clone(), file, line });
        }
        snap
    }
}

/// For each effect, a shortest call path from `main` to a built-in or foreign function that
/// performs it.
fn effect_paths(model: &Model, footprint: &BTreeSet<String>) -> BTreeMap<String, Vec<String>> {
    let prog = model.prog;
    let Some(main) = prog.main else { return BTreeMap::new() };
    let own: HashSet<FnId> = model.functions.iter().copied().collect();
    let name = |f: FnId| if own.contains(&f) { model.fn_name(f) } else { prog.func(f).name.clone() };
    let mut parent: HashMap<FnId, FnId> = HashMap::new();
    let mut seen: HashSet<FnId> = HashSet::from([main]);
    let mut queue = VecDeque::from([main]);
    let mut found: BTreeMap<String, FnId> = BTreeMap::new();
    while let Some(f) = queue.pop_front() {
        let fd = prog.func(f);
        if !fd.is_user() {
            for e in &fd.effects {
                found.entry(e.clone()).or_insert(f);
            }
            continue;
        }
        if let Some(b) = prog.bodies.get(&f) {
            for (c, _) in &b.call_sites {
                if seen.insert(*c) {
                    parent.insert(*c, f);
                    queue.push_back(*c);
                }
            }
        }
    }
    found
        .into_iter()
        .filter(|(e, _)| footprint.contains(e))
        .map(|(e, f)| {
            let mut path = vec![name(f)];
            let mut cur = f;
            while let Some(p) = parent.get(&cur) {
                path.push(name(*p));
                cur = *p;
            }
            path.reverse();
            (e, path)
        })
        .collect()
}

// ----- comparing two versions ----------------------------------------------------------------

/// Lines added and removed between two texts: the shortest edit script (Myers, 1986). Very
/// different large texts fall back to counting lines that do not occur in the other text.
pub fn line_changes(a: &str, b: &str) -> (usize, usize) {
    let a: Vec<&str> = a.lines().collect();
    let b: Vec<&str> = b.lines().collect();
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    if max == 0 {
        return (0, 0);
    }
    let limit = max.min(4000);
    let off = max as isize + 1;
    let mut v = vec![0isize; 2 * max + 3];
    for d in 0..=limit as isize {
        let mut k = -d;
        while k <= d {
            let down = k == -d || (k != d && v[(off + k - 1) as usize] < v[(off + k + 1) as usize]);
            let mut x = if down { v[(off + k + 1) as usize] } else { v[(off + k - 1) as usize] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(off + k) as usize] = x;
            if x >= n && y >= m {
                let added = (d + (m - n)) / 2;
                let removed = (d - (m - n)) / 2;
                return (added as usize, removed as usize);
            }
            k += 2;
        }
    }
    let mut counts: HashMap<&str, isize> = HashMap::new();
    for l in &a {
        *counts.entry(l).or_default() += 1;
    }
    let mut added = 0;
    for l in &b {
        let c = counts.entry(l).or_default();
        if *c > 0 {
            *c -= 1;
        } else {
            added += 1;
        }
    }
    let removed = counts.values().filter(|c| **c > 0).sum::<isize>() as usize;
    (added, removed)
}

/// What the gate accepts without asking.
#[derive(Clone, Debug, Default)]
pub struct Policy {
    /// Effects the change may add to the program (a parent covers its children).
    pub allow_effects: Vec<String>,
    pub allow_foreign: bool,
    /// Accept new `unsafe` blocks.
    pub allow_unsafe: bool,
    pub allow_contract_changes: bool,
    /// Accept removed or edited tests.
    pub allow_test_changes: bool,
    /// Run the tests of the changed program (`sigra test`); failing tests fail the gate.
    pub run_tests: bool,
    /// Effects the tests may use besides `console`, when they are run.
    pub test_allow: Vec<String>,
    pub no_api_changes: bool,
    pub no_new_warnings: bool,
    pub max_files: Option<usize>,
    pub max_lines: Option<usize>,
    pub max_functions: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct FileChange {
    pub path: String,
    /// `added`, `removed` or `modified`.
    pub status: &'static str,
    pub lines_added: usize,
    pub lines_removed: usize,
}

#[derive(Clone, Debug, Default)]
pub struct FnChange {
    pub name: String,
    pub signature: Option<(String, String)>,
    pub visibility: Option<(bool, bool)>,
    pub effects_added: Vec<String>,
    pub effects_removed: Vec<String>,
    pub requires_added: Vec<String>,
    pub requires_removed: Vec<String>,
    pub ensures_added: Vec<String>,
    pub ensures_removed: Vec<String>,
    pub body_changed: bool,
    pub api: bool,
    pub file: String,
    pub line: u32,
}

impl FnChange {
    fn what(&self) -> Vec<&'static str> {
        let mut w = Vec::new();
        if self.signature.is_some() {
            w.push("signature");
        }
        if self.visibility.is_some() {
            w.push("visibility");
        }
        if !self.effects_added.is_empty() || !self.effects_removed.is_empty() {
            w.push("effects");
        }
        if !self.requires_added.is_empty() || !self.requires_removed.is_empty() || !self.ensures_added.is_empty() || !self.ensures_removed.is_empty() {
            w.push("contract");
        }
        if self.body_changed {
            w.push("body");
        }
        w
    }

    fn weakens_contract(&self) -> bool {
        !self.requires_removed.is_empty() || !self.ensures_removed.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct TypeChange {
    pub name: String,
    pub signature: Option<(String, String)>,
    pub visibility: Option<(bool, bool)>,
    pub copy: Option<(bool, bool)>,
    pub fields_added: Vec<String>,
    pub fields_removed: Vec<String>,
    /// (field, before, after) for a changed type or visibility
    pub fields_changed: Vec<(String, String, String)>,
    pub variants_added: Vec<String>,
    pub variants_removed: Vec<String>,
    pub variants_changed: Vec<(String, String, String)>,
    pub api: bool,
    pub file: String,
    pub line: u32,
}

/// What running the tests found.
#[derive(Clone, Debug, Default)]
pub struct TestRun {
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    /// (test name, why it failed)
    pub failures: Vec<(String, String)>,
    /// Set when the tests could not run at all.
    pub not_run: Option<String>,
}

/// The gate's findings for one change.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub entry: String,
    pub base: String,
    pub base_exists: bool,
    pub base_complete: bool,
    pub complete: bool,
    pub files: Vec<FileChange>,
    pub lines_added: usize,
    pub lines_removed: usize,
    pub fns_added: Vec<(String, String, bool, String, u32)>,
    pub fns_removed: Vec<(String, String, bool)>,
    pub fns_changed: Vec<FnChange>,
    pub tests_added: Vec<String>,
    pub tests_removed: Vec<String>,
    /// (test, what changed)
    pub tests_changed: Vec<(String, Vec<&'static str>)>,
    /// The result of running the tests, when the gate ran them.
    pub test_run: Option<TestRun>,
    pub types_added: Vec<(String, String, u32)>,
    pub types_removed: Vec<(String, bool)>,
    pub types_changed: Vec<TypeChange>,
    pub consts_added: Vec<String>,
    pub consts_removed: Vec<String>,
    pub consts_changed: Vec<(String, String, String)>,
    pub calls_added: Vec<(String, String)>,
    pub calls_removed: Vec<(String, String)>,
    pub newly_unreachable: Vec<String>,
    pub effects_added: Vec<(String, Vec<String>)>,
    pub effects_removed: Vec<String>,
    pub foreign_added: Vec<String>,
    pub foreign_removed: Vec<String>,
    /// Functions with more `unsafe` blocks than before: code the compiler cannot check.
    pub unsafe_added: Vec<String>,
    pub errors: Vec<DiagFacts>,
    pub new_warnings: Vec<DiagFacts>,
    pub fixed: Vec<DiagFacts>,
    /// Why the change fails the gate; empty when it passes.
    pub reasons: Vec<String>,
    /// The kind of each reason: `errors`, `effect`, `foreign`, `unsafe`, `contract`, `test-change`,
    /// `test-failure`, `tests-not-run`, `api`, `warnings` or `budget`.
    pub reason_kinds: Vec<&'static str>,
}

fn diff_lists(before: &[String], after: &[String]) -> (Vec<String>, Vec<String>) {
    let added = after.iter().filter(|x| !before.contains(x)).cloned().collect();
    let removed = before.iter().filter(|x| !after.contains(x)).cloned().collect();
    (added, removed)
}

fn diag_key(d: &DiagFacts) -> (&'static str, &str) {
    (d.code, d.message.as_str())
}

/// Compare two versions of a program and decide.
pub fn compare(entry: &str, base: &str, before: &Snapshot, after: &Snapshot, policy: &Policy) -> Report {
    let mut r = Report { entry: entry.to_string(), base: base.to_string(), base_exists: before.exists, base_complete: before.complete, complete: after.complete, ..Report::default() };

    // files
    let paths: BTreeSet<&String> = before.files.keys().chain(after.files.keys()).collect();
    for p in paths {
        let (status, (added, removed)) = match (before.files.get(p), after.files.get(p)) {
            (None, Some(t)) => ("added", (t.lines().count(), 0)),
            (Some(t), None) => ("removed", (0, t.lines().count())),
            (Some(a), Some(b)) if a != b => ("modified", line_changes(a, b)),
            _ => continue,
        };
        r.lines_added += added;
        r.lines_removed += removed;
        r.files.push(FileChange { path: p.clone(), status, lines_added: added, lines_removed: removed });
    }

    // functions and tests
    for name in &after.fn_order {
        let a = &after.functions[name];
        if a.kind == "test" {
            match before.functions.get(name) {
                None => r.tests_added.push(name.clone()),
                Some(b) => {
                    let mut what = Vec::new();
                    if a.signature != b.signature {
                        what.push("expected panic");
                    }
                    if a.effects != b.effects {
                        what.push("effects");
                    }
                    if a.body != b.body {
                        what.push("body");
                    }
                    if !what.is_empty() {
                        r.tests_changed.push((name.clone(), what));
                    }
                }
            }
            continue;
        }
        match before.functions.get(name) {
            None => r.fns_added.push((name.clone(), a.signature.clone(), a.api, a.file.clone(), a.line)),
            Some(b) => {
                let mut c = FnChange { name: name.clone(), api: a.api || b.api, file: a.file.clone(), line: a.line, ..FnChange::default() };
                if a.signature != b.signature {
                    c.signature = Some((b.signature.clone(), a.signature.clone()));
                }
                if a.public != b.public {
                    c.visibility = Some((b.public, a.public));
                }
                (c.effects_added, c.effects_removed) = diff_lists(&b.effects, &a.effects);
                (c.requires_added, c.requires_removed) = diff_lists(&b.requires, &a.requires);
                (c.ensures_added, c.ensures_removed) = diff_lists(&b.ensures, &a.ensures);
                c.body_changed = a.body != b.body;
                if !c.what().is_empty() {
                    r.fns_changed.push(c);
                }
            }
        }
    }
    for name in &before.fn_order {
        if !after.functions.contains_key(name) {
            let b = &before.functions[name];
            if b.kind == "test" {
                r.tests_removed.push(name.clone());
            } else {
                r.fns_removed.push((name.clone(), b.signature.clone(), b.api));
            }
        }
    }

    // types
    for name in &after.type_order {
        let a = &after.types[name];
        match before.types.get(name) {
            None => r.types_added.push((name.clone(), a.file.clone(), a.line)),
            Some(b) => {
                let mut c = TypeChange { name: name.clone(), api: a.api || b.api, file: a.file.clone(), line: a.line, ..TypeChange::default() };
                if a.signature != b.signature {
                    c.signature = Some((b.signature.clone(), a.signature.clone()));
                }
                if a.public != b.public {
                    c.visibility = Some((b.public, a.public));
                }
                if a.copy != b.copy {
                    c.copy = Some((b.copy, a.copy));
                }
                let show_field = |(n, t, p): &(String, String, bool)| format!("{}{}: {}", if *p { "pub " } else { "" }, n, t);
                for f in &a.fields {
                    match b.fields.iter().find(|x| x.0 == f.0) {
                        None => c.fields_added.push(show_field(f)),
                        Some(old) if old != f => c.fields_changed.push((f.0.clone(), show_field(old), show_field(f))),
                        _ => {}
                    }
                }
                for f in &b.fields {
                    if !a.fields.iter().any(|x| x.0 == f.0) {
                        c.fields_removed.push(show_field(f));
                    }
                }
                let show_variant = |(n, p): &(String, String)| if p.is_empty() { n.clone() } else { format!("{}({})", n, p) };
                for v in &a.variants {
                    match b.variants.iter().find(|x| x.0 == v.0) {
                        None => c.variants_added.push(show_variant(v)),
                        Some(old) if old != v => c.variants_changed.push((v.0.clone(), show_variant(old), show_variant(v))),
                        _ => {}
                    }
                }
                for v in &b.variants {
                    if !a.variants.iter().any(|x| x.0 == v.0) {
                        c.variants_removed.push(show_variant(v));
                    }
                }
                let changed = c.signature.is_some()
                    || c.visibility.is_some()
                    || c.copy.is_some()
                    || !(c.fields_added.is_empty() && c.fields_removed.is_empty() && c.fields_changed.is_empty() && c.variants_added.is_empty() && c.variants_removed.is_empty() && c.variants_changed.is_empty());
                if changed {
                    r.types_changed.push(c);
                }
            }
        }
    }
    for name in &before.type_order {
        if !after.types.contains_key(name) {
            r.types_removed.push((name.clone(), before.types[name].api));
        }
    }

    // constants
    for (name, a) in &after.constants {
        match before.constants.get(name) {
            None => r.consts_added.push(name.clone()),
            Some(b) if b.tokens != a.tokens || b.signature != a.signature => r.consts_changed.push((name.clone(), b.signature.clone(), a.signature.clone())),
            _ => {}
        }
    }
    for name in before.constants.keys() {
        if !after.constants.contains_key(name) {
            r.consts_removed.push(name.clone());
        }
    }

    // structure and authority
    r.calls_added = after.calls.difference(&before.calls).cloned().collect();
    r.calls_removed = before.calls.difference(&after.calls).cloned().collect();
    r.newly_unreachable = after.fn_order.iter().filter(|n| before.reachable.contains(*n) && !after.reachable.contains(*n)).cloned().collect();
    r.effects_added = after.footprint.difference(&before.footprint).map(|e| (e.clone(), after.effect_paths.get(e).cloned().unwrap_or_default())).collect();
    r.effects_removed = before.footprint.difference(&after.footprint).cloned().collect();
    r.foreign_added = after.foreign.difference(&before.foreign).cloned().collect();
    r.foreign_removed = before.foreign.difference(&after.foreign).cloned().collect();
    let unsafe_blocks = |f: &FnFacts| f.body.iter().filter(|t| *t == "Unsafe").count();
    for name in &after.fn_order {
        let now = after.functions.get(name).map_or(0, unsafe_blocks);
        let was = before.functions.get(name).map_or(0, unsafe_blocks);
        if now > was {
            r.unsafe_added.push(name.clone());
        }
    }

    // diagnostics
    r.errors = after.diagnostics.iter().filter(|d| d.error).cloned().collect();
    let before_keys: HashSet<(&str, &str)> = before.diagnostics.iter().map(diag_key).collect();
    let after_keys: HashSet<(&str, &str)> = after.diagnostics.iter().map(diag_key).collect();
    r.new_warnings = after.diagnostics.iter().filter(|d| !d.error && !before_keys.contains(&diag_key(d))).cloned().collect();
    r.fixed = before.diagnostics.iter().filter(|d| !after_keys.contains(&diag_key(d))).cloned().collect();

    decide(&mut r, policy);
    r
}

fn decide(r: &mut Report, p: &Policy) {
    let mut reasons = Vec::new();
    let mut kinds: Vec<&'static str> = Vec::new();
    if !r.errors.is_empty() {
        let first = &r.errors[0];
        reasons.push(format!(
            "the program has {} error{} (first: {} at {}:{}: {}); see `sigra check {}`",
            r.errors.len(),
            if r.errors.len() == 1 { "" } else { "s" },
            first.code,
            first.file,
            first.line,
            first.message,
            r.entry
        ));
        kinds.push("errors");
    }
    for (e, path) in &r.effects_added {
        if !p.allow_effects.iter().any(|a| effect_covers(a, e)) {
            let via = if path.is_empty() { String::new() } else { format!(" ({})", path.join(" -> ")) };
            reasons.push(format!("the change gives the program the effect `{}`{}; approve it with --allow-effect {}", e, via, e));
            kinds.push("effect");
        }
    }
    if !p.allow_foreign && !r.foreign_added.is_empty() {
        reasons.push(format!("the program now trusts foreign code it did not trust before: {}; approve it with --allow-foreign", r.foreign_added.join(", ")));
        kinds.push("foreign");
    }
    if !p.allow_unsafe && !r.unsafe_added.is_empty() {
        reasons.push(format!("the change adds `unsafe` code, which the compiler cannot check, in {}; approve it with --allow-unsafe", r.unsafe_added.join(", ")));
        kinds.push("unsafe");
    }
    if !p.allow_contract_changes {
        for c in r.fns_changed.iter().filter(|c| c.weakens_contract()) {
            let lost: Vec<String> = c.requires_removed.iter().map(|x| format!("`requires {}`", x)).chain(c.ensures_removed.iter().map(|x| format!("`ensures {}`", x))).collect();
            reasons.push(format!("`{}` lost {}; approve it with --allow-contract-changes", c.name, lost.join(" and ")));
            kinds.push("contract");
        }
    }
    if !p.allow_test_changes && (!r.tests_removed.is_empty() || !r.tests_changed.is_empty()) {
        let mut parts: Vec<String> = r.tests_removed.iter().map(|t| format!("{} (removed)", t)).collect();
        parts.extend(r.tests_changed.iter().map(|(t, what)| format!("{} ({} changed)", t, what.join(", "))));
        reasons.push(format!("the change removes or edits existing tests: {}; approve it with --allow-test-changes", parts.join(", ")));
        kinds.push("test-change");
    }
    if let Some(run) = &r.test_run {
        if let Some(why) = &run.not_run {
            if r.errors.is_empty() {
                reasons.push(format!("the tests could not run: {}", why));
                kinds.push("tests-not-run");
            }
        } else if run.failed > 0 {
            let first: Vec<String> = run.failures.iter().take(3).map(|(t, m)| format!("{}: {}", t, m)).collect();
            reasons.push(format!(
                "{} test{} fail{} ({}){}; see `sigra test {}`",
                run.failed,
                if run.failed == 1 { "" } else { "s" },
                if run.failed == 1 { "s" } else { "" },
                first.join("; "),
                if run.failures.len() > 3 { ", and more" } else { "" },
                r.entry
            ));
            kinds.push("test-failure");
        }
    }
    if p.no_api_changes {
        let mut api = Vec::new();
        api.extend(r.fns_removed.iter().filter(|x| x.2).map(|x| format!("`{}` removed", x.0)));
        api.extend(r.fns_changed.iter().filter(|c| c.api && (c.signature.is_some() || c.visibility.is_some() || !c.effects_added.is_empty())).map(|c| format!("`{}` changed ({})", c.name, c.what().join(", "))));
        api.extend(r.types_removed.iter().filter(|x| x.1).map(|x| format!("`{}` removed", x.0)));
        api.extend(r.types_changed.iter().filter(|c| c.api).map(|c| format!("`{}` changed", c.name)));
        if !api.is_empty() {
            reasons.push(format!("the public API changed: {}; the gate runs with --no-api-changes", api.join(", ")));
            kinds.push("api");
        }
    }
    if p.no_new_warnings && !r.new_warnings.is_empty() {
        reasons.push(format!("the change adds {} warning{}; the gate runs with --no-new-warnings", r.new_warnings.len(), if r.new_warnings.len() == 1 { "" } else { "s" }));
        kinds.push("warnings");
    }
    if let Some(max) = p.max_files {
        if r.files.len() > max {
            reasons.push(format!("the change touches {} files, more than the budget of {} (--max-files)", r.files.len(), max));
            kinds.push("budget");
        }
    }
    if let Some(max) = p.max_lines {
        let n = r.lines_added + r.lines_removed;
        if n > max {
            reasons.push(format!("the change adds and removes {} lines, more than the budget of {} (--max-lines)", n, max));
            kinds.push("budget");
        }
    }
    if let Some(max) = p.max_functions {
        let n = r.fns_added.len() + r.fns_removed.len() + r.fns_changed.len();
        if n > max {
            reasons.push(format!("the change adds, removes or changes {} functions, more than the budget of {} (--max-functions)", n, max));
            kinds.push("budget");
        }
    }
    r.reasons = reasons;
    r.reason_kinds = kinds;
}

// ----- reporting -----------------------------------------------------------------------------

impl Report {
    pub fn passed(&self) -> bool {
        self.reasons.is_empty()
    }

    /// Did the change touch the program at all?
    pub fn unchanged(&self) -> bool {
        self.files.is_empty()
    }

    pub fn json(&self) -> Json {
        fn s(x: &str) -> Json {
            Json::Str(x.to_string())
        }
        let pair = |a: &str, b: &str| Json::obj(vec![("before", s(a)), ("after", s(b))]);
        let flag = |a: bool, b: bool| Json::obj(vec![("before", Json::Bool(a)), ("after", Json::Bool(b))]);
        let diag = |d: &DiagFacts| {
            Json::obj(vec![
                ("severity", s(if d.error { "error" } else { "warning" })),
                ("code", s(d.code)),
                ("message", s(&d.message)),
                ("file", s(&d.file)),
                ("line", Json::Int(d.line as i64)),
            ])
        };
        let fn_change = |c: &FnChange| {
            let mut p = vec![("name", s(&c.name)), ("changed", Json::strs(c.what())), ("api", Json::Bool(c.api))];
            if let Some((a, b)) = &c.signature {
                p.push(("signature", pair(a, b)));
            }
            if let Some((a, b)) = c.visibility {
                p.push(("public", flag(a, b)));
            }
            if !c.effects_added.is_empty() || !c.effects_removed.is_empty() {
                p.push(("effects", Json::obj(vec![("added", Json::strs(c.effects_added.clone())), ("removed", Json::strs(c.effects_removed.clone()))])));
            }
            if !c.requires_added.is_empty() || !c.requires_removed.is_empty() {
                p.push(("requires", Json::obj(vec![("added", Json::strs(c.requires_added.clone())), ("removed", Json::strs(c.requires_removed.clone()))])));
            }
            if !c.ensures_added.is_empty() || !c.ensures_removed.is_empty() {
                p.push(("ensures", Json::obj(vec![("added", Json::strs(c.ensures_added.clone())), ("removed", Json::strs(c.ensures_removed.clone()))])));
            }
            p.push(("location", Json::obj(vec![("file", s(&c.file)), ("line", Json::Int(c.line as i64))])));
            Json::obj(p)
        };
        let type_change = |c: &TypeChange| {
            let mut p = vec![("name", s(&c.name)), ("api", Json::Bool(c.api))];
            if let Some((a, b)) = &c.signature {
                p.push(("signature", pair(a, b)));
            }
            if let Some((a, b)) = c.visibility {
                p.push(("public", flag(a, b)));
            }
            if let Some((a, b)) = c.copy {
                p.push(("copy", flag(a, b)));
            }
            let changes = |v: &[(String, String, String)]| Json::Arr(v.iter().map(|(n, a, b)| Json::obj(vec![("name", s(n)), ("before", s(a)), ("after", s(b))])).collect());
            if !(c.fields_added.is_empty() && c.fields_removed.is_empty() && c.fields_changed.is_empty()) {
                p.push(("fields", Json::obj(vec![("added", Json::strs(c.fields_added.clone())), ("removed", Json::strs(c.fields_removed.clone())), ("changed", changes(&c.fields_changed))])));
            }
            if !(c.variants_added.is_empty() && c.variants_removed.is_empty() && c.variants_changed.is_empty()) {
                p.push(("variants", Json::obj(vec![("added", Json::strs(c.variants_added.clone())), ("removed", Json::strs(c.variants_removed.clone())), ("changed", changes(&c.variants_changed))])));
            }
            p.push(("location", Json::obj(vec![("file", s(&c.file)), ("line", Json::Int(c.line as i64))])));
            Json::obj(p)
        };
        let call = |(a, b): &(String, String)| Json::obj(vec![("from", s(a)), ("to", s(b))]);
        Json::obj(vec![
            ("version", Json::Int(FORMAT_VERSION)),
            ("entry", s(&self.entry)),
            ("base", s(&self.base)),
            ("verdict", s(if self.passed() { "pass" } else { "fail" })),
            ("reasons", Json::strs(self.reasons.clone())),
            ("reason_kinds", Json::strs(self.reason_kinds.iter().copied())),
            ("complete", Json::Bool(self.complete)),
            ("base_exists", Json::Bool(self.base_exists)),
            ("base_complete", Json::Bool(self.base_complete)),
            (
                "summary",
                Json::obj(vec![
                    ("files_changed", Json::Int(self.files.len() as i64)),
                    ("lines_added", Json::Int(self.lines_added as i64)),
                    ("lines_removed", Json::Int(self.lines_removed as i64)),
                    ("functions_added", Json::Int(self.fns_added.len() as i64)),
                    ("functions_removed", Json::Int(self.fns_removed.len() as i64)),
                    ("functions_changed", Json::Int(self.fns_changed.len() as i64)),
                    ("effects_added", Json::Int(self.effects_added.len() as i64)),
                    ("errors", Json::Int(self.errors.len() as i64)),
                ]),
            ),
            (
                "files",
                Json::Arr(
                    self.files
                        .iter()
                        .map(|f| Json::obj(vec![("path", s(&f.path)), ("status", s(f.status)), ("lines_added", Json::Int(f.lines_added as i64)), ("lines_removed", Json::Int(f.lines_removed as i64))]))
                        .collect(),
                ),
            ),
            (
                "effects",
                Json::obj(vec![
                    ("added", Json::Arr(self.effects_added.iter().map(|(e, path)| Json::obj(vec![("effect", s(e)), ("via", Json::strs(path.clone()))])).collect())),
                    ("removed", Json::strs(self.effects_removed.clone())),
                ]),
            ),
            ("foreign", Json::obj(vec![("added", Json::strs(self.foreign_added.clone())), ("removed", Json::strs(self.foreign_removed.clone()))])),
            ("unsafe_added", Json::strs(self.unsafe_added.clone())),
            (
                "functions_added",
                Json::Arr(
                    self.fns_added
                        .iter()
                        .map(|(n, sig, api, file, line)| Json::obj(vec![("name", s(n)), ("signature", s(sig)), ("api", Json::Bool(*api)), ("location", Json::obj(vec![("file", s(file)), ("line", Json::Int(*line as i64))]))]))
                        .collect(),
                ),
            ),
            ("functions_removed", Json::Arr(self.fns_removed.iter().map(|(n, sig, api)| Json::obj(vec![("name", s(n)), ("signature", s(sig)), ("api", Json::Bool(*api))])).collect())),
            ("functions_changed", Json::Arr(self.fns_changed.iter().map(fn_change).collect())),
            (
                "tests",
                Json::obj(vec![
                    ("added", Json::strs(self.tests_added.clone())),
                    ("removed", Json::strs(self.tests_removed.clone())),
                    ("changed", Json::Arr(self.tests_changed.iter().map(|(t, what)| Json::obj(vec![("name", s(t)), ("changed", Json::strs(what.clone()))])).collect())),
                    (
                        "run",
                        match &self.test_run {
                            None => Json::Null,
                            Some(run) => Json::obj(vec![
                                ("passed", Json::Int(run.passed as i64)),
                                ("failed", Json::Int(run.failed as i64)),
                                ("skipped", Json::Int(run.skipped as i64)),
                                ("failures", Json::Arr(run.failures.iter().map(|(t, m)| Json::obj(vec![("name", s(t)), ("message", s(m))])).collect())),
                                ("not_run", run.not_run.as_deref().map(s).unwrap_or(Json::Null)),
                            ]),
                        },
                    ),
                ]),
            ),
            ("types_added", Json::Arr(self.types_added.iter().map(|(n, file, line)| Json::obj(vec![("name", s(n)), ("location", Json::obj(vec![("file", s(file)), ("line", Json::Int(*line as i64))]))])).collect())),
            ("types_removed", Json::Arr(self.types_removed.iter().map(|(n, api)| Json::obj(vec![("name", s(n)), ("api", Json::Bool(*api))])).collect())),
            ("types_changed", Json::Arr(self.types_changed.iter().map(type_change).collect())),
            (
                "constants",
                Json::obj(vec![
                    ("added", Json::strs(self.consts_added.clone())),
                    ("removed", Json::strs(self.consts_removed.clone())),
                    ("changed", Json::Arr(self.consts_changed.iter().map(|(n, a, b)| Json::obj(vec![("name", s(n)), ("before", s(a)), ("after", s(b))])).collect())),
                ]),
            ),
            ("calls", Json::obj(vec![("added", Json::Arr(self.calls_added.iter().map(call).collect())), ("removed", Json::Arr(self.calls_removed.iter().map(call).collect()))])),
            ("newly_unreachable", Json::strs(self.newly_unreachable.clone())),
            (
                "diagnostics",
                Json::obj(vec![
                    ("errors", Json::Arr(self.errors.iter().map(diag).collect())),
                    ("new_warnings", Json::Arr(self.new_warnings.iter().map(diag).collect())),
                    ("fixed", Json::Arr(self.fixed.iter().map(diag).collect())),
                ]),
            ),
        ])
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "sigra gate: {} compared with {}", self.entry, self.base);
        if !self.base_exists {
            let _ = writeln!(out, "  (the program does not exist in {}: everything is new)", self.base);
        } else if !self.base_complete {
            let _ = writeln!(out, "  (the baseline has errors, so its description may be incomplete)");
        }
        out.push('\n');
        self.write_facts(&mut out);
        if let Some(run) = &self.test_run {
            match &run.not_run {
                Some(why) => out.push_str(&format!("\nTests: not run ({})\n", why)),
                None => out.push_str(&format!("\nTests: {} passed, {} failed, {} skipped\n", run.passed, run.failed, run.skipped)),
            }
        }
        out.push('\n');
        if self.passed() {
            out.push_str("Verdict: PASS\n");
        } else {
            out.push_str("Verdict: FAIL\n");
            for r in &self.reasons {
                let _ = writeln!(out, "  - {}", r);
            }
        }
        out
    }

    /// What the change did, without the verdict: the facts of `text`.
    pub fn facts_text(&self) -> String {
        let mut out = String::new();
        self.write_facts(&mut out);
        out
    }

    fn write_facts(&self, out: &mut String) {
        if self.unchanged() {
            out.push_str("No changes to the program.\n");
        } else {
            out.push_str("What the change did\n");
            let row = |out: &mut String, label: &str, items: Vec<String>| {
                if !items.is_empty() {
                    let _ = writeln!(out, "  {:<10} {}", label, items.join("; "));
                }
            };
            row(
                out,
                "files",
                vec![self
                    .files
                    .iter()
                    .map(|f| match f.status {
                        "added" => format!("{} (new, {} lines)", f.path, f.lines_added),
                        "removed" => format!("{} (deleted, {} lines)", f.path, f.lines_removed),
                        _ => format!("{} (+{} -{})", f.path, f.lines_added, f.lines_removed),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")],
            );
            let mut fns = Vec::new();
            if !self.fns_added.is_empty() {
                fns.push(format!("added {}", self.fns_added.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ")));
            }
            if !self.fns_removed.is_empty() {
                fns.push(format!("removed {}", self.fns_removed.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ")));
            }
            if !self.fns_changed.is_empty() {
                fns.push(format!("changed {}", self.fns_changed.iter().map(|c| format!("{} ({})", c.name, c.what().join(", "))).collect::<Vec<_>>().join(", ")));
            }
            row(out, "functions", fns);
            let mut tests = Vec::new();
            if !self.tests_added.is_empty() {
                tests.push(format!("added {}", self.tests_added.join(", ")));
            }
            if !self.tests_removed.is_empty() {
                tests.push(format!("removed {}", self.tests_removed.join(", ")));
            }
            if !self.tests_changed.is_empty() {
                tests.push(format!("changed {}", self.tests_changed.iter().map(|(t, w)| format!("{} ({})", t, w.join(", "))).collect::<Vec<_>>().join(", ")));
            }
            row(out, "tests", tests);
            for c in self.fns_changed.iter().filter(|c| c.signature.is_some()) {
                let (a, b) = c.signature.as_ref().unwrap();
                let _ = writeln!(out, "  {:<10} {}: `{}` -> `{}`", "", c.name, a, b);
            }
            let mut types = Vec::new();
            if !self.types_added.is_empty() {
                types.push(format!("added {}", self.types_added.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ")));
            }
            if !self.types_removed.is_empty() {
                types.push(format!("removed {}", self.types_removed.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ")));
            }
            for c in &self.types_changed {
                let mut parts = Vec::new();
                parts.extend(c.fields_added.iter().map(|f| format!("field `{}` added", f)));
                parts.extend(c.fields_removed.iter().map(|f| format!("field `{}` removed", f)));
                parts.extend(c.fields_changed.iter().map(|(_, a, b)| format!("field `{}` is now `{}`", a, b)));
                parts.extend(c.variants_added.iter().map(|v| format!("variant `{}` added", v)));
                parts.extend(c.variants_removed.iter().map(|v| format!("variant `{}` removed", v)));
                parts.extend(c.variants_changed.iter().map(|(_, a, b)| format!("variant `{}` is now `{}`", a, b)));
                if let Some((a, b)) = &c.signature {
                    parts.push(format!("`{}` is now `{}`", a, b));
                }
                if let Some((_, now)) = c.copy {
                    parts.push(if now { "now Copy".into() } else { "no longer Copy".into() });
                }
                if let Some((_, now)) = c.visibility {
                    parts.push(if now { "now public".into() } else { "no longer public".into() });
                }
                types.push(format!("changed {} ({})", c.name, parts.join(", ")));
            }
            row(out, "types", types);
            let mut consts = Vec::new();
            consts.extend(self.consts_added.iter().map(|c| format!("added {}", c)));
            consts.extend(self.consts_removed.iter().map(|c| format!("removed {}", c)));
            consts.extend(self.consts_changed.iter().map(|(c, _, _)| format!("changed {}", c)));
            row(out, "constants", consts);
            let mut effects = Vec::new();
            for (e, path) in &self.effects_added {
                effects.push(if path.is_empty() { format!("new {}", e) } else { format!("new {} ({})", e, path.join(" -> ")) });
            }
            if !self.effects_removed.is_empty() {
                effects.push(format!("no longer {}", self.effects_removed.join(", ")));
            }
            row(out, "effects", effects);
            let mut foreign = Vec::new();
            if !self.foreign_added.is_empty() {
                foreign.push(format!("now trusts {}", self.foreign_added.join(", ")));
            }
            if !self.foreign_removed.is_empty() {
                foreign.push(format!("no longer trusts {}", self.foreign_removed.join(", ")));
            }
            row(out, "foreign", foreign);
            if !self.unsafe_added.is_empty() {
                row(out, "unsafe", vec![format!("new unsafe code in {}", self.unsafe_added.join(", "))]);
            }
            let mut contracts = Vec::new();
            for c in &self.fns_changed {
                let mut parts = Vec::new();
                parts.extend(c.requires_removed.iter().map(|x| format!("lost `requires {}`", x)));
                parts.extend(c.ensures_removed.iter().map(|x| format!("lost `ensures {}`", x)));
                parts.extend(c.requires_added.iter().map(|x| format!("gained `requires {}`", x)));
                parts.extend(c.ensures_added.iter().map(|x| format!("gained `ensures {}`", x)));
                if !parts.is_empty() {
                    contracts.push(format!("{} {}", c.name, parts.join(", ")));
                }
            }
            row(out, "contracts", contracts);
            if !self.calls_added.is_empty() || !self.calls_removed.is_empty() {
                let _ = writeln!(out, "  {:<10} {} added, {} removed", "calls", self.calls_added.len(), self.calls_removed.len());
            }
            if !self.newly_unreachable.is_empty() {
                let _ = writeln!(out, "  {:<10} no longer reachable: {}", "dead code", self.newly_unreachable.join(", "));
            }
            let mut diags = Vec::new();
            diags.extend(self.new_warnings.iter().map(|d| format!("new {} {} ({}:{})", d.code, d.message, d.file, d.line)));
            if !self.fixed.is_empty() {
                diags.push(format!("fixed {}", self.fixed.iter().map(|d| d.code).collect::<Vec<_>>().join(", ")));
            }
            row(out, "warnings", diags);
        }
    }
}

/// The program as it is now: checked with tolerant analysis, with its snapshot.
pub struct Current {
    pub prog: crate::semantic::Program,
    pub diags: Diags,
    /// Whether analysis completed without errors (the program can be built and tested).
    pub complete: bool,
    pub snapshot: Snapshot,
}

fn snapshot_of(entry: &Path, loader: &mut dyn SourceLoader) -> Result<(crate::semantic::Program, Diags, bool, Snapshot), String> {
    let mut diags = Diags::default();
    let (prog, complete) = crate::semantic::analyze_tolerant(entry, loader, &mut diags)?;
    if complete {
        for w in crate::agent::unused_warnings(&prog) {
            diags.push(w);
        }
    }
    let snapshot = {
        let model = Model::build(&prog, entry, complete);
        Snapshot::from_model(&model, &diags)
    };
    Ok((prog, diags, complete, snapshot))
}

/// Analyse the program on disk.
pub fn current(entry: &Path) -> Result<Current, String> {
    let mut loader = crate::semantic::collect::FsLoader;
    let (prog, diags, complete, snapshot) = snapshot_of(entry, &mut loader)?;
    Ok(Current { prog, diags, complete, snapshot })
}

/// The baseline: the program in git revision `base` (`HEAD` by default), or the older copy
/// `base_file`. Returns a label for reports and the snapshot; a program that does not exist in
/// the revision has an empty snapshot.
pub fn baseline(entry: &Path, base: Option<&str>, base_file: Option<&Path>) -> Result<(String, Snapshot), String> {
    match base_file {
        Some(old) => {
            let mut fs = crate::semantic::collect::FsLoader;
            let (_, _, _, snap) = snapshot_of(old, &mut fs)?;
            Ok((old.display().to_string(), snap))
        }
        None => {
            let rev = base.unwrap_or("HEAD");
            let mut git = GitLoader::new(rev, entry)?;
            // when the entry file does not exist in that revision, the whole program is new
            let snap = snapshot_of(entry, &mut git).map(|(_, _, _, s)| s).unwrap_or_default();
            Ok((rev.to_string(), snap))
        }
    }
}

/// Summarise a test run for the gate's report.
pub fn test_run_of(t: &crate::testing::TestReport) -> TestRun {
    TestRun {
        passed: t.count(crate::testing::Status::Pass),
        failed: t.count(crate::testing::Status::Fail),
        skipped: t.count(crate::testing::Status::Skip),
        failures: t.results.iter().filter(|r| r.status == crate::testing::Status::Fail).map(|r| (format!("test {:?}", r.name), r.message.clone().unwrap_or_default())).collect(),
        not_run: None,
    }
}

/// Decide again after adding facts to a report (for example a test run).
pub fn redecide(r: &mut Report, policy: &Policy) {
    decide(r, policy);
}

/// Run the gate on `entry`: build the baseline and the current snapshot, compare and decide.
/// `base` is a git revision or, with `base_file`, an older copy of the entry file.
pub fn run(entry: &Path, base: Option<&str>, base_file: Option<&Path>, policy: &Policy) -> Result<Report, String> {
    let cur = current(entry)?;
    let (label, before) = baseline(entry, base, base_file)?;
    let mut report = compare(&entry.display().to_string(), &label, &before, &cur.snapshot, policy);
    if policy.run_tests {
        let run = if !cur.complete {
            TestRun { not_run: Some("the program does not compile".into()), ..TestRun::default() }
        } else {
            let opts = crate::testing::Options { allow: policy.test_allow.clone(), ..crate::testing::Options::default() };
            match crate::testing::run(&cur.prog, entry, &opts) {
                Ok(t) => test_run_of(&t),
                Err(e) => TestRun { not_run: Some(e), ..TestRun::default() },
            }
        };
        report.test_run = Some(run);
        decide(&mut report, policy);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::line_changes;

    #[test]
    fn line_changes_counts_a_shortest_edit() {
        assert_eq!(line_changes("", ""), (0, 0));
        assert_eq!(line_changes("a\nb\nc\n", "a\nb\nc\n"), (0, 0));
        assert_eq!(line_changes("a\nb\nc\n", "a\nx\nc\n"), (1, 1));
        assert_eq!(line_changes("a\nc\n", "a\nb\nc\n"), (1, 0));
        assert_eq!(line_changes("a\nb\nc\n", "c\n"), (0, 2));
        assert_eq!(line_changes("", "a\nb\n"), (2, 0));
        assert_eq!(line_changes("a\nb\n", "b\na\n"), (1, 1));
    }

    #[test]
    fn line_changes_falls_back_on_huge_differences() {
        let a: String = (0..6000).map(|i| format!("a{}\n", i)).collect();
        let b: String = (0..6000).map(|i| format!("b{}\n", i)).collect();
        assert_eq!(line_changes(&a, &b), (6000, 6000));
    }
}
