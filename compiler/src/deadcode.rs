// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Dead code: what can be deleted, and how sure the compiler is (`sigra deadcode`).
//!
//! Every finding carries a confidence:
//!
//! - **high**: the compiler can prove nothing depends on it. Deleting it, together with other
//!   dead code it uses, cannot change what the program does: a function that nothing reachable
//!   calls, a foreign declaration never called, a type, constant or import nothing uses, or a
//!   `uses` clause broader than the function needs (least privilege).
//! - **medium**: nothing in the program needs it, but it is observable in a way the compiler
//!   does not track. A variant no code creates still has match arms. A field no code reads is
//!   still printed and compared as part of its struct.
//! - **low**: this program does not use it, but other programs may: public items of imported
//!   modules.
//!
//! "Reachable" starts from `main`, every test, and the public functions of imported modules.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use crate::diag::Span;
use crate::frontend::ast::{self, Block, Expr, ExprKind, FStrPart, ForIter, ItemKind, StmtKind};
use crate::intel::{Json, Model, FORMAT_VERSION};
use crate::semantic::types::*;

/// One thing that can be deleted or narrowed.
#[derive(Clone, Debug)]
pub struct Finding {
    /// `function`, `foreign function`, `type`, `variant`, `field`, `constant`, `import` or
    /// `effect`.
    pub kind: &'static str,
    pub name: String,
    /// `high`, `medium` or `low`.
    pub confidence: &'static str,
    pub reason: String,
    pub span: Span,
    pub extent: Span,
}

fn rank(c: &str) -> u8 {
    match c {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    }
}

/// Visit every expression of a block (patterns are not expressions and are not visited).
fn walk_block(b: &Block, f: &mut dyn FnMut(&Expr)) {
    for s in &b.stmts {
        match &s.kind {
            StmtKind::Let { init, .. } => walk(init, f),
            StmtKind::Assign { target, value, .. } => {
                walk(target, f);
                walk(value, f);
            }
            StmtKind::Expr(e) => walk(e, f),
            StmtKind::Return(Some(e)) => walk(e, f),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body } => {
                walk(cond, f);
                walk_block(body, f);
            }
            StmtKind::WhileLet { scrut, body, .. } => {
                walk(scrut, f);
                walk_block(body, f);
            }
            StmtKind::For { iter, body, .. } => {
                match iter {
                    ForIter::Range { start, end, .. } => {
                        walk(start, f);
                        walk(end, f);
                    }
                    ForIter::Each(e) => walk(e, f),
                }
                walk_block(body, f);
            }
        }
    }
}

fn walk(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match &e.kind {
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(x, _) = p {
                    walk(x, f);
                }
            }
        }
        ExprKind::Field { base, .. } => walk(base, f),
        ExprKind::Call { callee, args } => {
            walk(callee, f);
            for a in args {
                walk(&a.expr, f);
            }
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            walk(receiver, f);
            for a in args {
                walk(&a.expr, f);
            }
        }
        ExprKind::Index { base, index } => {
            walk(base, f);
            walk(index, f);
        }
        ExprKind::Unary { expr, .. } | ExprKind::Try(expr) => walk(expr, f),
        ExprKind::Binary { lhs, rhs, .. } => {
            walk(lhs, f);
            walk(rhs, f);
        }
        ExprKind::StructLit { path, fields } => {
            walk(path, f);
            for fi in fields {
                walk(&fi.value, f);
            }
        }
        ExprKind::List(items) => {
            for x in items {
                walk(x, f);
            }
        }
        ExprKind::If { cond, then, els } => {
            walk(cond, f);
            walk_block(then, f);
            if let Some(x) = els {
                walk(x, f);
            }
        }
        ExprKind::IfLet { scrut, then, els, .. } => {
            walk(scrut, f);
            walk_block(then, f);
            if let Some(x) = els {
                walk(x, f);
            }
        }
        ExprKind::Match { scrut, arms } => {
            walk(scrut, f);
            for a in arms {
                if let Some(g) = &a.guard {
                    walk(g, f);
                }
                walk(&a.body, f);
            }
        }
        ExprKind::Block(b) | ExprKind::Unsafe { block: b, .. } => walk_block(b, f),
        _ => {}
    }
}

