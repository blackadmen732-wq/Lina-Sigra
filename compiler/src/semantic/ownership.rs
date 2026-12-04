// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Ownership and borrow checking.
//!
//! Sigra's memory model is ownership with scoped borrows (see `docs/DESIGN.md` §3). This pass
//! proves, one function at a time:
//!
//! - **no use after move**: a moved-from variable is dead until reassigned (E0501, E0508);
//! - **no move out of a borrow**: borrowed parameters, loop variables over lists, borrowed match
//!   bindings and list elements are never moved (E0502);
//! - **mutation only through mutable places**: `var` variables, `mut`/`own` parameters (E0503,
//!   E0504);
//! - **exclusivity**: a value passed `mut` is not reachable through another argument of the same
//!   call, and a moved value is not also borrowed by it (E0506);
//! - **frozen owners**: while a `for` loop or a `match` arm borrows a value, its owner cannot be
//!   moved, assigned or mutably borrowed (E0507). One exception: inside a `match` arm, the owner
//!   may be assigned; the arm's borrowing bindings then become stale, and a later use of one is
//!   E0507 (`Some(b) => if x.len() > b.len() { best = Some(x) }`).
//!
//! It also decides which `match` expressions take their scrutinee apart (when an arm moves a
//! binding out of an owned value); the lowering reads that decision from `Body::consuming`.

use std::collections::HashSet;

use crate::diag::{Diagnostic, Diags, Span};
use crate::frontend::ast::*;
use crate::semantic::builtins::Builtin;
use crate::semantic::types::*;

pub fn check_all(prog: &mut Program, diags: &mut Diags) {
    let ids: Vec<FnId> = prog.bodies.keys().copied().collect();
    let mut ids = ids;
    ids.sort();
    for id in ids {
        let (consuming, partial) = {
            let body = &prog.bodies[&id];
            let decl = prog.fn_decl(id).expect("decl");
            let mut c = Checker::new(prog, body, &prog.func(id).generics, diags, id);
            c.run(decl);
            (c.consuming, c.partial)
        };
        let b = prog.bodies.get_mut(&id).unwrap();
        b.consuming = consuming;
        b.partial = partial;
    }
}

#[derive(Clone, Debug, PartialEq)]
enum St {
    Init,
    Moved(Span),
    MaybeMoved(Span),
    /// Some top-level fields were moved out (field index, where); the others are still owned.
    Partial(Vec<(u32, Span)>),
}

fn merge_fields(a: &[(u32, Span)], b: &[(u32, Span)]) -> Vec<(u32, Span)> {
    let mut out = a.to_vec();
    for x in b {
        if !out.iter().any(|y| y.0 == x.0) {
            out.push(*x);
        }
    }
    out.sort_by_key(|x| x.0);
    out
}

#[derive(Clone, Debug, PartialEq)]
struct State {
    locals: Vec<St>,
    reachable: bool,
}