/// Every expression of a function: body and contracts.
fn walk_fn(decl: &ast::FnDecl, f: &mut dyn FnMut(&Expr)) {
    for c in decl.requires.iter().chain(decl.ensures.iter()) {
        walk(c, f);
    }
    if let Some(b) = &decl.body {
        walk_block(b, f);
    }
}

/// The effects each user function needs at least: those of the built-in and foreign functions
/// it calls, and the needs of the user functions it calls (a fixpoint).
fn minimal_effects(prog: &Program) -> HashMap<FnId, BTreeSet<String>> {
    let mut need: HashMap<FnId, BTreeSet<String>> = HashMap::new();
    for (id, b) in &prog.bodies {
        let mut set = BTreeSet::new();
        for c in &b.calls {
            let fd = prog.func(*c);
            if !fd.is_user() {
                set.extend(fd.effects.iter().cloned());
            }
        }
        need.insert(*id, set);
    }
    loop {
        let mut changed = false;
        let ids: Vec<FnId> = need.keys().copied().collect();
        for id in ids {
            let mut add = BTreeSet::new();
            for c in &prog.bodies[&id].calls {
                if let Some(n) = need.get(c) {
                    if prog.func(*c).is_user() {
                        add.extend(n.iter().cloned());
                    }
                }
            }
            let entry = need.get_mut(&id).unwrap();
            let before = entry.len();
            entry.extend(add);
            changed |= entry.len() != before;
        }
        if !changed {
            return need;
        }
    }
}

/// Find dead code in a program.
pub fn find(model: &Model) -> Vec<Finding> {
    let prog = model.prog;
    let mut out: Vec<Finding> = Vec::new();
    let sym_span = |f: FnId| model.symbols.iter().find(|s| matches!(s.target, Some(crate::intel::Target::Fn(x)) if x == f)).map(|s| (s.span, s.extent));
    let api = |is_pub: bool, module: ModId| is_pub && module != prog.entry;

    // functions reachable from main and the tests only (not from the public API)
    let mut used_by_program: HashSet<FnId> = HashSet::new();
    let mut queue: VecDeque<FnId> = prog.main.into_iter().chain(model.functions.iter().copied().filter(|f| prog.func(*f).is_test)).collect();
    while let Some(f) = queue.pop_front() {
        if !used_by_program.insert(f) {
            continue;
        }
        if let Some(b) = prog.bodies.get(&f) {
            queue.extend(b.calls.iter().copied());
        }
    }

    // ----- functions
    for &f in &model.functions {
        let fd = prog.func(f);
        if Some(f) == prog.main || fd.is_test {
            continue;
        }
        let Some((span, extent)) = sym_span(f) else { continue };
        let name = model.fn_name(f);
        if !model.reachable.contains(&f) {
            let callers: Vec<String> = model.calls.keys().filter(|(_, to)| *to == f).map(|(from, _)| model.fn_name(*from)).collect();
            let kind = if matches!(fd.kind, FnKind::Extern(..)) { "foreign function" } else { "function" };
            let reason = if callers.is_empty() {
                if kind == "function" {
                    "never called: nothing reaches it from `main`, a test or a public function".to_string()
                } else {
                    "declared but never called".to_string()
                }
            } else {
                format!("only called by code that never runs ({}); delete them together", callers.join(", "))
            };
            out.push(Finding { kind, name, confidence: "high", reason, span, extent });
        } else if !used_by_program.contains(&f) && api(fd.is_pub, fd.module) {
            out.push(Finding { kind: "function", name, confidence: "low", reason: "public, but this program never calls it; other programs may".into(), span, extent });
        }
    }

    // ----- what the code that can run uses
    let live: Vec<FnId> = model.functions.iter().copied().filter(|f| model.reachable.contains(f) || Some(*f) == prog.main || prog.func(*f).is_test).collect();
    let mut used_types: BTreeSet<AdtId> = BTreeSet::new();
    for f in &live {
        if let Some(ts) = model.type_uses.get(f) {
            used_types.extend(ts.iter().copied());
        }
    }
    let mut stack: Vec<AdtId> = used_types.iter().copied().collect();
    while let Some(t) = stack.pop() {
        if let Some(inner) = model.type_contains.get(&t) {
            for x in inner {
                if used_types.insert(*x) {
                    stack.push(*x);
                }
            }
        }
    }
    let mut constructed: HashSet<(AdtId, u32)> = HashSet::new();
    let mut read_fields: HashSet<(AdtId, u32)> = HashSet::new();
    let mut live_consts: BTreeSet<ConstId> = BTreeSet::new();
    for &f in &live {
        let (Some(decl), Some(body)) = (prog.fn_decl(f), prog.bodies.get(&f)) else { continue };
        walk_fn(decl, &mut |e: &Expr| match body.res.get(&e.id) {
            Some(Res::Variant { adt, variant, .. }) => {
                constructed.insert((*adt, *variant));
            }
            Some(Res::Const(c)) => {
                live_consts.insert(*c);
            }
            Some(Res::Field(i)) => {
                if let ExprKind::Field { base, .. } = &e.kind {
                    if let Some(Ty::Adt(a, _)) = body.expr_ty.get(&base.id) {
                        read_fields.insert((*a, *i));
                    }
                }
            }
            _ => {}
        });
    }
    // constants used by other constants
    let const_deps = |c: ConstId| -> Vec<ConstId> {
        let cd = &prog.consts[c as usize];
        let module = prog.module(cd.module);
        let ItemKind::Const(decl) = &module.ast.items[cd.item].kind else { return Vec::new() };
        let mut deps = Vec::new();
        walk(&decl.value, &mut |e: &Expr| {
            let target = match &e.kind {
                ExprKind::Name(n) => module.items.get(&n.name).copied(),
                ExprKind::Field { base, name } => match &base.kind {
                    ExprKind::Name(m) => match module.items.get(&m.name) {
                        Some(ItemRef::Module(mid)) => prog.module(*mid).items.get(&name.name).copied(),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            };
            if let Some(ItemRef::Const(k)) = target {
                deps.push(k);
            }
        });
        deps
    };
    let mut stack: Vec<ConstId> = live_consts.iter().copied().collect();
    while let Some(c) = stack.pop() {
        for d in const_deps(c) {
            if live_consts.insert(d) {
                stack.push(d);
            }
        }
    }

    // ----- types, variants and fields
    for &a in &model.types {
        let adt = prog.adt(a);
        let tname = model.type_name(a);
        let Some(sym) = model.symbols.iter().find(|s| s.name == tname && (s.kind == "struct" || s.kind == "enum")) else { continue };
        if !used_types.contains(&a) {
            let (confidence, reason) = if api(adt.is_pub, adt.module) {
                ("low", "public, but this program never uses it; other programs may")
            } else {
                ("high", "not used by any code that can run")
            };
            out.push(Finding { kind: "type", name: tname.clone(), confidence, reason: reason.into(), span: sym.span, extent: sym.extent });
            continue;
        }
        for (i, v) in adt.variants().iter().enumerate() {
            if !constructed.contains(&(a, i as u32)) {
                let (confidence, reason) = if api(adt.is_pub, adt.module) {
                    ("low", "this program never creates it; other programs may".to_string())
                } else {
                    ("medium", "no code that can run creates it, so match arms for it never run".to_string())
                };
                out.push(Finding { kind: "variant", name: format!("{}.{}", tname, v.name), confidence, reason, span: v.span, extent: v.span });
            }
        }
        for (i, fdef) in adt.fields().iter().enumerate() {
            // a C struct's fields are its layout: C code reads them even when Sigra never does
            if !read_fields.contains(&(a, i as u32)) && !adt.c_layout {
                let (confidence, reason) = if api(adt.is_pub && fdef.is_pub, adt.module) {
                    ("low", "this program never reads it; other programs may".to_string())
                } else {
                    ("medium", format!("written but never read by name (printing or comparing a whole `{}` still includes it)", adt.name))
                };
                out.push(Finding { kind: "field", name: format!("{}.{}", tname, fdef.name), confidence, reason, span: fdef.span, extent: fdef.span });
            }
        }
    }

    // ----- constants
    for sym in model.symbols.iter().filter(|s| s.kind == "constant") {
        let Some(c) = prog.consts.iter().position(|k| k.span == sym.span) else { continue };
        if live_consts.contains(&(c as ConstId)) {
            continue;
        }
        let cd = &prog.consts[c];
        let (confidence, reason) = if api(cd.is_pub, cd.module) { ("low", "public, but this program never uses it; other programs may") } else { ("high", "not used by any code that can run") };
        out.push(Finding { kind: "constant", name: sym.name.clone(), confidence, reason: reason.into(), span: sym.span, extent: sym.extent });
    }

    // ----- imports: a module is used by another when that module's code mentions anything of it
    let mut uses: HashMap<ModId, HashSet<ModId>> = HashMap::new();
    for &f in &model.functions {
        let m = prog.func(f).module;
        let set = uses.entry(m).or_default();
        if let Some(ts) = model.type_uses.get(&f) {
            set.extend(ts.iter().map(|t| prog.adt(*t).module));
        }
        if let (Some(decl), Some(body)) = (prog.fn_decl(f), prog.bodies.get(&f)) {
            walk_fn(decl, &mut |e: &Expr| {
                let target = match body.res.get(&e.id) {
                    Some(Res::Fn { id, .. }) | Some(Res::Method { id, .. }) | Some(Res::FnRef(id)) => Some(prog.func(*id).module),
                    Some(Res::Variant { adt, .. }) | Some(Res::Struct { adt, .. }) => Some(prog.adt(*adt).module),
                    Some(Res::Const(c)) => Some(prog.consts[*c as usize].module),
                    _ => None,
                };
                if let Some(t) = target {
                    set.insert(t);
                }
            });
        }
    }
    for &a in &model.types {
        let m = prog.adt(a).module;
        if let Some(inner) = model.type_contains.get(&a) {
            uses.entry(m).or_default().extend(inner.iter().map(|t| prog.adt(*t).module));
        }
    }
    for c in 0..prog.consts.len() as ConstId {
        let m = prog.consts[c as usize].module;
        let deps: Vec<ModId> = const_deps(c).into_iter().map(|d| prog.consts[d as usize].module).collect();
        uses.entry(m).or_default().extend(deps);
    }
    for (mi, module) in prog.modules.iter().enumerate() {
        if module.is_library() {
            continue;
        }
        for item in &module.ast.items {
            let ItemKind::Import(im) = &item.kind else { continue };
            let local = im.local_name();
            if let Some(ItemRef::Module(x)) = module.items.get(&local.name) {
                if !uses.get(&(mi as ModId)).map_or(false, |s| s.contains(x)) {
                    out.push(Finding {
                        kind: "import",
                        name: format!("{} in {}", prog.module(*x).name, module.name),
                        confidence: "high",
                        reason: format!("nothing from `{}` is used in {}", local.name, model.rel(module.file)),
                        span: item.span,
                        extent: item.span,
                    });
                }
            }
        }
    }

    // ----- effects: declared, but never needed, or broader than needed
    let need = minimal_effects(prog);
    for &f in &model.functions {
        let fd = prog.func(f);
        // a function that is dead goes as a whole; its `uses` clause needs no finding of its own
        if !fd.is_user() || !(model.reachable.contains(&f) || Some(f) == prog.main || fd.is_test) {
            continue;
        }
        let Some((span, extent)) = sym_span(f) else { continue };
        let needed = need.get(&f).cloned().unwrap_or_default();
        for d in &fd.effects {
            let covered: Vec<&String> = needed.iter().filter(|e| effect_covers(d, e)).collect();
            let name = format!("uses {} of {}", d, model.fn_name(f));
            if covered.is_empty() {
                out.push(Finding { kind: "effect", name, confidence: "high", reason: format!("never needed: nothing `{}` does or calls performs `{}`; remove it from the `uses` clause", model.fn_name(f), d), span, extent });
            } else if !covered.iter().any(|e| *e == d) {
                let narrow: Vec<&str> = covered.iter().map(|s| s.as_str()).collect();
                out.push(Finding { kind: "effect", name, confidence: "high", reason: format!("broader than needed: `{}` is enough (least privilege)", narrow.join(", ")), span, extent });
            }
        }
    }

    out.sort_by(|a, b| (rank(a.confidence), a.span.file.0, a.span.lo).cmp(&(rank(b.confidence), b.span.file.0, b.span.lo)));
    out
}

fn count(f: &[Finding], c: &str) -> usize {
    f.iter().filter(|x| x.confidence == c).count()
}

/// Keep findings of at least this confidence.
pub fn at_least<'a>(findings: &'a [Finding], min: &str) -> Vec<&'a Finding> {
    findings.iter().filter(|f| rank(f.confidence) <= rank(min)).collect()
}