impl State {
    fn join(&self, other: &State) -> State {
        if !self.reachable {
            return other.clone();
        }
        if !other.reachable {
            return self.clone();
        }
        let locals = self
            .locals
            .iter()
            .zip(other.locals.iter())
            .map(|(a, b)| match (a, b) {
                (St::Init, St::Init) => St::Init,
                (St::Moved(s), St::Moved(_)) => St::Moved(*s),
                (St::MaybeMoved(s), _) | (_, St::MaybeMoved(s)) => St::MaybeMoved(*s),
                (St::Moved(s), St::Init) | (St::Init, St::Moved(s)) => St::MaybeMoved(*s),
                (St::Partial(f), St::Init) | (St::Init, St::Partial(f)) => St::Partial(f.clone()),
                (St::Partial(f), St::Partial(g)) => St::Partial(merge_fields(f, g)),
                (St::Partial(f), St::Moved(_)) | (St::Moved(_), St::Partial(f)) => St::MaybeMoved(f[0].1),
            })
            .collect();
        State { locals, reachable: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// Owned, immutable (`let`, copies bound by patterns and loops).
    Owned,
    /// Owned, mutable (`var`, `own` parameters).
    OwnedMut,
    /// A read-only borrow (parameters, borrowed bindings, `result`).
    Shared,
    /// A mutable borrow (`mut` parameters).
    Exclusive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Proj {
    Field(u32),
    /// A list element.
    Index,
    /// A map entry's value.
    Key,
}

#[derive(Clone, Debug)]
struct PlaceInfo {
    root: LocalId,
    path: Vec<Proj>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use {
    /// The value is needed as an owned value (moved, or copied if `Copy`).
    Consume,
    /// Read in place.
    Borrow,
    /// Modified in place.
    Mutate,
}

struct LoopCtx {
    breaks: Vec<State>,
    continues: Vec<State>,
    span: Span,
}

struct Checker<'a> {
    prog: &'a Program,
    body: &'a Body,
    generics: &'a [GenericDef],
    diags: &'a mut Diags,
    fid: FnId,
    state: State,
    class: Vec<Class>,
    /// owners borrowed by a loop or a match, with the bindings that borrow from them (a match's)
    frozen: Vec<(LocalId, Span, &'static str, Vec<LocalId>)>,
    /// match bindings made stale by assigning their owner, with where it was assigned
    stale: std::collections::HashMap<LocalId, Span>,
    loops: Vec<LoopCtx>,
    consuming: HashSet<NodeId>,
    /// Locals from which a field is moved somewhere in the function.
    partial: HashSet<LocalId>,
    /// where a struct literal uses the shorthand `S { name }`: a fix there must keep the field name
    shorthand: HashSet<u32>,
    /// While probing a match in borrowing mode: bindings that an arm tried to move.
    probe: Option<(HashSet<LocalId>, bool)>,
    in_ensures: bool,
    reported: HashSet<(&'static str, u32, u32)>,
}

fn class_of(kind: LocalKind) -> Class {
    match kind {
        LocalKind::Let | LocalKind::ForVar | LocalKind::Pattern => Class::Owned,
        LocalKind::Var => Class::OwnedMut,
        LocalKind::Param(ParamMode::Borrow) | LocalKind::SelfParam(ParamMode::Borrow) | LocalKind::Result => Class::Shared,
        LocalKind::Param(ParamMode::Mut) | LocalKind::SelfParam(ParamMode::Mut) => Class::Exclusive,
        LocalKind::Param(ParamMode::Own) | LocalKind::SelfParam(ParamMode::Own) => Class::OwnedMut,
    }
}

fn overlap(a: &[Proj], b: &[Proj]) -> bool {
    for (x, y) in a.iter().zip(b.iter()) {
        match (x, y) {
            (Proj::Field(i), Proj::Field(j)) if i != j => return false,
            _ => {}
        }
    }
    true
}

fn within(inner: Span, outer: Span) -> bool {
    inner.file == outer.file && inner.lo >= outer.lo && inner.hi <= outer.hi
}

impl<'a> Checker<'a> {
    /// The fix that clones the value at `span`: `x.clone()`, or `x: x.clone()` in a shorthand field.
    fn clone_at(&self, span: Span) -> (Span, String) {
        let text = self.prog.sources.text(span);
        if self.shorthand.contains(&span.lo) {
            (span, format!("{0}: {0}.clone()", text))
        } else {
            (span, format!("{}.clone()", text))
        }
    }

    fn new(prog: &'a Program, body: &'a Body, generics: &'a [GenericDef], diags: &'a mut Diags, fid: FnId) -> Self {
        let class = body.locals.iter().map(|l| class_of(l.kind)).collect();
        Checker {
            prog,
            body,
            generics,
            diags,
            fid,
            state: State { locals: vec![St::Init; body.locals.len()], reachable: true },
            class,
            frozen: Vec::new(),
            stale: std::collections::HashMap::new(),
            loops: Vec::new(),
            consuming: HashSet::new(),
            partial: HashSet::new(),
            shorthand: HashSet::new(),
            probe: None,
            in_ensures: false,
            reported: HashSet::new(),
        }
    }

    fn err(&mut self, d: Diagnostic) {
        if self.probe.is_some() {
            return;
        }
        let key = (d.code, d.span.lo, d.span.hi);
        if self.reported.insert(key) {
            self.diags.push(d);
        }
    }

    fn ty(&self, e: &Expr) -> &Ty {
        self.body.ty(e.id)
    }

    fn is_copy(&self, t: &Ty) -> bool {
        self.prog.is_copy(t, self.generics)
    }

    fn name(&self, l: LocalId) -> &str {
        &self.body.locals[l as usize].name
    }

    fn field_name(&self, l: LocalId, i: u32) -> String {
        if let Ty::Adt(id, _) = &self.body.locals[l as usize].ty {
            if let Some(f) = self.prog.adt(*id).fields().get(i as usize) {
                return f.name.clone();
            }
        }
        i.to_string()
    }

    fn run(&mut self, decl: &FnDecl) {
        // contracts may only read; they run on a copy of the state
        let saved = self.state.clone();
        for r in &decl.requires {
            self.expr(r, Use::Borrow);
        }
        self.in_ensures = true;
        for e in &decl.ensures {
            self.expr(e, Use::Borrow);
        }
        self.in_ensures = false;
        self.state = saved;
        if let Some(b) = &decl.body {
            let consume_tail = self.prog.func(self.fid).ret != Ty::Unit;
            self.block(b, if consume_tail { Use::Consume } else { Use::Borrow });
        }
    }

    // ----- places --------------------------------------------------------------------------

    fn place_of(&self, e: &Expr) -> Option<PlaceInfo> {
        match &e.kind {
            ExprKind::Name(_) | ExprKind::SelfValue => match self.body.res.get(&e.id) {
                Some(Res::Local(l)) => Some(PlaceInfo { root: *l, path: vec![] }),
                _ => None,
            },
            ExprKind::Field { base, .. } => match self.body.res.get(&e.id) {
                Some(Res::Field(i)) => {
                    let mut p = self.place_of(base)?;
                    p.path.push(Proj::Field(*i));
                    Some(p)
                }
                _ => None,
            },
            ExprKind::Index { base, .. } => {
                let key = matches!(self.ty(base), Ty::Map(..));
                let mut p = self.place_of(base)?;
                p.path.push(if key { Proj::Key } else { Proj::Index });
                Some(p)
            }
            _ => None,
        }
    }

    /// Evaluate the index expressions inside a place: `Int`s, or map keys, which are borrowed.
    fn place_subexprs(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Field { base, .. } => self.place_subexprs(base),
            ExprKind::Index { base, index } => {
                self.place_subexprs(base);
                self.expr(index, Use::Borrow);
            }
            _ => {}
        }
    }

    fn frozen_by(&self, root: LocalId) -> Option<(Span, &'static str)> {
        self.frozen.iter().rev().find(|f| f.0 == root).map(|f| (f.1, f.2))
    }

    fn check_init(&mut self, p: &PlaceInfo, span: Span) -> bool {
        if !self.state.reachable {
            return true;
        }
        let st = self.state.locals[p.root as usize].clone();
        let moved_at = match &st {
            St::Init => return true,
            St::Partial(fields) => {
                let hit = match p.path.first() {
                    None => fields.first().copied(),
                    Some(Proj::Field(i)) => fields.iter().find(|f| f.0 == *i).copied(),
                    Some(Proj::Index) | Some(Proj::Key) => fields.first().copied(),
                };
                let Some((fi, at)) = hit else { return true };
                let name = self.name(p.root).to_string();
                let fname = self.field_name(p.root, fi);
                let mut d = if p.path.is_empty() {
                    Diagnostic::error("E0501", span, format!("use of partially moved value `{}`", name))
                        .label(format!("`{}` is used here as a whole", name))
                        .secondary(at, format!("field `{}` was moved out here", fname))
                        .help(format!("use the remaining fields one by one, or assign `{}.{}` again first", name, fname))
                } else {
                    Diagnostic::error("E0501", span, format!("use of moved value `{}.{}`", name, fname)).label("used here after the move").secondary(at, "moved here").help(format!("if you need it in both places, clone it where it is moved: `{}.{}.clone()`", name, fname))
                };
                // where the move is the plain field path, cloning there keeps the program's meaning
                if self.prog.sources.text(at) == format!("{}.{}", name, fname) && at.hi <= span.lo {
                    let (at, text) = self.clone_at(at);
                    d = d.fix(at, text, format!("clone `{}.{}` where it is moved", name, fname));
                }
                self.err(d);
                return false;
            }
            St::Moved(s) | St::MaybeMoved(s) => *s,
        };
        let name = self.name(p.root).to_string();
        if self.stale.get(&p.root) == Some(&moved_at) {
            self.err(
                Diagnostic::error("E0507", span, format!("`{}` borrowed from a value that has been assigned since", name))
                    .label("used here")
                    .secondary(moved_at, "the value it borrowed from is replaced here")
                    .help(format!("use `{}` before the assignment, or clone it first: `let copy = {}.clone()`", name, name)),
            );
            self.state.locals[p.root as usize] = St::Init;
            return false;
        }
        let ty = self.prog.display(&self.body.locals[p.root as usize].ty, self.generics);
        let in_loop_again = self.loops.iter().any(|l| within(moved_at, l.span)) && moved_at.lo >= span.lo;
        let d = if in_loop_again {
            Diagnostic::error("E0508", span, format!("`{}` was moved in the previous iteration of the loop", name))
                .label("value used here after it was moved")
                .secondary(moved_at, "moved here, in an earlier iteration")
                .help(format!("clone it (`{}.clone()`), or reassign `{}` before the next iteration", name, name))
        } else {
            let kind = if matches!(st, St::MaybeMoved(_)) { "may have been moved" } else { "was moved" };
            Diagnostic::error("E0501", span, format!("use of moved value `{}`", name))
                .label(format!("`{}` {} before this use", name, kind))
                .secondary(moved_at, "value moved here")
                .note(format!("`{}` has type `{}`, which is moved, not copied", name, ty))
                .help(format!("if you need it in both places, clone it where it is moved: `{}.clone()`", name))
        };
        // where the move is the bare name, cloning there is a fix that keeps the program's meaning
        let d = if (moved_at.hi - moved_at.lo) as usize == name.len() && moved_at.hi <= span.lo {
            let (at, text) = self.clone_at(moved_at);
            d.fix(at, text, format!("clone `{}` where it is moved", name))
        } else {
            d
        };
        self.err(d);
        // report once per variable
        self.state.locals[p.root as usize] = St::Init;
        false
    }

    fn use_place(&mut self, e: &Expr, p: &PlaceInfo, how: Use) {
        let ty = self.ty(e).clone();
        let copy = self.is_copy(&ty);
        let span = e.span;
        let class = self.class[p.root as usize];
        if self.in_ensures {
            if let LocalKind::Param(ParamMode::Own) | LocalKind::SelfParam(ParamMode::Own) = self.body.locals[p.root as usize].kind {
                let name = self.name(p.root).to_string();
                self.err(
                    Diagnostic::error("E0501", span, format!("`ensures` cannot refer to `{}`: the function takes ownership of it and may consume it", name))
                        .help("an `ensures` clause may refer to `result` and to borrowed (`mut` or plain) parameters"),
                );
                return;
            }
        }
        match how {
            Use::Borrow => {
                self.check_init(p, span);
            }
            Use::Consume if copy => {
                self.check_init(p, span);
            }
            Use::Consume => {
                if !self.check_init(p, span) {
                    return;
                }
                if let Some((set, _)) = &mut self.probe {
                    if class == Class::Shared && p.path.is_empty() && matches!(self.body.locals[p.root as usize].kind, LocalKind::Pattern) {
                        set.insert(p.root);
                        return;
                    }
                }
                let name = self.name(p.root).to_string();
                if p.path.contains(&Proj::Key) {
                    self.err(
                        Diagnostic::error("E0502", span, "cannot move a value out of a map entry")
                            .label(format!("this is a `{}`, which would be moved", self.prog.display(&ty, self.generics)))
                            .help("clone it (`m[key].clone()`), or take it out with `m.remove(key)`"),
                    );
                    return;
                }
                if p.path.contains(&Proj::Index) {
                    let mut d = Diagnostic::error("E0502", span, "cannot move a value out of a list element")
                        .label(format!("this is a `{}`, which would be moved", self.prog.display(&ty, self.generics)))
                        .help("clone it (`xs[i].clone()`), or take it out with `xs.remove(i)` or `xs.pop()`");
                    let unclonable = matches!(ty, Ty::Param(g) if !self.generics.get(g as usize).is_some_and(|g| g.bounds.contains(Bounds::CLONE)));
                    if !unclonable {
                        let (at, text) = self.clone_at(span);
                        d = d.fix(at, text, "clone the element");
                    }
                    self.err(d);
                    return;
                }
                match class {
                    Class::Shared | Class::Exclusive => {
                        let what = match self.body.locals[p.root as usize].kind {
                            LocalKind::ForVar => "a loop variable that borrows a list element",
                            LocalKind::Pattern => "a match binding that borrows part of the matched value",
                            LocalKind::Param(ParamMode::Mut) | LocalKind::SelfParam(ParamMode::Mut) => "a `mut` parameter (it must stay valid for the caller)",
                            _ => "a borrowed parameter",
                        };
                        let text = self.prog.sources.text(span).to_string();
                        let help = match self.body.locals[p.root as usize].kind {
                            LocalKind::Param(ParamMode::Borrow) | LocalKind::SelfParam(ParamMode::Borrow) => format!("clone it (`{}.clone()`), or declare the parameter `own` to take ownership", text),
                            _ => format!("clone it: `{}.clone()`", text),
                        };
                        let d = Diagnostic::error("E0502", span, format!("cannot move out of `{}`, which is {}", name, what))
                            .label(format!("this `{}` would be moved", self.prog.display(&ty, self.generics)))
                            .help(help);
                        // a type parameter without `Clone` cannot be cloned: taking the parameter
                        // `own` is the fix that compiles (`fn push(mut self, x: T)` storing `x`)
                        let unclonable = matches!(ty, Ty::Param(g) if !self.generics.get(g as usize).is_some_and(|g| g.bounds.contains(Bounds::CLONE)));
                        let local = &self.body.locals[p.root as usize];
                        let d = if unclonable && p.path.is_empty() && matches!(local.kind, LocalKind::Param(ParamMode::Borrow)) {
                            d.fix(Span::new(local.span.file, local.span.lo, local.span.lo), "own ", format!("take `{}` with `own`", name))
                        } else {
                            let (at, text) = self.clone_at(span);
                            d.fix(at, text, "clone the value")
                        };
                        self.err(d);
                    }
                    Class::Owned | Class::OwnedMut => {
                        if let Some((fs, w)) = self.frozen_by(p.root) {
                            self.err(
                                Diagnostic::error("E0507", span, format!("cannot move `{}` while it is borrowed", name))
                                    .label("moved here")
                                    .secondary(fs, format!("borrowed by this {}", w)),
                            );
                            return;
                        }
                        if self.state.reachable {
                            match p.path.first() {
                                Some(Proj::Field(i)) => {
                                    self.partial.insert(p.root);
                                    let mut fields = match &self.state.locals[p.root as usize] {
                                        St::Partial(f) => f.clone(),
                                        _ => Vec::new(),
                                    };
                                    fields.push((*i, span));
                                    fields.sort_by_key(|x| x.0);
                                    self.state.locals[p.root as usize] = St::Partial(fields);
                                }
                                _ => self.state.locals[p.root as usize] = St::Moved(span),
                            }
                        }
                    }
                }
            }
            Use::Mutate => {
                self.check_mutable(p, span, false);
                self.check_init(p, span);
            }
        }
    }

    fn check_mutable(&mut self, p: &PlaceInfo, span: Span, assign: bool) {
        let name = self.name(p.root).to_string();
        let class = self.class[p.root as usize];
        let code = if assign { "E0503" } else { "E0504" };
        let verb = if assign { "assign to" } else { "modify" };
        match class {
            Class::OwnedMut | Class::Exclusive => {}
            Class::Owned => {
                let l = &self.body.locals[p.root as usize];
                let mut d = Diagnostic::error(code, span, format!("cannot {} `{}`, which is not mutable", verb, name)).label(format!("`{}` is changed here", name));
                match l.kind {
                    LocalKind::Let => {
                        d = d.secondary(l.span, "declared with `let`").help(format!("declare it with `var` to make it mutable: `var {}`", name));
                        // the `let` right before the name becomes `var`
                        let text = &self.prog.sources.file(l.span.file).text;
                        let before = text[..l.span.lo as usize].trim_end();
                        if before.ends_with("let") && !before[..before.len() - 3].ends_with(|c: char| c == '_' || c.is_ascii_alphanumeric()) {
                            let lo = before.len() as u32 - 3;
                            d = d.fix(Span::new(l.span.file, lo, lo + 3), "var", format!("declare `{}` with `var`", name));
                        }
                    }
                    LocalKind::ForVar => d = d.help("loop variables cannot be changed; copy the value into a `var`"),
                    _ => d = d.help("match bindings cannot be changed; copy the value into a `var`"),
                }
                self.err(d);
            }
            Class::Shared => {
                let l = &self.body.locals[p.root as usize];
                let d = match l.kind {
                    LocalKind::Param(_) => {
                        let d = Diagnostic::error(code, span, format!("cannot {} `{}`, a borrowed parameter", verb, name))
                            .secondary(l.span, "borrowed read-only")
                            .help(format!("declare it `mut {}: ...` to let the function change the caller's value, or `own` to take it", name));
                        // only where the parameter's span is its bare name (callers then pass `mut x`)
                        if self.prog.sources.text(l.span) == name {
                            d.fix(Span::new(l.span.file, l.span.lo, l.span.lo), "mut ", format!("declare `{}` as `mut`", name))
                        } else {
                            d
                        }
                    }
                    LocalKind::SelfParam(_) => {
                        let d = Diagnostic::error(code, span, format!("cannot {} `self`, which is borrowed read-only", verb)).help("declare the method with `mut self`");
                        if self.prog.sources.text(l.span) == "self" {
                            d.fix(Span::new(l.span.file, l.span.lo, l.span.lo), "mut ", "declare the method with `mut self`")
                        } else {
                            d
                        }
                    }
                    LocalKind::ForVar => Diagnostic::error(code, span, "cannot modify a loop variable that borrows a list element").help("index the list instead: `xs[i] = ...`"),
                    _ => Diagnostic::error(code, span, format!("cannot {} `{}`, which is borrowed read-only", verb, name)),
                };
                self.err(d);
            }
        }
        // what assigning `p.root` would leave dangling: the bindings of every match on it, and
        // transitively of matches on those bindings; allowed only when no loop borrows any of it
        let mut roots = vec![p.root];
        let mut binds: Vec<LocalId> = Vec::new();
        let mut loop_borrows = false;
        let mut i = 0;
        while i < roots.len() {
            let r = roots[i];
            for f in self.frozen.iter().filter(|f| f.0 == r) {
                if f.2 != "match" {
                    loop_borrows = true;
                }
                for b in &f.3 {
                    if !roots.contains(b) {
                        roots.push(*b);
                        binds.push(*b);
                    }
                }
            }
            i += 1;
        }
        let only_matches = self.frozen.iter().any(|f| f.0 == p.root) && !loop_borrows;
        if assign && only_matches {
            // assigning the owner of a match: its bindings may no longer be used
            for b in binds {
                if self.state.reachable {
                    self.state.locals[b as usize] = St::Moved(span);
                }
                self.stale.insert(b, span);
            }
        } else if let Some((fs, w)) = self.frozen_by(p.root) {
            self.err(
                Diagnostic::error("E0507", span, format!("cannot change `{}` while it is borrowed", name))
                    .label("changed here")
                    .secondary(fs, format!("borrowed by this {}", w))
                    .help("collect the changes and apply them after the loop or match"),
            );
        }
    }

    // ----- expressions ---------------------------------------------------------------------

    fn expr(&mut self, e: &Expr, how: Use) {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Unit | ExprKind::SelfType => {}
            ExprKind::FStr(parts) => {
                for p in parts {
                    if let FStrPart::Expr(x, _) = p {
                        self.expr(x, Use::Borrow);
                    }
                }
            }
            ExprKind::Name(_) | ExprKind::SelfValue | ExprKind::Field { .. } | ExprKind::Index { .. } => {
                if let Some(p) = self.place_of(e) {
                    self.place_subexprs(e);
                    self.use_place(e, &p, how);
                } else {
                    match &e.kind {
                        ExprKind::Field { base, .. } => {
                            if !matches!(self.body.res.get(&e.id), Some(Res::Const(_)) | Some(Res::Variant { .. }) | Some(Res::FnRef(_))) {
                                self.expr(base, Use::Borrow);
                            }
                        }
                        ExprKind::Index { base, index } => {
                            self.expr(base, Use::Borrow);
                            self.expr(index, Use::Borrow);
                            let ty = self.ty(e).clone();
                            if how == Use::Consume && !self.is_copy(&ty) {
                                if matches!(self.ty(base), Ty::Map(..)) {
                                    self.err(Diagnostic::error("E0502", e.span, "cannot move a value out of a map entry").help("clone it, or use `remove(key)`"));
                                } else {
                                    self.err(Diagnostic::error("E0502", e.span, "cannot move a value out of a list element").help("clone it, or use `remove(i)`/`pop()`"));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            ExprKind::Call { callee, args } if matches!(self.body.res.get(&e.id), Some(Res::PtrCall) | Some(Res::ValueCall)) => {
                // a call through a C function pointer or a function value reads it; the
                // arguments are borrowed
                self.expr(callee, Use::Borrow);
                self.call(e, args)
            }
            ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. } => self.call(e, args),
            ExprKind::Unary { expr, .. } => self.expr(expr, Use::Borrow),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs, Use::Borrow);
                self.expr(rhs, Use::Borrow);
            }
            ExprKind::StructLit { fields, .. } => {
                for f in fields {
                    if f.name.span == f.value.span {
                        self.shorthand.insert(f.value.span.lo);
                    }
                    self.expr(&f.value, Use::Consume);
                }
            }
            ExprKind::List(items) => {
                for it in items {
                    self.expr(it, Use::Consume);
                }
            }
            ExprKind::If { cond, then, els } => {
                self.expr(cond, Use::Borrow);
                let before = self.state.clone();
                self.block(then, how);
                let after_then = std::mem::replace(&mut self.state, before);
                if let Some(x) = els {
                    self.expr(x, how);
                }
                self.state = after_then.join(&self.state);
            }
            ExprKind::IfLet { pat, scrut, then, els } => {
                let arms = vec![ArmRef { pat, guard: None, body: ArmBody::Block(then) }];
                self.match_like(scrut, &arms, how, els.as_deref());
            }
            ExprKind::Match { scrut, arms } => {
                let refs: Vec<ArmRef> = arms.iter().map(|a| ArmRef { pat: &a.pat, guard: a.guard.as_ref(), body: ArmBody::Expr(&a.body) }).collect();
                self.match_like(scrut, &refs, how, None);
            }
            ExprKind::Block(b) | ExprKind::Unsafe { block: b, .. } => self.block(b, how),
            ExprKind::Try(inner) => {
                self.expr(inner, Use::Consume);
            }
        }
    }

    fn call(&mut self, e: &Expr, args: &[Arg]) {
        let res = self.body.res.get(&e.id).cloned();
        let (fid, receiver) = match (&e.kind, res) {
            (_, Some(Res::Variant { .. })) => {
                for a in args {
                    self.expr(&a.expr, Use::Consume);
                }
                return;
            }
            (ExprKind::MethodCall { receiver, .. }, Some(Res::Method { id, .. })) => (id, Some(&**receiver)),
            (_, Some(Res::Fn { id, .. })) => (id, None),
            _ => {
                for a in args {
                    self.expr(&a.expr, Use::Borrow);
                }
                return;
            }
        };
        let fd = self.prog.func(fid);
        let before = self.diags.list.len();
        // (place, kind: 0 read / 1 mutate / 2 move, span)
        let mut accesses: Vec<(PlaceInfo, u8, Span)> = Vec::new();
        if let (Some(r), Some(mode)) = (receiver, fd.self_mode) {
            let how = match mode {
                ParamMode::Borrow => Use::Borrow,
                ParamMode::Mut => Use::Mutate,
                ParamMode::Own => Use::Consume,
            };
            if mode == ParamMode::Mut && self.place_of(r).is_none() {
                // `[1, 2].swap(0, 1)`: the change would be lost with the temporary
                self.expr(r, Use::Borrow);
                self.err(
                    Diagnostic::error("E0504", r.span, format!("`{}` changes its receiver, which must be a variable, a field, a list element or a map entry", self.prog.func(fid).name.rsplit('.').next().unwrap_or("")))
                        .help("store the value in a `var` first, then call the method on it"),
                );
            } else {
                self.arg(r, how, &mut accesses);
            }
        }
        for (i, a) in args.iter().enumerate() {
            let mode = fd.params.get(i).map(|p| p.mode).unwrap_or(ParamMode::Borrow);
            let how = match mode {
                ParamMode::Borrow => Use::Borrow,
                ParamMode::Mut => Use::Mutate,
                ParamMode::Own => Use::Consume,
            };
            if mode == ParamMode::Mut && self.place_of(&a.expr).is_none() {
                self.expr(&a.expr, Use::Borrow);
                self.err(
                    Diagnostic::error("E0504", a.expr.span, "`mut` arguments must be a variable, a field, a list element or a map entry")
                        .help("store the value in a `var` first, then pass `mut name`"),
                );
                continue;
            }
            self.arg(&a.expr, how, &mut accesses);
        }
        let _ = Builtin::Assert;
        // exclusivity
        let mut conflicts: Vec<Span> = Vec::new();
        for i in 0..accesses.len() {
            for j in i + 1..accesses.len() {
                let (a, ka, sa) = &accesses[i];
                let (b, kb, sb) = &accesses[j];
                if a.root != b.root || (*ka == 0 && *kb == 0) || !overlap(&a.path, &b.path) {
                    continue;
                }
                let name = self.name(a.root).to_string();
                let what = |k: u8| match k {
                    0 => "borrowed",
                    1 => "passed `mut`",
                    _ => "moved",
                };
                self.err(
                    Diagnostic::error("E0506", *sb, format!("`{}` is {} and also {} in the same call", name, what(*ka), what(*kb)))
                        .label(format!("{} here", what(*kb)))
                        .secondary(*sa, format!("{} here", what(*ka)))
                        .help(format!("pass a copy instead (`{}.clone()`), or split the call so the accesses do not overlap", name)),
                );
                conflicts.push(*sb);
            }
        }
        // A conflict explains a use of the moved value by a later argument: report it once.
        if !conflicts.is_empty() && self.probe.is_none() {
            let list = &mut self.diags.list;
            let mut i = before;
            while i < list.len() {
                let sp = list[i].span;
                if list[i].code == "E0501" && conflicts.iter().any(|c| c.file == sp.file && c.lo <= sp.lo && sp.hi <= c.hi) {
                    list.remove(i);
                } else {
                    i += 1;
                }
            }
        }
    }

    fn arg(&mut self, x: &Expr, how: Use, accesses: &mut Vec<(PlaceInfo, u8, Span)>) {
        if let Some(p) = self.place_of(x) {
            let ty = self.ty(x).clone();
            let copy = self.is_copy(&ty);
            let kind = match how {
                Use::Borrow if !copy => Some(0),
                Use::Mutate => Some(1),
                Use::Consume if !copy => Some(2),
                _ => None,
            };
            if let Some(k) = kind {
                accesses.push((p, k, x.span));
            }
        }
        self.expr(x, how);
    }

    // ----- matches -------------------------------------------------------------------------

    fn match_like(&mut self, scrut: &Expr, arms: &[ArmRef], how: Use, els: Option<&Expr>) {
        let place = self.place_of(scrut);
        let consumable = match &place {
            None => true,
            Some(p) => p.path.is_empty() && matches!(self.class[p.root as usize], Class::Owned | Class::OwnedMut),
        };
        // probe in borrowing mode: does any arm move a binding?
        let mut wants_move = false;
        if consumable {
            let saved_state = self.state.clone();
            let saved_frozen = self.frozen.len();
            let saved_class = self.class.clone();
            let saved_consuming = self.consuming.clone();
            let saved_partial = self.partial.clone();
            let outer_probe = self.probe.take();
            self.probe = Some((HashSet::new(), false));
            self.match_arms(scrut, arms, how, els, place.as_ref(), false);
            let (moved, _) = self.probe.take().unwrap();
            wants_move = !moved.is_empty();
            self.probe = outer_probe;
            self.state = saved_state;
            self.frozen.truncate(saved_frozen);
            self.class = saved_class;
            self.consuming = saved_consuming;
            self.partial = saved_partial;
        }
        if wants_move {
            self.consuming.insert(scrut.id);
        }
        self.match_arms(scrut, arms, how, els, place.as_ref(), wants_move);
    }

    fn match_arms(&mut self, scrut: &Expr, arms: &[ArmRef], how: Use, els: Option<&Expr>, place: Option<&PlaceInfo>, consuming: bool) {
        // the scrutinee: moved when consuming, read otherwise
        self.expr(scrut, if consuming { Use::Consume } else { Use::Borrow });
        let start = self.state.clone();
        let mut out: Option<State> = None;
        for arm in arms {
            self.state = start.clone();
            let mut binds = Vec::new();
            self.collect_binds(arm.pat, &mut binds);
            // bindings: owned when consuming or Copy, borrowed otherwise
            let mut any_ref = false;
            let mut refs = Vec::new();
            for (lid, _) in &binds {
                let t = self.body.locals[*lid as usize].ty.clone();
                let copy = self.is_copy(&t);
                self.class[*lid as usize] = if consuming || copy { Class::Owned } else { Class::Shared };
                if !consuming && !copy {
                    any_ref = true;
                    refs.push(*lid);
                }
                self.state.locals[*lid as usize] = St::Init;
            }
            let frozen_len = self.frozen.len();
            if any_ref {
                if let Some(p) = place {
                    self.frozen.push((p.root, scrut.span, "match", refs));
                }
            }
            if let Some(g) = arm.guard {
                // guards only read their bindings
                let saved: Vec<(LocalId, Class)> = binds.iter().map(|(l, _)| (*l, self.class[*l as usize])).collect();
                for (l, _) in &binds {
                    let t = self.body.locals[*l as usize].ty.clone();
                    if !self.is_copy(&t) {
                        self.class[*l as usize] = Class::Shared;
                    }
                }
                self.expr(g, Use::Borrow);
                for (l, c) in saved {
                    self.class[l as usize] = c;
                }
            }
            match arm.body {
                ArmBody::Expr(b) => self.expr(b, how),
                ArmBody::Block(b) => self.block(b, how),
            }
            self.frozen.truncate(frozen_len);
            out = Some(match out {
                None => self.state.clone(),
                Some(o) => o.join(&self.state),
            });
        }
        if let Some(x) = els {
            self.state = start.clone();
            self.expr(x, how);
            out = Some(match out {
                None => self.state.clone(),
                Some(o) => o.join(&self.state),
            });
        } else if arms.len() == 1 && matches!(arms[0].body, ArmBody::Block(_)) {
            // `if let` without `else`: the pattern may not match
            out = Some(match out {
                None => start.clone(),
                Some(o) => o.join(&start),
            });
        }
        self.state = out.unwrap_or(start);
    }

    fn collect_binds(&self, p: &Pattern, out: &mut Vec<(LocalId, Span)>) {
        match &p.kind {
            PatKind::Bind(id) => {
                if let Some(l) = self.body.binding.get(&p.id) {
                    out.push((*l, id.span));
                }
            }
            PatKind::Variant { args: Some(ps), .. } => {
                for q in ps {
                    self.collect_binds(q, out);
                }
            }
            _ => {}
        }
    }

    // ----- statements ----------------------------------------------------------------------

    fn block(&mut self, b: &Block, tail: Use) {
        let n = b.stmts.len();
        for (i, s) in b.stmts.iter().enumerate() {
            let last = i + 1 == n;
            match (&s.kind, last) {
                (StmtKind::Expr(e), true) => self.expr(e, tail),
                _ => self.stmt(s),
            }
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Let { id, init, .. } => {
                self.expr(init, Use::Consume);
                if let Some(l) = self.body.binding.get(id) {
                    if self.state.reachable {
                        self.state.locals[*l as usize] = St::Init;
                    }
                }
            }
            StmtKind::Assign { target, op, value } => {
                let Some(p) = self.place_of(target) else {
                    self.expr(value, Use::Consume);
                    return;
                };
                if op.is_some() {
                    self.expr(value, Use::Borrow);
                    self.place_subexprs(target);
                    self.check_mutable(&p, target.span, true);
                    self.check_init(&p, target.span);
                    return;
                }
                self.expr(value, Use::Consume);
                self.place_subexprs(target);
                self.check_mutable(&p, target.span, true);
                if p.path.is_empty() {
                    if self.state.reachable {
                        self.state.locals[p.root as usize] = St::Init;
                    }
                } else if let (1, Some(Proj::Field(i)), St::Partial(fields)) = (p.path.len(), p.path.first(), self.state.locals[p.root as usize].clone()) {
                    // assigning a moved field makes it owned again
                    let rest: Vec<(u32, Span)> = fields.into_iter().filter(|f| f.0 != *i).collect();
                    if self.state.reachable {
                        self.state.locals[p.root as usize] = if rest.is_empty() { St::Init } else { St::Partial(rest) };
                    }
                } else {
                    self.check_init(&p, target.span);
                }
            }
            StmtKind::Expr(e) => self.expr(e, Use::Borrow),
            StmtKind::Return(v) => {
                if let Some(e) = v {
                    self.expr(e, Use::Consume);
                }
                self.state.reachable = false;
            }
            StmtKind::Break => {
                let st = self.state.clone();
                if let Some(l) = self.loops.last_mut() {
                    l.breaks.push(st);
                }
                self.state.reachable = false;
            }
            StmtKind::Continue => {
                let st = self.state.clone();
                if let Some(l) = self.loops.last_mut() {
                    l.continues.push(st);
                }
                self.state.reachable = false;
            }
            StmtKind::While { cond, body } => {
                self.looped(s.span, None, |c| {
                    c.expr(cond, Use::Borrow);
                    true
                }, |c| c.block(body, Use::Borrow));
            }
            StmtKind::WhileLet { pat, scrut, body } => {
                // each iteration evaluates the scrutinee and, when it matches, runs the body
                self.looped(s.span, None, |_| true, |c| {
                    let arms = vec![ArmRef { pat, guard: None, body: ArmBody::Block(body) }];
                    c.match_like(scrut, &arms, Use::Borrow, None);
                });
            }
            StmtKind::For { id, iter, body, .. } => {
                let var = self.body.binding.get(id).copied();
                match iter {
                    ForIter::Range { start, end, .. } => {
                        self.expr(start, Use::Consume);
                        self.expr(end, Use::Consume);
                        if let Some(v) = var {
                            self.class[v as usize] = Class::Owned;
                        }
                        self.looped(s.span, None, |_| true, |c| {
                            if let Some(v) = var {
                                c.state.locals[v as usize] = St::Init;
                            }
                            c.block(body, Use::Borrow);
                        });
                    }
                    ForIter::Each(it) => {
                        // a `for` over a list that nothing else can see (the result of a call or a
                        // list literal) consumes it: each element is moved into the loop variable,
                        // which owns it. The lowering reads this decision from `Body::consuming`.
                        let temporary = matches!(it.kind, ExprKind::Call { .. } | ExprKind::MethodCall { .. } | ExprKind::List(_)) && self.place_of(it).is_none();
                        self.expr(it, if temporary { Use::Consume } else { Use::Borrow });
                        if temporary {
                            self.consuming.insert(it.id);
                        }
                        let freeze = self.place_of(it).map(|p| p.root);
                        if let Some(v) = var {
                            let t = self.body.locals[v as usize].ty.clone();
                            self.class[v as usize] = if temporary || self.is_copy(&t) { Class::Owned } else { Class::Shared };
                        }
                        self.looped(s.span, freeze.map(|r| (r, it.span)), |_| true, |c| {
                            if let Some(v) = var {
                                c.state.locals[v as usize] = St::Init;
                            }
                            c.block(body, Use::Borrow);
                        });
                    }
                }
            }
        }
    }

    /// Analyse a loop to a fixpoint. `head` runs at the start of each iteration (the condition);
    /// `body` runs the loop body. `freeze` is a variable borrowed for the duration of the loop.
    fn looped(&mut self, span: Span, freeze: Option<(LocalId, Span)>, mut head: impl FnMut(&mut Self) -> bool, mut body: impl FnMut(&mut Self)) {
        let entry = self.state.clone();
        let mut head_state = entry.clone();
        let mut exit = None;
        let mut breaks = Vec::new();
        for _ in 0..4 {
            self.state = head_state.clone();
            head(self);
            exit = Some(self.state.clone());
            self.loops.push(LoopCtx { breaks: Vec::new(), continues: Vec::new(), span });
            let flen = self.frozen.len();
            if let Some((r, fs)) = freeze {
                self.frozen.push((r, fs, "`for` loop", Vec::new()));
            }
            body(self);
            self.frozen.truncate(flen);
            let ctx = self.loops.pop().unwrap();
            let mut next = entry.join(&self.state);
            for c in &ctx.continues {
                next = next.join(c);
            }
            breaks = ctx.breaks;
            if next == head_state {
                break;
            }
            head_state = next;
        }
        let mut after = exit.unwrap_or(entry);
        after.reachable = true;
        for b in &breaks {
            after = after.join(b);
        }
        self.state = after;
    }
}

enum ArmBody<'x> {
    Expr(&'x Expr),
    Block(&'x Block),
}

struct ArmRef<'x> {
    pat: &'x Pattern,
    guard: Option<&'x Expr>,
    body: ArmBody<'x>,
}