pub fn text(model: &Model, findings: &[&Finding]) -> String {
    let mut out = String::new();
    if findings.is_empty() {
        out.push_str("No dead code found.\n");
        return out;
    }
    let rows: Vec<(String, &&Finding)> = findings
        .iter()
        .map(|f| {
            let (l, _) = model.prog.sources.file(f.span.file).line_col(f.span.lo);
            (format!("{}:{}", model.rel(f.span.file), l), f)
        })
        .collect();
    let w = rows.iter().map(|(at, _)| at.len()).max().unwrap_or(0);
    for (at, f) in &rows {
        out.push_str(&format!("{:<6}  {:<w$}  {} {}: {}\n", f.confidence, at, f.kind, f.name, f.reason, w = w));
    }
    let owned: Vec<Finding> = findings.iter().map(|f| (*f).clone()).collect();
    out.push_str(&format!("\n{} finding{}: {} high, {} medium, {} low\n", owned.len(), if owned.len() == 1 { "" } else { "s" }, count(&owned, "high"), count(&owned, "medium"), count(&owned, "low")));
    out
}

pub fn json(model: &Model, findings: &[&Finding]) -> Json {
    let owned: Vec<Finding> = findings.iter().map(|f| (*f).clone()).collect();
    Json::obj(vec![
        ("version", Json::Int(FORMAT_VERSION)),
        ("complete", Json::Bool(model.complete)),
        (
            "summary",
            Json::obj(vec![("high", Json::Int(count(&owned, "high") as i64)), ("medium", Json::Int(count(&owned, "medium") as i64)), ("low", Json::Int(count(&owned, "low") as i64))]),
        ),
        (
            "findings",
            Json::Arr(
                findings
                    .iter()
                    .map(|f| {
                        let file = model.prog.sources.file(f.span.file);
                        let (l, c) = file.line_col(f.span.lo);
                        let (a, _) = file.line_col(f.extent.lo);
                        let (b, _) = file.line_col(if f.extent.hi > f.extent.lo { f.extent.hi - 1 } else { f.extent.lo });
                        Json::obj(vec![
                            ("kind", Json::str(f.kind)),
                            ("name", Json::str(&f.name)),
                            ("confidence", Json::str(f.confidence)),
                            ("reason", Json::str(&f.reason)),
                            ("location", Json::obj(vec![("file", Json::str(model.rel(f.span.file))), ("line", Json::Int(l as i64)), ("column", Json::Int(c as i64))])),
                            ("lines", Json::Arr(vec![Json::Int(a as i64), Json::Int(b as i64)])),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}
