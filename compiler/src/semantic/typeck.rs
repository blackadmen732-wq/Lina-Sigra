// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Type checking of function bodies.
//!
//! Local type inference by unification: every expression gets a type, possibly an inference
//! variable that later constraints resolve. Calls are checked against signatures (arity, `mut`
//! markers, generic bounds, effects); patterns against the matched type; matches for
//! exhaustiveness. Results go into a [`Body`] per function, keyed by AST node ids.

use std::collections::HashMap;

use crate::diag::{Diagnostic, Diags, Span};
use crate::frontend::ast::*;
use crate::semantic::builtins::{self, Builtin};
use crate::semantic::collect::{resolve_type, suggest_name};
use crate::semantic::exhaustive;
use crate::semantic::types::*;

pub fn check_all(prog: &mut Program, diags: &mut Diags) {
    let ids: Vec<FnId> = (0..prog.fns.len() as FnId).filter(|id| prog.func(*id).is_user()).collect();
    for id in ids {
        let body = FnChecker::new(prog, diags, id).check();
        prog.bodies.insert(id, body);
    }
}

#[derive(Clone, Debug)]
enum PathRes {
    Module(ModId),
    Adt(AdtId),
    Builtin(BuiltinTy),
    Fn(FnId),
    Const(ConstId),
    Variant(AdtId, u32),
    Error,
}

struct PendingMatch {
    span: Span,
    scrut_ty: Ty,
    arms: Vec<(Pattern, bool)>,
}

struct FnChecker<'a> {
    prog: &'a Program,
    diags: &'a mut Diags,
    fid: FnId,
    module: ModId,
    generics: Vec<GenericDef>,
    self_ty: Option<Ty>,
    ret: Ty,
    effects: Vec<String>,
    in_contract: bool,
    body: Body,
    scopes: Vec<Vec<(String, LocalId)>>,
    vars: Vec<Option<Ty>>,
    loop_depth: u32,
    obligations: Vec<(Ty, Bounds, Span)>,
    matches: Vec<PendingMatch>,
    missing_effects: HashMap<String, Span>,
    /// The `unsafe` block being checked: the effects it states, and whether anything in it
    /// needs it to be unsafe.
    unsafe_scope: Option<UnsafeScope>,
}

struct UnsafeScope {
    effects: Vec<String>,
    span: Span,
    /// Where a missing effect can be added to the block's `uses` clause.
    insert_at: Span,
    has_uses: bool,
    needed: bool,
    /// Effects performed inside that the block does not state, with the first call of each.
    missing: Vec<(String, String, Span)>,
}

impl<'a> FnChecker<'a> {
    fn new(prog: &'a Program, diags: &'a mut Diags, fid: FnId) -> Self {
        let f = prog.func(fid);
        FnChecker {
            prog,
            diags,
            fid,
            module: f.module,
            generics: f.generics.clone(),
            // methods use their receiver type; static functions in an `impl` still know `Self`
            self_ty: f.self_ty().or_else(|| match f.owner {
                Some(Owner::Adt(id)) => Some(Ty::Adt(id, (0..f.impl_generics as u32).map(Ty::Param).collect())),
                _ => None,
            }),
            ret: f.ret.clone(),
            effects: f.effects.clone(),
            in_contract: false,
            body: Body::default(),
            scopes: vec![Vec::new()],
            vars: Vec::new(),
            loop_depth: 0,
            obligations: Vec::new(),
            matches: Vec::new(),
            missing_effects: HashMap::new(),
            unsafe_scope: None,
        }
    }

    /// An operation the compiler cannot check: it must be inside an `unsafe` block.
    fn require_unsafe(&mut self, span: Span, what: &str) {
        match &mut self.unsafe_scope {
            Some(s) => s.needed = true,
            None => self.err(
                Diagnostic::error("E0610", span, format!("{} needs an `unsafe` block", what))
                    .help("wrap it in `unsafe { ... }`, and list the effects of what happens inside with `unsafe uses ... { ... }`"),
            ),
        }
    }

    /// `unsafe [uses effects] { block }`: the block states its effects; what happens inside is
    /// checked against them, and they count against the function's own `uses` clause.
    fn check_unsafe(&mut self, e: &Expr, effects: &[EffectRef], block: &Block, expected: Option<Option<&Ty>>) -> Ty {
        let mut stated: Vec<String> = Vec::new();
        for eff in effects {
            let name = eff.name();
            if !KNOWN_EFFECTS.contains(&name.as_str()) {
                self.err(Diagnostic::error("E0602", eff.span, format!("unknown effect `{}`", name)).help(format!("known effects: {}", KNOWN_EFFECTS.join(", "))));
                continue;
            }
            if !effects_cover(&self.effects, &name) {
                self.missing_effects.entry(name.clone()).or_insert(eff.span);
            }
            self.body.used_effects.push(name.clone());
            stated.push(name);
        }
        let insert_at = match effects.last() {
            Some(last) => Span::new(last.span.file, last.span.hi, last.span.hi),
            None => Span::new(e.span.file, e.span.lo + 6, e.span.lo + 6),
        };
        let outer = self.unsafe_scope.replace(UnsafeScope { effects: stated, span: e.span, insert_at, has_uses: !effects.is_empty(), needed: false, missing: Vec::new() });
        let t = match expected {
            Some(exp) => self.check_block(block, Some(exp)),
            None => self.check_block(block, None),
        };
        let scope = std::mem::replace(&mut self.unsafe_scope, outer);
        if let Some(s) = scope {
            // one diagnostic per effect the block does not state; the first fixes them all
            let names: Vec<String> = s.missing.iter().map(|(e, _, _)| e.clone()).collect();
            let mut list = s.effects.clone();
            list.extend(names.iter().cloned());
            for (k, (eff, callee, span)) in s.missing.iter().enumerate() {
                let mut d = Diagnostic::error("E0601", *span, format!("`{}` performs `{}`, which its `unsafe` block does not state", callee, eff)).help(format!("state it: `unsafe uses {} {{ ... }}`", list.join(", ")));
                if k == 0 {
                    let text = if s.has_uses { format!(", {}", names.join(", ")) } else { format!(" uses {}", names.join(", ")) };
                    d = d.fix(s.insert_at, text, format!("add `{}` to the block's `uses`", names.join("`, `")));
                }
                self.err(d);
            }
            if !s.needed {
                self.err(Diagnostic::warning("W0610", s.span, "this `unsafe` block does nothing unsafe").help("remove `unsafe`: the code inside is checked like any other"));
            }
            if s.needed {
                if let Some(o) = &mut self.unsafe_scope {
                    o.needed = true;
                }
            }
        }
        t
    }

    fn err(&mut self, d: Diagnostic) {
        // the same error at the same place is reported once (an expression checked against its
        // expected type, then the binding checked against it again)
        if self.diags.list.iter().any(|x| x.code == d.code && x.span == d.span && x.message == d.message) {
            return;
        }
        self.diags.push(d);
    }

    fn show(&self, t: &Ty) -> String {
        let r = self.resolve(t);
        self.prog.display(&r, &self.generics)
    }

    // ----- inference variables -------------------------------------------------------------

    fn fresh(&mut self) -> Ty {
        self.vars.push(None);
        Ty::Var(self.vars.len() as u32 - 1)
    }

    fn shallow(&self, t: &Ty) -> Ty {
        let mut t = t.clone();
        while let Ty::Var(v) = t {
            match &self.vars[v as usize] {
                Some(b) => t = b.clone(),
                None => return t,
            }
        }
        t
    }

    fn resolve(&self, t: &Ty) -> Ty {
        match self.shallow(t) {
            Ty::List(e) => Ty::list(self.resolve(&e)),
            Ty::Map(k, v) => Ty::map(self.resolve(&k), self.resolve(&v)),
            Ty::Set(e) => Ty::set(self.resolve(&e)),
            Ty::Ptr(e) => Ty::ptr(self.resolve(&e)),
            Ty::CFn(ps, r) => Ty::CFn(ps.iter().map(|p| self.resolve(p)).collect(), Box::new(self.resolve(&r))),
            Ty::Fn(ps, r) => Ty::Fn(ps.iter().map(|p| self.resolve(p)).collect(), Box::new(self.resolve(&r))),
            Ty::Adt(id, args) => Ty::Adt(id, args.iter().map(|a| self.resolve(a)).collect()),
            other => other,
        }
    }

    fn occurs(&self, v: u32, t: &Ty) -> bool {
        match self.shallow(t) {
            Ty::Var(w) => w == v,
            Ty::List(e) | Ty::Set(e) | Ty::Ptr(e) => self.occurs(v, &e),
            Ty::Map(k, x) => self.occurs(v, &k) || self.occurs(v, &x),
            Ty::CFn(ps, r) | Ty::Fn(ps, r) => ps.iter().any(|p| self.occurs(v, p)) || self.occurs(v, &r),
            Ty::Adt(_, args) => args.iter().any(|a| self.occurs(v, a)),
            _ => false,
        }
    }

    fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let a = self.shallow(a);
        let b = self.shallow(b);
        match (&a, &b) {
            (Ty::Error, _) | (_, Ty::Error) => true,
            (Ty::Never, _) | (_, Ty::Never) => {
                if let Ty::Var(v) = a {
                    self.vars[v as usize] = Some(Ty::Never);
                } else if let Ty::Var(v) = b {
                    self.vars[v as usize] = Some(Ty::Never);
                }
                true
            }
            (Ty::Var(x), Ty::Var(y)) if x == y => true,
            (Ty::Var(v), t) | (t, Ty::Var(v)) => {
                if self.occurs(*v, t) {
                    return false;
                }
                self.vars[*v as usize] = Some(t.clone());
                true
            }
            (Ty::List(x), Ty::List(y)) | (Ty::Set(x), Ty::Set(y)) | (Ty::Ptr(x), Ty::Ptr(y)) => self.unify(x, y),
            (Ty::Map(k1, v1), Ty::Map(k2, v2)) => {
                let k = self.unify(k1, k2);
                k && self.unify(v1, v2)
            }
            (Ty::Adt(i, xs), Ty::Adt(j, ys)) => i == j && xs.len() == ys.len() && xs.iter().zip(ys.iter()).all(|(x, y)| self.unify(x, y)),
            (Ty::CFn(p1, r1), Ty::CFn(p2, r2)) | (Ty::Fn(p1, r1), Ty::Fn(p2, r2)) => p1.len() == p2.len() && p1.iter().zip(p2.iter()).all(|(x, y)| self.unify(x, y)) && self.unify(r1, r2),
            (x, y) => x == y,
        }
    }

    /// Unify `found` with `expected`, reporting E0401 at `span` on failure.
    fn expect_ty(&mut self, found: &Ty, expected: &Ty, span: Span) {
        if !self.unify(found, expected) {
            let (f, e) = (self.show(found), self.show(expected));
            let mut d = Diagnostic::error("E0401", span, format!("mismatched types: expected `{}`, found `{}`", e, f)).label(format!("this is `{}`", f));
            let (fs, es) = (self.shallow(found), self.shallow(expected));
            // the source text of the value, in parentheses unless it is one operand already
            let text = self.prog.sources.text(span).to_string();
            let simple = !text.contains('\n') && (text.chars().all(|c| c == '_' || c == '.' || c.is_ascii_alphanumeric()) || (text.ends_with(')') && !text.contains(' ')) || (text.starts_with('"') && text.ends_with('"')));
            let operand = if simple { text.clone() } else { format!("({})", text) };
            let one_line = !text.contains('\n') && !text.is_empty();
            match (&fs, &es) {
                (Ty::Int, Ty::Float) => {
                    d = d.help("write a Float literal like `1.0`, or convert with `.to_float()`");
                    if one_line {
                        let fixed = if text.bytes().all(|b| b.is_ascii_digit()) { format!("{}.0", text) } else { format!("{}.to_float()", operand) };
                        d = d.fix(span, fixed.clone(), format!("write `{}`", fixed));
                    }
                }
                (Ty::Float, Ty::Int) => d = d.help("convert with `.to_int()` (truncates toward zero)"),
                (Ty::Int | Ty::Float | Ty::Prim(_) | Ty::Bool, Ty::Str) => {
                    d = d.help("format it with `.to_string()` or `f\"{x}\"`");
                    if one_line {
                        d = d.fix(span, format!("{}.to_string()", operand), "convert it with `.to_string()`");
                    }
                }
                (Ty::List(el), Ty::Str) if matches!(self.shallow(el), Ty::Str) && one_line => {
                    // Rust's `.collect::<String>()` of pieces
                    d = d.help("a list of strings becomes one string with `.join(sep)`").fix(span, format!("{}.join(\"\")", operand), "join the pieces with `.join(\"\")`");
                }
                (Ty::Adt(o, args), _) if *o == self.prog.option && !matches!(es, Ty::Adt(..)) && args.len() == 1 && self.shallow(&args[0]) == es && one_line => {
                    // `let n: Int = s.parse_int()`
                    d = d.help("this is an `Option`; take the value out with `match`, `if let`, `.unwrap_or(..)` or `?`; `.unwrap()` stops the program on `None`").fix(span, format!("{}.unwrap()", operand), "take the value with `.unwrap()`");
                }
                (_, Ty::Adt(o, args)) if *o == self.prog.option && args.len() == 1 && self.shallow(&args[0]) == fs && !matches!(fs, Ty::Error | Ty::Var(_)) && one_line => {
                    // `return x` in a function that returns `Option<Int>`
                    d = d.help("an `Option` holds a value as `Some(x)`").fix(span, format!("Some({})", text), "wrap it in `Some`");
                }
                (Ty::Int | Ty::Float | Ty::Prim(_), Ty::Int | Ty::Float | Ty::Prim(_)) => {
                    let to = match &es {
                        Ty::Int => "int",
                        Ty::Float => "float",
                        Ty::Prim(p) => p.method(),
                        _ => unreachable!(),
                    };
                    d = d.help(format!("numbers never convert implicitly; convert with `.to_{}()` (stops the program if the value does not fit) or `.try_to_{}()` (gives an `Option`)", to, to));
                }
                (Ty::Adt(o, _), _) if *o == self.prog.option && !matches!(es, Ty::Adt(..)) => d = d.help("this is an `Option`; take the value out with `match`, `if let`, `.unwrap_or(..)` or `?`"),
                (Ty::Adt(r, _), _) if *r == self.prog.result && !matches!(es, Ty::Adt(..)) => d = d.help("this is a `Result`; handle the error with `match` or propagate it with `?`"),
                _ => {}
            }
            self.err(d);
        }
    }

    fn join(&mut self, a: Ty, b: Ty, span: Span) -> Ty {
        let (sa, sb) = (self.shallow(&a), self.shallow(&b));
        if sa == Ty::Never {
            return b;
        }
        if sb == Ty::Never {
            return a;
        }
        self.expect_ty(&b, &a, span);
        a
    }

    // ----- scopes --------------------------------------------------------------------------

    fn declare(&mut self, name: &str, ty: Ty, kind: LocalKind, span: Span) -> LocalId {
        self.body.locals.push(LocalDef { name: name.to_string(), ty, kind, span });
        let id = self.body.locals.len() as LocalId - 1;
        self.scopes.last_mut().unwrap().push((name.to_string(), id));
        id
    }

    fn lookup(&self, name: &str) -> Option<LocalId> {
        for s in self.scopes.iter().rev() {
            for (n, id) in s.iter().rev() {
                if n == name {
                    return Some(*id);
                }
            }
        }
        None
    }

    fn record(&mut self, id: NodeId, t: &Ty) {
        self.body.expr_ty.insert(id, t.clone());
    }

    // ----- entry ---------------------------------------------------------------------------

    fn check(mut self) -> Body {
        let decl = self.prog.fn_decl(self.fid).expect("user function has a declaration").clone();
        let f = self.prog.func(self.fid).clone();
        let mut pi = 0;
        for p in &decl.params {
            let lid = if p.ty.is_none() {
                let t = self.self_ty.clone().unwrap_or(Ty::Error);
                self.declare("self", t, LocalKind::SelfParam(p.mode), p.name.span)
            } else {
                let t = f.params.get(pi).map(|x| x.ty.clone()).unwrap_or(Ty::Error);
                pi += 1;
                self.declare(&p.name.name, t, LocalKind::Param(p.mode), p.name.span)
            };
            self.body.binding.insert(p.id, lid);
            self.body.params.push(lid);
        }
        // contracts
        let saved = std::mem::take(&mut self.effects);
        self.in_contract = true;
        for r in &decl.requires {
            self.check_cond(r);
        }
        if !decl.ensures.is_empty() {
            self.scopes.push(Vec::new());
            let ret = self.ret.clone();
            let lid = self.declare("result", ret, LocalKind::Result, decl.span);
            self.body.result_local = Some(lid);
            for e in &decl.ensures {
                self.check_cond(e);
            }
            self.scopes.pop();
        }
        self.in_contract = false;
        self.effects = saved;

        let body = decl.body.as_ref().expect("body");
        if self.ret == Ty::Unit {
            self.check_block(body, None);
        } else {
            let ret = self.ret.clone();
            let t = self.check_block(body, Some(Some(&ret)));
            let _ = t;
        }
        self.finish(&decl);
        self.body
    }

    fn finish(&mut self, decl: &FnDecl) {
        // missing effects: one diagnostic per effect, with a fix that adds it to the signature
        let mut missing: Vec<(String, Span)> = self.missing_effects.drain().collect();
        missing.sort_by_key(|(_, s)| s.lo);
        let f = self.prog.func(self.fid);
        let mut all: Vec<String> = f.effects.clone();
        for (e, _) in &missing {
            all.push(e.clone());
        }
        // one fix adds every missing effect, so that applying all fixes gives one `uses` clause
        let names: Vec<String> = missing.iter().map(|(e, _)| e.clone()).collect();
        let insert_at = Span::new(decl.span.file, decl.span.hi, decl.span.hi);
        let replacement = if f.effects.is_empty() { format!(" uses {}", names.join(", ")) } else { format!(", {}", names.join(", ")) };
        for (k, (eff, span)) in missing.iter().enumerate() {
            let clause = all.join(", ");
            let mut d = Diagnostic::error("E0601", *span, format!("`{}` performs the effect `{}`, which its signature does not declare", f.name, eff))
                .label(format!("needs `{}`", eff))
                .secondary(decl.span, "declared here")
                .help(format!("declare it: `uses {}`", clause));
            if k == 0 {
                d = d.fix(insert_at, replacement.clone(), format!("add `{}` to the signature", names.join("`, `")));
            }
            self.err(d);
        }
        // pending exhaustiveness checks, now that types are known
        let pending = std::mem::take(&mut self.matches);
        for m in pending {
            let ty = self.resolve(&m.scrut_ty);
            if ty.has_vars() || ty.is_error() {
                continue;
            }
            let rows: Vec<exhaustive::Pat> = m
                .arms
                .iter()
                .filter(|(_, guarded)| !guarded)
                .map(|(p, _)| {
                    let res = &self.body.res;
                    exhaustive::lower(p, &|q: &Pattern| match res.get(&q.id) {
                        Some(Res::Variant { variant, .. }) => Some(*variant),
                        _ => None,
                    })
                })
                .collect();
            if let Some(w) = exhaustive::missing(self.prog, &ty, rows) {
                let d = Diagnostic::error("E0408", m.span, format!("non-exhaustive match: `{}` is not covered", w))
                    .label(format!("pattern `{}` not covered", w))
                    .help(format!("add an arm for `{}`, or a final `_ => ...` arm", w));
                self.err(d);
            }
        }
        // bounds
        let obligations = std::mem::take(&mut self.obligations);
        for (t, b, span) in obligations {
            let t = self.resolve(&t);
            if t.has_vars() {
                continue;
            }
            if !self.prog.satisfies(&t, b, &self.generics) {
                let names = b.names().join(" + ");
                let mut d = Diagnostic::error("E0409", span, format!("`{}` does not satisfy `{}`", self.prog.display(&t, &self.generics), names));
                if let Ty::Param(i) = t {
                    let g = &self.generics[i as usize];
                    d = d.help(format!("require it in the signature: `{}: {}`", g.name, names));
                }
                self.err(d);
            }
        }
        // resolve every recorded type; report what could not be inferred
        let mut reported = false;
        for i in 0..self.body.locals.len() {
            let t = self.resolve(&self.body.locals[i].ty);
            if t.has_vars() && !reported {
                let l = &self.body.locals[i];
                let d = Diagnostic::error("E0404", l.span, format!("cannot infer the type of `{}`", l.name))
                    .label(format!("type is `{}`", self.prog.display(&t, &self.generics)))
                    .help(format!("annotate it, for example `let {}: List<Int> = []`", l.name));
                self.err(d);
                reported = true;
            }
            self.body.locals[i].ty = erase_vars(t);
        }
        let ids: Vec<NodeId> = self.body.expr_ty.keys().copied().collect();
        for id in ids {
            let t = self.resolve(&self.body.expr_ty[&id]);
            self.body.expr_ty.insert(id, erase_vars(t));
        }
        let res_ids: Vec<NodeId> = self.body.res.keys().copied().collect();
        for id in res_ids {
            let r = self.body.res[&id].clone();
            let fix = |me: &Self, ts: &[Ty]| ts.iter().map(|t| erase_vars(me.resolve(t))).collect::<Vec<_>>();
            let new = match r {
                Res::Fn { id: f, targs } => Res::Fn { id: f, targs: fix(self, &targs) },
                Res::Method { id: f, targs } => Res::Method { id: f, targs: fix(self, &targs) },
                Res::Variant { adt, variant, targs } => Res::Variant { adt, variant, targs: fix(self, &targs) },
                Res::Struct { adt, targs } => Res::Struct { adt, targs: fix(self, &targs) },
                other => other,
            };
            self.body.res.insert(id, new);
        }
        self.body.used_effects.sort();
        self.body.used_effects.dedup();
        self.body.calls.sort();
        self.body.calls.dedup();
    }

    // ----- statements and blocks -----------------------------------------------------------

    /// `mode`: `None` for a statement block; `Some(expected)` when the block must produce a value.
    fn check_block(&mut self, b: &Block, mode: Option<Option<&Ty>>) -> Ty {
        self.scopes.push(Vec::new());
        let mut diverges = false;
        let n = b.stmts.len();
        let mut result = Ty::Unit;
        let mut tail_done = false;
        for (i, s) in b.stmts.iter().enumerate() {
            let last = i + 1 == n;
            if let (true, Some(exp), StmtKind::Expr(e)) = (last, mode, &s.kind) {
                let t = self.check_expr(e, exp);
                result = if diverges { Ty::Never } else { t };
                tail_done = true;
            } else {
                let t = self.check_stmt(s);
                if self.shallow(&t) == Ty::Never {
                    diverges = true;
                }
            }
        }
        if let Some(exp) = mode {
            if !tail_done {
                if diverges {
                    result = Ty::Never;
                } else {
                    let unit_ok = exp.map_or(false, |e| self.shallow(e) == Ty::Unit);
                    if !unit_ok {
                        let want = exp.map(|e| self.show(e)).unwrap_or_else(|| "a value".into());
                        let end = Span::new(b.span.file, b.span.hi.saturating_sub(1), b.span.hi);
                        let mut d = Diagnostic::error("E0410", end, format!("this block must produce `{}`, but it can end without a value", want)).label("the block ends here");
                        if let Some(last) = b.stmts.last() {
                            d = d.secondary(last.span, "the last statement does not produce a value");
                        }
                        d = d.help("end the block with an expression, or `return` a value on every path");
                        self.err(d);
                        result = Ty::Error;
                    } else {
                        result = Ty::Unit;
                    }
                }
            }
        } else {
            result = if diverges { Ty::Never } else { Ty::Unit };
        }
        self.scopes.pop();
        result
    }

    fn check_cond(&mut self, e: &Expr) {
        let t = self.check_expr(e, None);
        let s = self.shallow(&t);
        match s {
            Ty::Bool | Ty::Never | Ty::Error => {}
            Ty::Var(_) => {
                self.unify(&t, &Ty::Bool);
            }
            other => {
                let shown = self.prog.display(&other, &self.generics);
                let mut d = Diagnostic::error("E0407", e.span, format!("condition must be `Bool`, found `{}`", shown)).label(format!("this is `{}`", shown));
                d = match other {
                    Ty::Int | Ty::Float => d.help("Sigra has no truthiness: compare explicitly, e.g. `x != 0`"),
                    Ty::Str | Ty::List(_) | Ty::Map(..) | Ty::Set(_) => d.help("Sigra has no truthiness: write `!x.is_empty()`"),
                    Ty::Adt(o, _) if o == self.prog.option => d.help("test for a value with `x.is_some()`, or bind it with `if let Some(v) = x`"),
                    _ => d,
                };
                self.err(d);
            }
        }
    }

    fn check_stmt(&mut self, s: &Stmt) -> Ty {
        match &s.kind {
            StmtKind::Let { id, name, mutable, ty, init } => {
                let declared = ty.as_ref().map(|te| resolve_type(self.prog, self.diags, te, self.module, &self.generics, self.self_ty.as_ref()));
                let t = self.check_expr(init, declared.as_ref());
                let lt = declared.unwrap_or_else(|| t.clone());
                let kind = if *mutable { LocalKind::Var } else { LocalKind::Let };
                let lid = self.declare(&name.name, lt, kind, name.span);
                self.body.binding.insert(*id, lid);
                if self.shallow(&t) == Ty::Never {
                    Ty::Never
                } else {
                    Ty::Unit
                }
            }
            StmtKind::Assign { target, op, value } => {
                let tt = self.check_expr(target, None);
                if let ExprKind::Name(n) = &target.kind {
                    if self.lookup(&n.name).is_none() {
                        // an unknown name is already reported; a function or a constant is not a variable
                        if !matches!(self.shallow(&tt), Ty::Error) {
                            self.err(Diagnostic::error("E0205", target.span, format!("cannot assign to `{}`: it is not a variable", n.name)).help("declare a variable with `var name = value`"));
                        }
                        self.check_expr(value, None);
                        return Ty::Unit;
                    }
                }
                match op {
                    None => {
                        let vt = self.check_expr(value, Some(&tt));
                        if self.shallow(&vt) == Ty::Never {
                            return Ty::Never;
                        }
                    }
                    Some(o) => {
                        let ts = self.shallow(&tt);
                        match (o, &ts) {
                            (BinOp::Add, Ty::Str) => {
                                self.check_expr(value, Some(&Ty::Str));
                            }
                            (_, Ty::Int) | (_, Ty::Float) => {
                                self.check_expr(value, Some(&ts));
                            }
                            (o, Ty::Prim(p)) => {
                                self.check_expr(value, Some(&ts));
                                if p.is_float() && matches!(o, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr) {
                                    self.err(Diagnostic::error("E0403", s.span, format!("`{}=` does not apply to `Float32`", o.symbol())));
                                }
                            }
                            (_, Ty::Error) => {
                                self.check_expr(value, None);
                            }
                            _ => {
                                self.check_expr(value, None);
                                let shown = self.show(&tt);
                                self.err(Diagnostic::error("E0403", s.span, format!("`{}=` does not apply to `{}`", o.symbol(), shown)).help("compound assignment works on Int and Float; `+=` also appends to a String"));
                            }
                        }
                    }
                }
                Ty::Unit
            }
            StmtKind::Expr(e) => self.check_expr_stmt(e),
            StmtKind::Return(v) => {
                if self.in_contract {
                    self.err(Diagnostic::error("E0410", s.span, "`return` is not allowed in a contract"));
                    return Ty::Never;
                }
                let ret = self.ret.clone();
                match v {
                    Some(e) => {
                        self.check_expr(e, Some(&ret));
                    }
                    None => {
                        if self.shallow(&ret) != Ty::Unit {
                            let shown = self.show(&ret);
                            self.err(Diagnostic::error("E0401", s.span, format!("this function returns `{}`, so `return` needs a value", shown)));
                        }
                    }
                }
                Ty::Never
            }
            StmtKind::Break | StmtKind::Continue => {
                if self.loop_depth == 0 {
                    let w = if matches!(s.kind, StmtKind::Break) { "break" } else { "continue" };
                    self.err(Diagnostic::error("E0411", s.span, format!("`{}` outside of a loop", w)));
                }
                Ty::Never
            }
            StmtKind::While { cond, body } => {
                self.check_cond(cond);
                self.loop_depth += 1;
                self.check_block(body, None);
                self.loop_depth -= 1;
                Ty::Unit
            }
            StmtKind::WhileLet { pat, scrut, body } => {
                let st = self.check_expr(scrut, None);
                self.scopes.push(Vec::new());
                let mut names = Vec::new();
                self.check_pattern(pat, &st, &mut names);
                self.loop_depth += 1;
                self.check_block(body, None);
                self.loop_depth -= 1;
                self.scopes.pop();
                Ty::Unit
            }
            StmtKind::For { id, var, iter, body } => {
                let elem = match iter {
                    ForIter::Range { start, end, .. } => {
                        self.check_expr(start, Some(&Ty::Int));
                        self.check_expr(end, Some(&Ty::Int));
                        Ty::Int
                    }
                    ForIter::Each(e) => {
                        let t = self.check_expr(e, None);
                        match self.shallow(&t) {
                            Ty::List(el) => *el,
                            Ty::Error | Ty::Never => Ty::Error,
                            Ty::Var(_) => {
                                let el = self.fresh();
                                self.unify(&t, &Ty::list(el.clone()));
                                el
                            }
                            Ty::Str => {
                                self.err(Diagnostic::error("E0412", e.span, "cannot iterate over a `String`").help("iterate over `s.split(\" \")`, `s.lines()`, or byte positions `for i in 0..s.len()` with `s.byte(i)`"));
                                Ty::Error
                            }
                            Ty::Map(..) => {
                                self.err(Diagnostic::error("E0412", e.span, "cannot iterate over a `Map` directly").help("iterate over its keys, in insertion order: `for k in m.keys() { ... m[k] ... }`"));
                                Ty::Error
                            }
                            Ty::Set(_) => {
                                self.err(Diagnostic::error("E0412", e.span, "cannot iterate over a `Set` directly").help("iterate over its values, in insertion order: `for x in s.to_list()`"));
                                Ty::Error
                            }
                            other => {
                                let shown = self.prog.display(&other, &self.generics);
                                self.err(Diagnostic::error("E0412", e.span, format!("cannot iterate over `{}`", shown)).help("`for` iterates over a `List` or a range such as `0..n`"));
                                Ty::Error
                            }
                        }
                    }
                };
                self.scopes.push(Vec::new());
                let lid = self.declare(&var.name, elem, LocalKind::ForVar, var.span);
                self.body.binding.insert(*id, lid);
                self.loop_depth += 1;
                self.check_block(body, None);
                self.loop_depth -= 1;
                self.scopes.pop();
                Ty::Unit
            }
        }
    }

    /// An expression in statement position: branch values of `if`/`match`/blocks are discarded.
    fn check_expr_stmt(&mut self, e: &Expr) -> Ty {
        let t = match &e.kind {
            ExprKind::If { cond, then, els } => {
                self.check_cond(cond);
                let t1 = self.check_block(then, None);
                let t2 = match els {
                    Some(x) => self.check_expr_stmt(x),
                    None => Ty::Unit,
                };
                if t1 == Ty::Never && t2 == Ty::Never {
                    Ty::Never
                } else {
                    Ty::Unit
                }
            }
            ExprKind::IfLet { pat, scrut, then, els } => {
                let st = self.check_expr(scrut, None);
                self.scopes.push(Vec::new());
                let mut names = Vec::new();
                self.check_pattern(pat, &st, &mut names);
                let t1 = self.check_block(then, None);
                self.scopes.pop();
                let t2 = match els {
                    Some(x) => self.check_expr_stmt(x),
                    None => Ty::Unit,
                };
                if t1 == Ty::Never && t2 == Ty::Never {
                    Ty::Never
                } else {
                    Ty::Unit
                }
            }
            ExprKind::Match { scrut, arms } => {
                let st = self.check_expr(scrut, None);
                let mut all_never = !arms.is_empty();
                for arm in arms {
                    self.scopes.push(Vec::new());
                    let mut names = Vec::new();
                    self.check_pattern(&arm.pat, &st, &mut names);
                    if let Some(g) = &arm.guard {
                        self.check_cond(g);
                    }
                    let t = self.check_expr_stmt(&arm.body);
                    if t != Ty::Never {
                        all_never = false;
                    }
                    self.scopes.pop();
                }
                self.matches.push(PendingMatch { span: scrut.span, scrut_ty: st, arms: arms.iter().map(|a| (a.pat.clone(), a.guard.is_some())).collect() });
                if all_never {
                    Ty::Never
                } else {
                    Ty::Unit
                }
            }
            ExprKind::Block(b) => self.check_block(b, None),
            ExprKind::Unsafe { effects, block } => self.check_unsafe(e, effects, block, None),
            _ => {
                // the expression keeps its own type (lowering drops an ignored owned result);
                // as a statement it produces nothing
                let t = self.check_expr(e, None);
                return if self.shallow(&t) == Ty::Never { Ty::Never } else { Ty::Unit };
            }
        };
        self.record(e.id, &t);
        t
    }

    // ----- expressions ---------------------------------------------------------------------

    fn check_expr(&mut self, e: &Expr, expected: Option<&Ty>) -> Ty {
        let t = self.check_expr_inner(e, expected);
        if let Some(exp) = expected {
            if !matches!(e.kind, ExprKind::If { .. } | ExprKind::IfLet { .. } | ExprKind::Match { .. } | ExprKind::Block(_) | ExprKind::Unsafe { .. }) {
                self.expect_ty(&t, exp, e.span);
            }
        }
        self.record(e.id, &t);
        t
    }

    fn check_expr_inner(&mut self, e: &Expr, expected: Option<&Ty>) -> Ty {
        match &e.kind {
            ExprKind::Int(v) => {
                // an integer literal takes the sized type it is expected to have
                match expected.map(|x| self.shallow(x)) {
                    Some(Ty::Prim(p)) if !p.is_float() => {
                        let (lo, hi) = p.range();
                        if *v < lo || *v > hi {
                            self.err(Diagnostic::error("E0415", e.span, format!("{} does not fit in `{}`, whose values go from {} to {}", v, p.name(), lo, hi)));
                        }
                        return Ty::Prim(p);
                    }
                    Some(Ty::Prim(Prim::F32)) => {
                        self.err(
                            Diagnostic::error("E0401", e.span, "mismatched types: expected `Float32`, found `Int`")
                                .label("this is an `Int` literal")
                                .fix(e.span, format!("{}.0", v), "write a Float literal"),
                        );
                        return Ty::Prim(Prim::F32);
                    }
                    _ => {}
                }
                if *v < i64::MIN as i128 || *v > i64::MAX as i128 {
                    self.err(Diagnostic::error("E0415", e.span, "integer literal does not fit in `Int` (64-bit, -9223372036854775808 to 9223372036854775807)"));
                }
                if let Some(exp) = expected {
                    if self.shallow(exp) == Ty::Float {
                        let fixed = format!("{}.0", v);
                        self.err(
                            Diagnostic::error("E0401", e.span, "mismatched types: expected `Float`, found `Int`")
                                .label("this is an `Int` literal")
                                .fix(e.span, fixed, "write a Float literal"),
                        );
                        return Ty::Float;
                    }
                }
                Ty::Int
            }
            ExprKind::Float(v) => match expected.map(|x| self.shallow(x)) {
                Some(Ty::Prim(Prim::F32)) => {
                    if v.is_finite() && (*v as f32).is_infinite() {
                        self.err(Diagnostic::error("E0415", e.span, format!("{:e} does not fit in `Float32`, whose largest value is about 3.4e38", v)));
                    }
                    Ty::Prim(Prim::F32)
                }
                _ => Ty::Float,
            },
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Str(_) => Ty::Str,
            ExprKind::Unit => Ty::Unit,
            ExprKind::FStr(parts) => {
                for p in parts {
                    if let FStrPart::Expr(x, spec) = p {
                        let t = self.check_expr(x, None);
                        if let crate::frontend::lexer::FSpec::Fixed(_) = spec {
                            let s = self.shallow(&t);
                            if !matches!(s, Ty::Float | Ty::Prim(Prim::F32) | Ty::Error) {
                                let shown = self.show(&t);
                                self.err(Diagnostic::error("E0414", x.span, format!("`{{x:.N}}` needs a `Float`, but this is `{}`", shown)));
                            }
                        }
                        self.obligations.push((t, Bounds::SHOW, x.span));
                    }
                }
                Ty::Str
            }
            ExprKind::Name(n) => {
                if let Some(lid) = self.lookup(&n.name) {
                    self.body.res.insert(e.id, Res::Local(lid));
                    return self.body.locals[lid as usize].ty.clone();
                }
                match self.resolve_path(e) {
                    Some(r) => self.path_value(e, r, expected),
                    None => {
                        self.unknown_name(&n.name, n.span);
                        Ty::Error
                    }
                }
            }
            ExprKind::SelfValue => match self.lookup("self") {
                Some(lid) => {
                    self.body.res.insert(e.id, Res::Local(lid));
                    self.body.locals[lid as usize].ty.clone()
                }
                None => {
                    self.err(Diagnostic::error("E0313", e.span, "`self` is only available in methods that take `self`"));
                    Ty::Error
                }
            },
            ExprKind::SelfType => {
                self.err(Diagnostic::error("E0314", e.span, "`Self` is a type, not a value").help("construct a value with `Self { ... }` or call `Self.new(...)`"));
                Ty::Error
            }
            ExprKind::Field { base, name } => {
                if let Some(r) = self.resolve_path(e) {
                    return self.path_value(e, r, expected);
                }
                let bt = self.check_expr(base, None);
                self.field_of(e, &bt, name)
            }
            ExprKind::Call { callee, args } => self.check_call(e, callee, args, expected),
            ExprKind::MethodCall { receiver, method, args } => self.check_method_call(e, receiver, method, args, expected),
            ExprKind::Index { base, index } => {
                let bt = self.check_expr(base, None);
                // a map is indexed by its key type, everything else by Int
                if let Ty::Map(k, v) = self.shallow(&bt) {
                    self.check_expr(index, Some(&k));
                    return *v;
                }
                self.check_expr(index, Some(&Ty::Int));
                match self.shallow(&bt) {
                    Ty::List(el) => *el,
                    Ty::Set(_) => {
                        self.err(Diagnostic::error("E0412", e.span, "a `Set` cannot be indexed").help("test membership with `s.contains(x)`"));
                        Ty::Error
                    }
                    Ty::Error | Ty::Never => Ty::Error,
                    Ty::Str => {
                        self.err(Diagnostic::error("E0412", e.span, "strings cannot be indexed").help("use `s.byte(i)` for a byte, or `s.slice(i, i + 1)` for a one-byte string"));
                        Ty::Error
                    }
                    Ty::Var(_) => {
                        self.err(Diagnostic::error("E0404", base.span, "the type of this value must be known before it can be indexed").help("add a type annotation"));
                        Ty::Error
                    }
                    other => {
                        let shown = self.prog.display(&other, &self.generics);
                        self.err(Diagnostic::error("E0412", e.span, format!("`{}` cannot be indexed", shown)).help("only lists and maps can be indexed: `xs[i]`, `m[key]`"));
                        Ty::Error
                    }
                }
            }
            ExprKind::Unary { op, expr } => match op {
                UnOp::Not => {
                    let t = self.check_expr(expr, None);
                    match self.shallow(&t) {
                        Ty::Bool | Ty::Error | Ty::Never => {}
                        Ty::Var(_) => {
                            self.unify(&t, &Ty::Bool);
                        }
                        other => {
                            let shown = self.prog.display(&other, &self.generics);
                            self.err(Diagnostic::error("E0403", e.span, format!("`!` needs a `Bool`, found `{}`", shown)));
                        }
                    }
                    Ty::Bool
                }
                UnOp::Neg => {
                    let t = self.check_expr(expr, expected.filter(|x| matches!(self.shallow(x), Ty::Int | Ty::Float | Ty::Prim(_))));
                    match self.shallow(&t) {
                        Ty::Int => Ty::Int,
                        Ty::Float => Ty::Float,
                        Ty::Prim(p) if p.is_signed() => Ty::Prim(p),
                        Ty::Prim(p) => {
                            self.err(Diagnostic::error("E0403", e.span, format!("`-` cannot be applied to `{}`: unsigned numbers have no negative values", p.name())).help("subtract from zero in a signed type instead, e.g. `0 - x.to_int()`"));
                            Ty::Error
                        }
                        Ty::Error | Ty::Never => Ty::Error,
                        other => {
                            let shown = self.prog.display(&other, &self.generics);
                            self.err(Diagnostic::error("E0403", e.span, format!("`-` needs an `Int` or a `Float`, found `{}`", shown)));
                            Ty::Error
                        }
                    }
                }
            },
            ExprKind::Binary { op, lhs, rhs } => self.check_binary(e, *op, lhs, rhs, expected),
            ExprKind::StructLit { path, fields } => self.check_struct_lit(e, path, fields, expected),
            ExprKind::List(items) => {
                let elem = match expected.map(|x| self.shallow(x)) {
                    Some(Ty::List(el)) => *el,
                    _ => self.fresh(),
                };
                for it in items {
                    self.check_expr(it, Some(&elem));
                }
                Ty::list(elem)
            }
            ExprKind::If { cond, then, els } => {
                self.check_cond(cond);
                let t1 = self.check_block(then, Some(expected));
                match els {
                    None => {
                        let unit_ok = expected.map_or(true, |x| self.unify(x, &Ty::Unit)) && self.unify(&t1, &Ty::Unit);
                        if !unit_ok {
                            self.err(
                                Diagnostic::error("E0410", e.span, "`if` without `else` has no value here")
                                    .help("add an `else` branch that produces a value of the same type"),
                            );
                        }
                        Ty::Unit
                    }
                    Some(x) => {
                        let hint = if self.shallow(&t1) == Ty::Never { expected.cloned() } else { Some(t1.clone()) };
                        let t2 = self.check_expr(x, hint.as_ref().or(expected));
                        if hint.is_some() {
                            // `x` was checked against `hint`, which already reported any mismatch
                            if self.shallow(&t1) == Ty::Never {
                                t2
                            } else {
                                t1
                            }
                        } else {
                            self.join(t1, t2, x.span)
                        }
                    }
                }
            }
            ExprKind::IfLet { pat, scrut, then, els } => {
                let st = self.check_expr(scrut, None);
                self.scopes.push(Vec::new());
                let mut names = Vec::new();
                self.check_pattern(pat, &st, &mut names);
                let t1 = self.check_block(then, Some(expected));
                self.scopes.pop();
                match els {
                    None => {
                        if !(expected.map_or(true, |x| self.unify(x, &Ty::Unit)) && self.unify(&t1, &Ty::Unit)) {
                            self.err(Diagnostic::error("E0410", e.span, "`if let` without `else` has no value here").help("add an `else` branch"));
                        }
                        Ty::Unit
                    }
                    Some(x) => {
                        let hint = if self.shallow(&t1) == Ty::Never { expected.cloned() } else { Some(t1.clone()) };
                        let t2 = self.check_expr(x, hint.as_ref().or(expected));
                        if hint.is_some() {
                            // `x` was checked against `hint`, which already reported any mismatch
                            if self.shallow(&t1) == Ty::Never {
                                t2
                            } else {
                                t1
                            }
                        } else {
                            self.join(t1, t2, x.span)
                        }
                    }
                }
            }
            ExprKind::Match { scrut, arms } => {
                let st = self.check_expr(scrut, None);
                let mut result: Option<Ty> = expected.cloned();
                let mut out = Ty::Never;
                for arm in arms {
                    self.scopes.push(Vec::new());
                    let mut names = Vec::new();
                    self.check_pattern(&arm.pat, &st, &mut names);
                    if let Some(g) = &arm.guard {
                        self.check_cond(g);
                    }
                    let t = self.check_expr(&arm.body, result.as_ref());
                    if self.shallow(&t) != Ty::Never {
                        if result.is_none() {
                            result = Some(t.clone());
                        }
                        // later arms are checked against `result`, which reports any mismatch
                        if self.shallow(&out) == Ty::Never {
                            out = t;
                        }
                    }
                    self.scopes.pop();
                }
                if arms.is_empty() {
                    self.err(Diagnostic::error("E0408", e.span, "a `match` needs at least one arm"));
                }
                self.matches.push(PendingMatch { span: scrut.span, scrut_ty: st, arms: arms.iter().map(|a| (a.pat.clone(), a.guard.is_some())).collect() });
                out
            }
            ExprKind::Block(b) => self.check_block(b, Some(expected)),
            ExprKind::Unsafe { effects, block } => self.check_unsafe(e, effects, block, Some(expected)),
            ExprKind::Try(inner) => {
                if self.in_contract {
                    self.err(Diagnostic::error("E0406", e.span, "`?` is not allowed in a contract"));
                }
                let t = self.check_expr(inner, None);
                let st = self.shallow(&t);
                let ret = self.shallow(&self.ret.clone());
                match (&st, &ret) {
                    (Ty::Adt(a, args), Ty::Adt(b, rargs)) if *a == self.prog.result && *b == self.prog.result => {
                        let (e1, e2) = (args[1].clone(), rargs[1].clone());
                        if !self.unify(&e1, &e2) {
                            let (x, y) = (self.show(&e1), self.show(&e2));
                            self.err(Diagnostic::error("E0406", e.span, format!("`?` propagates the error type `{}`, but this function returns errors of type `{}`", x, y)).help("convert the error with `match` before propagating it"));
                        }
                        args[0].clone()
                    }
                    (Ty::Adt(a, args), Ty::Adt(b, _)) if *a == self.prog.option && *b == self.prog.option => args[0].clone(),
                    (Ty::Error, _) | (Ty::Never, _) => Ty::Error,
                    (Ty::Adt(a, args), _) if *a == self.prog.result || *a == self.prog.option => {
                        let what = if *a == self.prog.result { "Result" } else { "Option" };
                        let shown = self.show(&ret);
                        self.err(
                            Diagnostic::error("E0406", e.span, format!("`?` can only be used in a function that returns a `{}`; this one returns `{}`", what, shown))
                                .help("handle the value with `match`, or change the function's return type"),
                        );
                        args[0].clone()
                    }
                    _ => {
                        let shown = self.show(&t);
                        self.err(Diagnostic::error("E0406", e.span, format!("`?` needs a `Result` or an `Option`, found `{}`", shown)));
                        Ty::Error
                    }
                }
            }
        }
    }

    fn unknown_name(&mut self, name: &str, span: Span) {
        let mut cands: Vec<String> = self.scopes.iter().flatten().map(|(n, _)| n.clone()).collect();
        cands.extend(self.prog.module(self.module).items.keys().cloned());
        cands.extend(self.prog.builtin_fns.keys().cloned());
        let mut d = Diagnostic::error("E0301", span, format!("unknown name `{}`", name)).label("not found in this scope");
        if name == "result" && self.in_contract {
            d = d.help("`result` names the return value, so it is only available in `ensures` clauses");
        } else if let Some(s) = suggest_name(name, cands.iter().map(|s| s.as_str())) {
            // a one- or two-letter name is close to many others, so the guess is only a help
            d = d.help(format!("did you mean `{}`?", s));
            if name.len() > 2 {
                d = d.fix(span, s, "use the similar name");
            }
        } else if let Some(t) = collection_type_name(name) {
            // `Vec::new()` after the `::` fix, `HashMap.new()`
            d = d.help(format!("the type is `{}`: `{}.new()`", t, t)).fix(span, t, format!("use `{}`", t));
        } else if matches!(name, "null" | "nil" | "None_" | "undefined") {
            d = d.help("Sigra has no null; use `Option`: `None` or `Some(value)`");
        } else if matches!(name, "True" | "False") {
            d = d.help("booleans are `true` and `false`").fix(span, name.to_lowercase(), "use the lower-case literal");
        } else if name == "print_line" || name == "puts" || name == "echo" {
            d = d.help("print a line with `println(x)` (needs `uses console`)");
        }
        self.err(d);
    }

    fn path_value(&mut self, e: &Expr, r: PathRes, expected: Option<&Ty>) -> Ty {
        match r {
            PathRes::Const(c) => {
                self.body.res.insert(e.id, Res::Const(c));
                self.prog.consts[c as usize].ty.clone()
            }
            PathRes::Variant(adt, v) => {
                let a = self.prog.adt(adt);
                let var = &a.variants()[v as usize];
                if !var.fields.is_empty() {
                    let n = var.fields.len();
                    self.err(Diagnostic::error("E0402", e.span, format!("variant `{}` holds {} value{}; write `{}(...)`", var.name, n, if n == 1 { "" } else { "s" }, var.name)));
                    return Ty::Error;
                }
                let targs: Vec<Ty> = (0..a.generics.len()).map(|_| self.fresh()).collect();
                self.body.res.insert(e.id, Res::Variant { adt, variant: v, targs: targs.clone() });
                Ty::Adt(adt, targs)
            }
            PathRes::Fn(f) => {
                // a function where C expects a function pointer: a callback
                if let Some(Ty::CFn(ps, r)) = expected.map(|t| self.shallow(t)) {
                    return self.callback(e, f, &ps, &r);
                }
                self.function_value(e, f)
            }
            PathRes::Module(_) | PathRes::Adt(_) | PathRes::Builtin(_) => {
                self.err(Diagnostic::error("E0314", e.span, "this is a module or a type, not a value"));
                Ty::Error
            }
            PathRes::Error => Ty::Error,
        }
    }

    /// Resolve a path expression (`name`, `module.item`, `Type.Variant`, `Type.func`) that does
    /// not start with a local variable. `None` if it is a value expression.
    fn resolve_path(&mut self, e: &Expr) -> Option<PathRes> {
        let r = match &e.kind {
            ExprKind::Name(n) => {
                if self.lookup(&n.name).is_some() {
                    return None;
                }
                self.resolve_name(&n.name)?
            }
            ExprKind::SelfType => match &self.self_ty {
                Some(Ty::Adt(id, _)) => PathRes::Adt(*id),
                _ => {
                    self.err(Diagnostic::error("E0313", e.span, "`Self` is only available inside an `impl` block"));
                    PathRes::Error
                }
            },
            ExprKind::Field { base, name } => {
                let b = self.resolve_path(base)?;
                let r = self.path_member(b, name);
                self.body.res.insert(base.id, Res::Path);
                r
            }
            _ => return None,
        };
        Some(r)
    }

    fn resolve_name(&mut self, name: &str) -> Option<PathRes> {
        let item = self.prog.module(self.module).items.get(name).copied().or_else(|| {
            let p = self.prog.module(self.prog.prelude);
            p.items.get(name).copied().filter(|r| match r {
                ItemRef::Adt(a) => self.prog.adt(*a).is_pub,
                ItemRef::Fn(f) => self.prog.func(*f).is_pub,
                ItemRef::Const(c) => self.prog.consts[*c as usize].is_pub,
                ItemRef::Module(_) => false,
            })
        });
        if let Some(it) = item {
            return Some(match it {
                ItemRef::Fn(f) => PathRes::Fn(f),
                ItemRef::Adt(a) => PathRes::Adt(a),
                ItemRef::Const(c) => PathRes::Const(c),
                ItemRef::Module(m) => PathRes::Module(m),
            });
        }
        match name {
            "Some" => return Some(PathRes::Variant(self.prog.option, 0)),
            "None" => return Some(PathRes::Variant(self.prog.option, 1)),
            "Ok" => return Some(PathRes::Variant(self.prog.result, 0)),
            "Err" => return Some(PathRes::Variant(self.prog.result, 1)),
            "List" => return Some(PathRes::Builtin(BuiltinTy::List)),
            "Map" => return Some(PathRes::Builtin(BuiltinTy::Map)),
            "Set" => return Some(PathRes::Builtin(BuiltinTy::Set)),
            "Ptr" => return Some(PathRes::Builtin(BuiltinTy::Ptr)),
            "String" => return Some(PathRes::Builtin(BuiltinTy::Str)),
            "Int" => return Some(PathRes::Builtin(BuiltinTy::Int)),
            "Float" => return Some(PathRes::Builtin(BuiltinTy::Float)),
            "Bool" => return Some(PathRes::Builtin(BuiltinTy::Bool)),
            _ => {}
        }
        self.prog.builtin_fns.get(name).map(|f| PathRes::Fn(*f))
    }

    fn path_member(&mut self, base: PathRes, name: &Ident) -> PathRes {
        match base {
            PathRes::Error => PathRes::Error,
            PathRes::Module(m) => {
                let mi = self.prog.module(m);
                match mi.items.get(&name.name).copied() {
                    Some(it) => {
                        let (is_pub, r) = match it {
                            ItemRef::Fn(f) => (self.prog.func(f).is_pub, PathRes::Fn(f)),
                            ItemRef::Adt(a) => (self.prog.adt(a).is_pub, PathRes::Adt(a)),
                            ItemRef::Const(c) => (self.prog.consts[c as usize].is_pub, PathRes::Const(c)),
                            ItemRef::Module(_) => (false, PathRes::Error),
                        };
                        if !is_pub {
                            self.err(Diagnostic::error("E0307", name.span, format!("`{}` is private to module `{}`", name.name, mi.name)).help("mark it `pub` in that module to export it"));
                            return PathRes::Error;
                        }
                        r
                    }
                    None => {
                        let mut d = Diagnostic::error("E0301", name.span, format!("module `{}` has no item `{}`", mi.name, name.name));
                        if let Some(s) = suggest_name(&name.name, mi.items.keys().map(|k| k.as_str())) {
                            d = d.help(format!("did you mean `{}`?", s));
                        }
                        self.err(d);
                        PathRes::Error
                    }
                }
            }
            PathRes::Adt(a) => {
                let adt = self.prog.adt(a);
                if let Some(v) = adt.variants().iter().position(|v| v.name == name.name) {
                    return PathRes::Variant(a, v as u32);
                }
                if let Some(f) = self.prog.methods.get(&(a, name.name.clone())) {
                    let fd = self.prog.func(*f);
                    if !fd.is_pub && fd.module != self.module && !self.prog.module(fd.module).is_prelude {
                        self.err(Diagnostic::error("E0307", name.span, format!("`{}` is private to its module", fd.name)).help("mark it `pub` in the module that defines it"));
                    }
                    return PathRes::Fn(*f);
                }
                let mut cands: Vec<&str> = adt.variants().iter().map(|v| v.name.as_str()).collect();
                cands.extend(self.prog.methods.keys().filter(|(x, _)| *x == a).map(|(_, n)| n.as_str()));
                let code = if adt.is_enum() { "E0306" } else { "E0305" };
                let what = if adt.is_enum() { "variant or associated function" } else { "associated function" };
                let mut d = Diagnostic::error(code, name.span, format!("`{}` has no {} `{}`", adt.name, what, name.name));
                if let Some(s) = suggest_name(&name.name, cands.into_iter()) {
                    d = d.help(format!("did you mean `{}`?", s));
                }
                self.err(d);
                PathRes::Error
            }
            PathRes::Builtin(bt) => match self.prog.builtin_methods.get(&(bt, name.name.clone())) {
                Some(f) => PathRes::Fn(*f),
                None => {
                    self.err(Diagnostic::error("E0305", name.span, format!("unknown associated function `{}`", name.name)));
                    PathRes::Error
                }
            },
            PathRes::Fn(_) | PathRes::Const(_) | PathRes::Variant(..) => {
                self.err(Diagnostic::error("E0304", name.span, format!("`{}` cannot be accessed here: the left side is not a module or type", name.name)));
                PathRes::Error
            }
        }
    }

    fn field_of(&mut self, e: &Expr, bt: &Ty, name: &Ident) -> Ty {
        match self.shallow(bt) {
            Ty::Adt(id, args) => {
                let adt = self.prog.adt(id);
                match &adt.kind {
                    AdtKind::Struct(fields) => match fields.iter().position(|f| f.name == name.name) {
                        Some(i) => {
                            let f = &fields[i];
                            if adt.module != self.module && !f.is_pub && !self.prog.module(adt.module).is_prelude {
                                self.err(Diagnostic::error("E0307", name.span, format!("field `{}` of `{}` is private", name.name, adt.name)).help("mark the field `pub` to use it from other modules"));
                            }
                            self.body.res.insert(e.id, Res::Field(i as u32));
                            f.ty.subst(&args)
                        }
                        None => {
                            let mut d = Diagnostic::error("E0304", name.span, format!("`{}` has no field `{}`", adt.name, name.name));
                            if let Some(s) = suggest_name(&name.name, fields.iter().map(|f| f.name.as_str())) {
                                d = d.help(format!("did you mean `{}`?", s)).fix(name.span, s, "use the similar field");
                            } else if self.prog.methods.contains_key(&(id, name.name.clone())) {
                                d = d.help(format!("`{}` is a method: call it with `.{}()`", name.name, name.name));
                            }
                            self.err(d);
                            Ty::Error
                        }
                    },
                    AdtKind::Enum(_) => {
                        self.err(Diagnostic::error("E0304", name.span, format!("`{}` is an enum; it has no fields", adt.name)).help("use `match` to look inside an enum value"));
                        Ty::Error
                    }
                }
            }
            Ty::Error | Ty::Never => Ty::Error,
            Ty::Var(_) => {
                self.err(Diagnostic::error("E0404", e.span, "the type of this value must be known before its fields can be used").help("add a type annotation"));
                Ty::Error
            }
            other => {
                let shown = self.prog.display(&other, &self.generics);
                let mut d = Diagnostic::error("E0304", name.span, format!("`{}` has no field `{}`", shown, name.name));
                if matches!(name.name.as_str(), "len" | "length" | "size" | "count") && matches!(other, Ty::List(_) | Ty::Map(..) | Ty::Set(_) | Ty::Str) {
                    // JavaScript's `xs.length`, Go's `len` written as a field
                    d = d.help("use the method: `.len()`").fix(name.span, "len()", "call `len()`");
                }
                self.err(d);
                Ty::Error
            }
        }
    }

    // ----- calls ---------------------------------------------------------------------------

    fn check_call(&mut self, e: &Expr, callee: &Expr, args: &[Arg], expected: Option<&Ty>) -> Ty {
        let r = match &callee.kind {
            ExprKind::Name(n) => {
                if let Some(lid) = self.lookup(&n.name) {
                    let t = self.body.locals[lid as usize].ty.clone();
                    if let Ty::CFn(..) = self.shallow(&t) {
                        let t = self.check_expr(callee, None);
                        return self.call_pointer(e, &t, args, callee.span);
                    }
                    if let Ty::Fn(..) = self.shallow(&t) {
                        let t = self.check_expr(callee, None);
                        return self.call_value(e, &t, args);
                    }
                    self.err(Diagnostic::error("E0405", callee.span, format!("`{}` is a variable, not a function", n.name)));
                    self.check_args_loosely(args);
                    return Ty::Error;
                }
                match self.resolve_name(&n.name) {
                    Some(r) => r,
                    None => {
                        let mut cands: Vec<String> = self.prog.module(self.module).items.iter().filter(|(_, r)| matches!(r, ItemRef::Fn(_))).map(|(k, _)| k.clone()).collect();
                        cands.extend(self.prog.builtin_fns.keys().cloned());
                        let mut d = Diagnostic::error("E0301", n.span, format!("unknown function `{}`", n.name)).label("not found in this scope");
                        // Python's built-in functions, rewritten as the method for the argument's type
                        let tys: Vec<Ty> = args.iter().map(|a| self.check_expr(&a.expr, None)).collect();
                        let tys: Vec<Ty> = tys.iter().map(|t| self.shallow(t)).collect();
                        let format = (n.name == "format" && !args.is_empty()).then(|| self.print_args_as_fstring(args)).flatten();
                        if let Some(text) = format {
                            // Rust's `format!("x = {}", x)`, its `!` already removed
                            d = d.help("build a string with an f-string: `f\"x = {x}\"`").fix(e.span, text, "write an f-string");
                            self.err(d);
                            return Ty::Error;
                        }
                        if let Some(text) = self.python_builtin(&n.name, args, &tys) {
                            d = d.help("Sigra uses methods for this").fix(e.span, text.clone(), format!("write `{}`", text));
                            self.err(d);
                            return Ty::Error;
                        }
                        if let Some(s) = suggest_name(&n.name, cands.iter().map(|s| s.as_str())) {
                            d = d.help(format!("did you mean `{}`?", s));
                            if n.name.len() > 2 {
                                d = d.fix(n.span, s, "use the similar name");
                            }
                        } else if matches!(n.name.as_str(), "len" | "str" | "int" | "float" | "range" | "sum" | "map" | "filter") {
                            d = d.help("Sigra uses methods for this: `xs.len()`, `x.to_string()`, `s.parse_int()`, `n.to_float()`; ranges are written `0..n`");
                        }
                        self.err(d);
                        return Ty::Error;
                    }
                }
            }
            _ => {
                let t = self.check_expr(callee, None);
                if let Ty::CFn(..) = self.shallow(&t) {
                    return self.call_pointer(e, &t, args, callee.span);
                }
                if let Ty::Fn(..) = self.shallow(&t) {
                    return self.call_value(e, &t, args);
                }
                self.err(Diagnostic::error("E0405", callee.span, "this expression cannot be called"));
                self.check_args_loosely(args);
                return Ty::Error;
            }
        };
        self.body.res.insert(callee.id, Res::Path);
        self.call_path(e, r, args, callee.span, expected)
    }

    fn call_path(&mut self, e: &Expr, r: PathRes, args: &[Arg], span: Span, expected: Option<&Ty>) -> Ty {
        match r {
            PathRes::Fn(f) => {
                let fd = self.prog.func(f);
                if fd.self_mode.is_some() {
                    let name = fd.name.clone();
                    self.err(Diagnostic::error("E0305", span, format!("`{}` is a method; call it on a value: `value.{}(...)`", name, fd.ident)));
                    self.check_args_loosely(args);
                    return Ty::Error;
                }
                let n = fd.impl_generics;
                let targs: Vec<Ty> = (0..n).map(|_| self.fresh()).collect();
                let (t, targs) = self.call_fn(e, f, targs, args, span, expected);
                self.body.res.insert(e.id, Res::Fn { id: f, targs });
                t
            }
            PathRes::Variant(adt, v) => self.construct_variant(e, adt, v, args, expected),
            PathRes::Adt(a) => {
                let name = self.prog.adt(a).name.clone();
                self.err(Diagnostic::error("E0405", span, format!("`{}` is a type; create a value with `{} {{ ... }}`", name, name)));
                self.check_args_loosely(args);
                Ty::Error
            }
            PathRes::Const(_) | PathRes::Module(_) | PathRes::Builtin(_) => {
                self.err(Diagnostic::error("E0405", span, "this is not a function"));
                self.check_args_loosely(args);
                Ty::Error
            }
            PathRes::Error => {
                self.check_args_loosely(args);
                Ty::Error
            }
        }
    }

    /// `len(x)`, `str(x)`, `int(s)`, `float(n)`, `abs(x)`, `min(a, b)` and `max(a, b)` as the Sigra
    /// method call for the argument types, or None when there is no such method.
    fn python_builtin(&self, name: &str, args: &[Arg], tys: &[Ty]) -> Option<String> {
        let recv = |i: usize| -> String {
            let t = self.prog.sources.text(args[i].expr.span).to_string();
            match args[i].expr.kind {
                ExprKind::Name(_) | ExprKind::Field { .. } | ExprKind::Call { .. } | ExprKind::MethodCall { .. } | ExprKind::Index { .. } | ExprKind::Str(_) | ExprKind::List(_) | ExprKind::SelfValue => t,
                _ => format!("({})", t),
            }
        };
        let number = |t: &Ty| matches!(t, Ty::Int | Ty::Float | Ty::Prim(_));
        if args.iter().any(|a| a.is_mut || self.prog.sources.text(a.expr.span).contains('\n')) {
            return None;
        }
        Some(match (name, tys) {
            ("len", [Ty::List(_) | Ty::Map(..) | Ty::Set(_) | Ty::Str]) => format!("{}.len()", recv(0)),
            ("str", [t]) if !matches!(t, Ty::Error) => format!("{}.to_string()", recv(0)),
            ("int", [Ty::Str]) => format!("{}.trim().parse_int().unwrap()", recv(0)),
            ("int", [t]) if number(t) => format!("{}.to_int()", recv(0)),
            ("float", [Ty::Str]) => format!("{}.trim().parse_float().unwrap()", recv(0)),
            ("float", [t]) if number(t) => format!("{}.to_float()", recv(0)),
            ("abs", [Ty::Int | Ty::Float]) => format!("{}.abs()", recv(0)),
            ("min" | "max", [a, b]) if number(a) && a == b => format!("{}.{}({})", recv(0), name, self.prog.sources.text(args[1].expr.span)),
            ("min" | "max", [Ty::List(_)]) => format!("{}.{}().unwrap()", recv(0), name),
            _ => return None,
        })
    }

    fn check_args_loosely(&mut self, args: &[Arg]) {
        for a in args {
            self.check_expr(&a.expr, None);
        }
    }

    fn construct_variant(&mut self, e: &Expr, adt: AdtId, v: u32, args: &[Arg], expected: Option<&Ty>) -> Ty {
        let a = self.prog.adt(adt);
        let var = a.variants()[v as usize].clone();
        let targs: Vec<Ty> = (0..a.generics.len()).map(|_| self.fresh()).collect();
        self.take_expected_args(adt, &targs, expected);
        if var.fields.len() != args.len() {
            let n = var.fields.len();
            self.err(Diagnostic::error("E0402", e.span, format!("variant `{}` holds {} value{}, but {} were given", var.name, n, if n == 1 { "" } else { "s" }, args.len())));
            self.check_args_loosely(args);
            return Ty::Adt(adt, targs);
        }
        for (arg, f) in args.iter().zip(var.fields.iter()) {
            if arg.is_mut {
                self.err(Diagnostic::error("E0505", arg.span, "`mut` is only allowed for `mut` parameters"));
            }
            let ft = f.subst(&targs);
            self.check_expr(&arg.expr, Some(&ft));
        }
        self.body.res.insert(e.id, Res::Variant { adt, variant: v, targs: targs.clone() });
        Ty::Adt(adt, targs)
    }

    /// Check a call against a function signature. `impl_targs` are the type arguments of the
    /// owner (impl block or built-in type); fresh variables are created for the function's own
    /// generic parameters.
    fn call_fn(&mut self, e: &Expr, f: FnId, mut targs: Vec<Ty>, args: &[Arg], span: Span, expected: Option<&Ty>) -> (Ty, Vec<Ty>) {
        let fd = self.prog.func(f).clone();
        for _ in fd.impl_generics..fd.generics.len() {
            let v = self.fresh();
            targs.push(v);
        }
        // the type the call must produce can fix its type arguments before the arguments are
        // checked, so `let xs: List<Float32> = List.filled(3, 1.5)` reads 1.5 as a Float32; if it
        // does not fit, nothing is bound and the mismatch is reported after the call as usual
        if let Some(exp) = expected {
            let ret = fd.ret.subst(&targs);
            if ret.has_vars() && !self.resolve(exp).has_vars() {
                let saved = self.vars.clone();
                if !self.unify(&ret, exp) {
                    self.vars = saved;
                }
            }
        }
        for (i, g) in fd.generics.iter().enumerate() {
            if g.bounds != Bounds::default() {
                self.obligations.push((targs[i].clone(), g.bounds, span));
            }
        }
        let is_assert = fd.kind == FnKind::Builtin(Builtin::Assert);
        let arity_ok = args.len() == fd.params.len() || (is_assert && args.len() == 2);
        if !arity_ok {
            let n = fd.params.len();
            let mut d = Diagnostic::error("E0402", e.span, format!("`{}` takes {} argument{}, but {} were given", fd.name, n, if n == 1 { "" } else { "s" }, args.len()))
                .note(format!("signature: {}", self.prog.signature(f)));
            if matches!(fd.kind, FnKind::Builtin(_)) && matches!(fd.name.as_str(), "println" | "print" | "eprintln" | "eprint") && args.len() >= 2 {
                if let Some(fs) = self.print_args_as_fstring(args) {
                    let whole = Span::new(args[0].span.file, args[0].span.lo, args[args.len() - 1].span.hi);
                    d = d.help("printing takes one value; an f-string puts several values into one: `println(f\"x = {x}\")`").fix(whole, fs, "make one f-string");
                }
            }
            if matches!(fd.kind, FnKind::Builtin(_)) && matches!(fd.name.as_str(), "println" | "eprintln") && args.is_empty() && self.prog.sources.text(e.span).ends_with("()") {
                // `println()` for an empty line
                let parens = Span::new(e.span.file, e.span.hi - 2, e.span.hi);
                d = d.help("an empty line is `println(\"\")`").fix(parens, "(\"\")", "print an empty string");
            }
            self.err(d);
            self.check_args_loosely(args);
        } else {
            for (i, arg) in args.iter().enumerate() {
                let (mode, pty) = match fd.params.get(i) {
                    Some(p) => (p.mode, p.ty.subst(&targs)),
                    None => (ParamMode::Borrow, Ty::Str), // assert's message
                };
                if mode == ParamMode::Mut && !arg.is_mut {
                    let pname = fd.params[i].name.clone();
                    let at = Span::new(arg.span.file, arg.span.lo, arg.span.lo);
                    self.err(
                        Diagnostic::error("E0505", arg.span, format!("parameter `{}` of `{}` is `mut`: write `mut` before the argument", pname, fd.name))
                            .label("this argument may be modified by the call")
                            .fix(at, "mut ", "mark the argument `mut`"),
                    );
                } else if mode != ParamMode::Mut && arg.is_mut {
                    let mspan = Span::new(arg.span.file, arg.span.lo, arg.span.lo + 4);
                    self.err(Diagnostic::error("E0505", arg.span, "`mut` is only allowed for arguments to `mut` parameters").fix(mspan, "", "remove `mut`"));
                }
                self.check_expr(&arg.expr, Some(&pty));
            }
        }
        // raw pointers: reading or writing through one, or handing one to foreign code, is unsafe
        if let FnKind::Builtin(b) = fd.kind {
            if b.is_unsafe() {
                self.require_unsafe(span, &format!("`{}` reads or writes memory through a raw pointer, which", fd.ident));
            }
            if matches!(b, Builtin::PtrRead | Builtin::PtrWrite | Builtin::PtrReadAt | Builtin::PtrWriteAt | Builtin::PtrOffset) {
                if let Ty::Adt(a, _) = self.shallow(&targs[0]) {
                    if self.prog.adt(a).opaque {
                        let name = self.prog.adt(a).name.clone();
                        self.err(Diagnostic::error("E0401", span, format!("`{}` is an opaque C type: its size is unknown, so it cannot be read, written or stepped over", name)));
                    }
                }
            }
            if b == Builtin::PtrReadString && !matches!(self.shallow(&targs[0]), Ty::Prim(Prim::I8) | Ty::Prim(Prim::U8) | Ty::Error | Ty::Var(_)) {
                let shown = self.show(&targs[0]);
                self.err(Diagnostic::error("E0401", span, format!("`read_string` reads C characters, so it needs a `Ptr<Int8>` or `Ptr<UInt8>`, not a `Ptr<{}>`", shown)));
            }
        }
        if matches!(fd.kind, FnKind::Extern(..)) && fd.params.iter().any(|p| matches!(p.ty, Ty::Ptr(_))) {
            self.require_unsafe(span, &format!("calling `{}`, a foreign function that takes a raw pointer,", fd.name));
        }
        self.use_effects(&fd, span);
        self.body.calls.push(f);
        self.body.call_sites.push((f, span));
        if fd.kind == FnKind::Builtin(Builtin::ListJoin) {
            let el = targs[0].clone();
            if !self.unify(&el, &Ty::Str) {
                let shown = self.show(&el);
                self.err(Diagnostic::error("E0401", span, format!("`join` needs a `List<String>`, but the elements are `{}`", shown)).help("convert the elements first, e.g. with `.to_string()`"));
            }
        }
        if fd.kind == FnKind::Builtin(Builtin::ListSum) {
            let el = targs[0].clone();
            if !matches!(self.resolve(&el), Ty::Int | Ty::Float) && !self.unify(&el, &Ty::Int) {
                let shown = self.show(&el);
                self.err(Diagnostic::error("E0401", span, format!("`sum` needs a `List<Int>` or a `List<Float>`, but the elements are `{}`", shown)).help("add the values in a `for` loop"));
            }
        }
        (fd.ret.subst(&targs), targs)
    }

    /// The effects of `fd`, called (or handed to C as a callback) at `span`: checked against the
    /// enclosing `unsafe` block's statement, or else the function's `uses` clause.
    fn use_effects(&mut self, fd: &FnDef, span: Span) {
        for eff in &fd.effects {
            if self.in_contract {
                self.err(Diagnostic::error("E0601", span, format!("contracts must be pure, but `{}` performs `{}`", fd.name, eff)).help("a contract may only call functions without effects"));
                continue;
            }
            // inside an `unsafe` block, the block's own statement of its effects is checked
            if let Some(scope) = &mut self.unsafe_scope {
                if !effects_cover(&scope.effects, eff) && !scope.missing.iter().any(|(e, _, _)| e == eff) {
                    scope.missing.push((eff.clone(), fd.name.clone(), span));
                }
                self.body.used_effects.push(eff.clone());
                continue;
            }
            if !effects_cover(&self.effects, eff) {
                self.missing_effects.entry(eff.clone()).or_insert(span);
            }
            self.body.used_effects.push(eff.clone());
        }
    }

    /// A function named where C expects a function pointer (`extern "C" fn(...)`): a callback.
    /// Its signature must be the pointer's exactly. Its effects count here, where it is handed
    /// over, because the foreign code may call it at any time from now on.
    fn callback(&mut self, e: &Expr, f: FnId, ps: &[Ty], r: &Ty) -> Ty {
        let fd = self.prog.func(f).clone();
        let want = Ty::CFn(ps.to_vec(), Box::new(r.clone()));
        let problem = match &fd.kind {
            FnKind::Builtin(_) => Some(format!("`{}` is built in and cannot be a callback; write a function that calls it", fd.name)),
            _ if fd.self_mode.is_some() => Some(format!("`{}` is a method and cannot be a callback; write a function that calls it", fd.name)),
            _ if !fd.generics.is_empty() => Some(format!("`{}` is generic, so it has no single address; write a function for the types C uses", fd.name)),
            _ => fd.params.iter().find(|p| p.mode != ParamMode::Borrow).map(|p| {
                let m = if p.mode == ParamMode::Mut { "mut" } else { "own" };
                format!("parameter `{}` of `{}` is `{}`, but C passes every argument by value; a callback's parameters are plain", p.name, fd.name, m)
            }),
        };
        if let Some(msg) = problem {
            self.err(Diagnostic::error("E0417", e.span, msg));
            return want;
        }
        let ps: Vec<Ty> = ps.iter().map(|t| self.resolve(t)).collect();
        let r = self.resolve(r);
        let fits = |a: &Ty, b: &Ty| a == b || a.is_error() || b.is_error();
        let same = fd.params.len() == ps.len() && fd.params.iter().zip(&ps).all(|(p, t)| fits(&p.ty, t)) && fits(&fd.ret, &r);
        if !same {
            let shown = self.show(&want);
            let have = Ty::CFn(fd.params.iter().map(|p| p.ty.clone()).collect(), Box::new(fd.ret.clone()));
            let have = self.show(&have).replacen("extern \"C\" fn", "fn", 1);
            self.err(
                Diagnostic::error("E0401", e.span, format!("mismatched types: C expects `{}`, but `{}` is `{}`", shown, fd.name, have))
                    .note("a callback must have exactly the parameter types and the result of the function pointer, in the same order"),
            );
            return want;
        }
        self.use_effects(&fd, e.span);
        self.body.calls.push(f);
        self.body.call_sites.push((f, e.span));
        self.body.res.insert(e.id, Res::FnRef(f));
        want
    }

    /// A function named as a value: `xs.sort_by(by_score)`, `let f: fn(Int) -> Int = double`.
    /// It must be a plain function (not a method, a generic function, a built-in or a foreign
    /// one) with plain parameters, and it must perform no effects: a value can be called anywhere,
    /// so effects behind it would escape the `uses` lists that the effect system relies on.
    fn function_value(&mut self, e: &Expr, f: FnId) -> Ty {
        let fd = self.prog.func(f).clone();
        let problem = match &fd.kind {
            FnKind::Builtin(_) => Some(format!("`{}` is built in and cannot be a value; write a function that calls it", fd.name)),
            FnKind::Extern(..) => Some(format!("`{}` is a foreign function and cannot be a Sigra value; write a function that calls it", fd.name)),
            _ if fd.self_mode.is_some() => Some(format!("`{}` is a method and cannot be a value; write a function that calls it", fd.name)),
            _ if !fd.generics.is_empty() => Some(format!("`{}` is generic, so it is not one function; write one for the types you need", fd.name)),
            _ if !fd.effects.is_empty() => Some(format!("`{}` performs `{}`, and a function value may not perform effects; it could be called where they are not declared", fd.name, fd.effects.join("`, `"))),
            _ => fd.params.iter().find(|p| p.mode != ParamMode::Borrow).map(|p| {
                let m = if p.mode == ParamMode::Mut { "mut" } else { "own" };
                format!("parameter `{}` of `{}` is `{}`; a function value's parameters are plain (borrowed)", p.name, fd.name, m)
            }),
        };
        let t = Ty::Fn(fd.params.iter().map(|p| p.ty.clone()).collect(), Box::new(fd.ret.clone()));
        if let Some(msg) = problem {
            self.err(Diagnostic::error("E0417", e.span, msg).help("a function is a value when it is a plain, non-generic function without effects (§3.7)"));
            return Ty::Error;
        }
        self.body.calls.push(f);
        self.body.call_sites.push((f, e.span));
        self.body.res.insert(e.id, Res::FnRef(f));
        t
    }

    /// A call through a Sigra function value. Its effects are none (see `function_value`), and its
    /// parameters are borrowed, so it is checked like a call of a plain function.
    fn call_value(&mut self, e: &Expr, t: &Ty, args: &[Arg]) -> Ty {
        let Ty::Fn(ps, r) = self.shallow(t) else { return Ty::Error };
        if args.len() != ps.len() {
            let n = ps.len();
            self.err(Diagnostic::error("E0402", e.span, format!("this function takes {} argument{}, but {} were given", n, if n == 1 { "" } else { "s" }, args.len())));
            self.check_args_loosely(args);
        } else {
            for (arg, pt) in args.iter().zip(ps.iter()) {
                if arg.is_mut {
                    let mspan = Span::new(arg.span.file, arg.span.lo, arg.span.lo + 4);
                    self.err(Diagnostic::error("E0505", arg.span, "a function value borrows its arguments; `mut` is not allowed").fix(mspan, "", "remove `mut`"));
                }
                self.check_expr(&arg.expr, Some(pt));
            }
        }
        self.body.res.insert(e.id, Res::ValueCall);
        *r
    }

    /// A call through a C function pointer. The compiler cannot see the code it reaches, so the
    /// call is `unsafe`, and its effects are the ones the `unsafe` block states.
    fn call_pointer(&mut self, e: &Expr, t: &Ty, args: &[Arg], span: Span) -> Ty {
        let Ty::CFn(ps, r) = self.shallow(t) else { return Ty::Error };
        self.require_unsafe(span, "calling a C function pointer, whose code the compiler cannot see,");
        if args.len() != ps.len() {
            let n = ps.len();
            self.err(Diagnostic::error("E0402", e.span, format!("this function pointer takes {} argument{}, but {} were given", n, if n == 1 { "" } else { "s" }, args.len())));
            self.check_args_loosely(args);
        } else {
            for (arg, pt) in args.iter().zip(ps.iter()) {
                if arg.is_mut {
                    let mspan = Span::new(arg.span.file, arg.span.lo, arg.span.lo + 4);
                    self.err(Diagnostic::error("E0505", arg.span, "a C function pointer takes its arguments by value; `mut` is not allowed").fix(mspan, "", "remove `mut`"));
                }
                self.check_expr(&arg.expr, Some(pt));
            }
        }
        self.body.res.insert(e.id, Res::PtrCall);
        *r
    }

    /// `println("x = {}, y = {}", x, y)` (Rust, C++'s format) or `println("total", n)` (Python's
    /// print) as one f-string, when the arguments are simple enough to move inside the braces.
    fn print_args_as_fstring(&self, args: &[Arg]) -> Option<String> {
        let texts: Vec<String> = args.iter().map(|a| self.prog.sources.text(a.span).to_string()).collect();
        let raw = |i: usize| -> Option<&str> {
            let t = texts[i].as_str();
            (matches!(args[i].expr.kind, ExprKind::Str(_)) && t.len() >= 2 && t.starts_with('"') && t.ends_with('"')).then(|| &t[1..t.len() - 1])
        };
        if texts.iter().any(|t| t.contains('\n')) || args.iter().any(|a| a.is_mut) {
            return None;
        }
        let first = raw(0)?;
        // the format string split at its holes: `{}`, `{:?}` and `{:.N}`, which f-strings share
        let mut parts: Vec<&str> = Vec::new();
        let mut specs: Vec<&str> = Vec::new();
        let mut from = 0;
        while let Some(open) = first[from..].find('{').map(|i| from + i) {
            let close = open + first[open..].find('}')?;
            let spec = &first[open + 1..close];
            let ok = spec.is_empty() || spec == ":?" || (spec.len() > 2 && spec.starts_with(":.") && spec[2..].bytes().all(|b| b.is_ascii_digit()));
            if !ok {
                return None;
            }
            parts.push(&first[from..open]);
            specs.push(spec);
            from = close + 1;
        }
        parts.push(&first[from..]);
        let holes = specs.len();
        let mut out = String::new();
        if holes > 0 {
            // every brace is a hole, one per further argument; string literals inside an
            // f-string's braces are fine, braces inside them are not
            if holes != args.len() - 1 || parts.iter().any(|p| p.contains('}')) || texts[1..].iter().any(|t| t.contains(['{', '}'])) {
                return None;
            }
            for (i, part) in parts.iter().enumerate() {
                out.push_str(part);
                if i < holes {
                    out.push_str(&format!("{{{}{}}}", texts[i + 1], specs[i]));
                }
            }
        } else {
            // Python: the values separated by spaces
            for i in 0..args.len() {
                if i > 0 {
                    out.push(' ');
                }
                match raw(i) {
                    Some(r) if !r.contains(['{', '}']) => out.push_str(r),
                    Some(_) => return None,
                    None if texts[i].contains(['{', '}']) => return None,
                    None => out.push_str(&format!("{{{}}}", texts[i])),
                }
            }
        }
        Some(format!("f\"{}\"", out))
    }

    fn check_method_call(&mut self, e: &Expr, receiver: &Expr, method: &Ident, args: &[Arg], expected: Option<&Ty>) -> Ty {
        // Go's `fmt.Println(x)`, JavaScript's `console.log(x)`
        if let ExprKind::Name(n) = &receiver.kind {
            let print = matches!((n.name.as_str(), method.name.as_str()), ("fmt", "Println") | ("console", "log") | ("console", "error"));
            if print && self.lookup(&n.name).is_none() && self.resolve_name(&n.name).is_none() {
                let callee = Span::new(e.span.file, receiver.span.lo, method.span.hi);
                self.err(Diagnostic::error("E0301", receiver.span, format!("unknown name `{}`", n.name)).label("not found in this scope").help("print a line with `println(x)` (the function needs `uses console`)").fix(callee, "println", "use `println`"));
                self.check_args_loosely(args);
                return Ty::Error;
            }
        }
        // `module.f(..)`, `Type.f(..)`, `Enum.Variant(..)`
        if let Some(r) = self.resolve_path(receiver) {
            self.body.res.insert(receiver.id, Res::Path);
            let member = self.path_member(r, method);
            return self.call_path(e, member, args, method.span, expected);
        }
        let rt = self.check_expr(receiver, None);
        let rs = self.shallow(&rt);
        let (fid, impl_targs) = match self.lookup_method(&rs, &method.name) {
            Some(x) => x,
            None => {
                match &rs {
                    Ty::Error | Ty::Never => {}
                    Ty::Var(_) => {
                        self.err(Diagnostic::error("E0404", receiver.span, format!("the type of this value must be known to call `.{}()`", method.name)).help("add a type annotation to the variable"));
                    }
                    _ => {
                        let shown = self.prog.display(&self.resolve(&rs), &self.generics);
                        let mut d = Diagnostic::error("E0305", method.span, format!("`{}` has no method `{}`", shown, method.name));
                        // only a method that takes as many arguments is offered as a fix: renaming
                        // the call to one that takes a different number would only move the error
                        let cands: Vec<String> = self
                            .method_names(&rs)
                            .into_iter()
                            .filter(|n| match self.lookup_method(&rs, n) {
                                Some((f, _)) => self.prog.func(f).params.len() == args.len(),
                                None => args.is_empty(),
                            })
                            .collect();
                        let pointer_field = match &rs {
                            Ty::Adt(id, _) => match &self.prog.adt(*id).kind {
                                AdtKind::Struct(fs) => fs.iter().any(|f| f.name == method.name && matches!(f.ty, Ty::CFn(..))),
                                _ => false,
                            },
                            _ => false,
                        };
                        let iterator = matches!(method.name.as_str(), "iter" | "into_iter" | "iter_mut" | "copied" | "cloned" | "collect") && args.is_empty();
                        if pointer_field {
                            d = d.help(format!("`{0}` is a field holding a C function pointer; call it with `(value.{0})(...)` inside `unsafe`", method.name));
                        } else if iterator && matches!(rs, Ty::List(_)) {
                            // Rust's `xs.iter().sum()`, `for x in xs.iter()`
                            let call = Span::new(e.span.file, receiver.span.hi, e.span.hi);
                            d = d.help("Sigra has no iterators: a `for` loop and the list's own methods (`len`, `contains`, `sum`, ...) take the list itself").fix(call, "", format!("remove `.{}()`", method.name));
                        } else if matches!(method.name.as_str(), "copied" | "cloned" | "as_ref" | "as_deref") && args.is_empty() && matches!(&rs, Ty::Adt(..)) && self.prog.display(&rs, &self.generics).starts_with("Option<") {
                            // Rust's `m.get(k).copied()`: a Sigra `Option` holds its value already
                            let call = Span::new(e.span.file, receiver.span.hi, e.span.hi);
                            d = d.help("a Sigra `Option` holds the value itself, not a reference to it").fix(call, "", format!("remove `.{}()`", method.name));
                        } else if method.name == "join" && args.len() == 1 && matches!(rs, Ty::Str) {
                            // Python's `", ".join(words)`: the list joins, the string separates
                            let sep = self.prog.sources.text(receiver.span).to_string();
                            let list = self.prog.sources.text(args[0].expr.span).to_string();
                            let text = format!("{}.join({})", list, sep);
                            d = d.help("a list joins its strings: `words.join(\", \")`").fix(e.span, text, "call `join` on the list");
                        } else if matches!(method.name.as_str(), "front" | "back") && args.is_empty() && matches!(rs, Ty::List(_)) && matches!(receiver.kind, ExprKind::Name(_) | ExprKind::Field { .. } | ExprKind::SelfValue) {
                            // C++'s `v.front()` / `v.back()`
                            let r = self.prog.sources.text(receiver.span).to_string();
                            let text = if method.name == "front" { format!("{}[0]", r) } else { format!("{0}[{0}.len() - 1]", r) };
                            d = d.help("index the list: `v[0]`, `v[v.len() - 1]` (both panic on an empty list)").fix(e.span, text.clone(), format!("write `{}`", text));
                        } else if method.name == "parse" && args.is_empty() && matches!(rs, Ty::Str) {
                            // Rust's `s.parse()`, its type taken from the context
                            d = d.help("Sigra names the result type: `s.parse_int()` gives an `Option<Int>`, `s.parse_float()` an `Option<Float>`").fix(method.span, "parse_int", "use `parse_int`");
                        } else if method.name == "chars" && args.is_empty() && matches!(rs, Ty::Str) {
                            // a String is bytes; its one-character pieces are `split("")`
                            let call = Span::new(e.span.file, method.span.lo, e.span.hi);
                            d = d.help("a `String` is a sequence of bytes: `s.split(\"\")` gives its one-byte pieces as strings, and `s.byte(i)` the byte at `i` as an `Int`").fix(call, "split(\"\")", "split it into one-byte strings");
                        } else if matches!(method.name.as_str(), "push_front" | "unshift" | "prepend" | "appendleft") && args.len() == 1 && matches!(rs, Ty::List(_)) {
                            // adding at the front is `insert(0, x)`
                            let to = Span::new(method.span.file, method.span.lo, args[0].span.lo);
                            d = d.help("add at the front with `insert(0, x)`").fix(to, "insert(0, ", "write `insert(0, x)`");
                        } else if matches!(method.name.as_str(), "pop_front" | "shift" | "popleft" | "remove_first") && args.is_empty() && matches!(rs, Ty::List(_)) {
                            // `pop` takes the last element; the first is `remove(0)`, which panics on an empty list
                            d = d.help("`pop()` takes the last element; take the first with `remove(0)`, which stops the program on an empty list, so check `is_empty()` first");
                        } else if let Some(s) = method_synonym(&method.name).iter().copied().find(|s| cands.iter().any(|c| c == s)) {
                            // the same method under the name another language gives it
                            d = d.help(format!("Sigra calls it `{}`", s)).fix(method.span, s, format!("use `{}`", s));
                        } else if let Some(s) = suggest_name(&method.name, cands.iter().map(|s| s.as_str())) {
                            d = d.help(format!("did you mean `{}`?", s));
                            if !changes_meaning(&method.name, &s) {
                                d = d.fix(method.span, s, "use the similar method");
                            }
                        } else if (method.name == "length" || method.name == "size" || method.name == "count") && args.is_empty() && cands.iter().any(|c| c == "len") {
                            d = d.help("use `.len()`").fix(method.span, "len", "use `len`");
                        } else if (method.name == "append" || method.name == "add") && args.len() == 1 && cands.iter().any(|c| c == "push") {
                            d = d.help("use `.push(x)`").fix(method.span, "push", "use `push`");
                        }
                        self.err(d);
                    }
                }
                self.check_args_loosely(args);
                return Ty::Error;
            }
        };
        let fd = self.prog.func(fid);
        if !fd.is_pub && fd.module != self.module && !self.prog.module(fd.module).is_prelude {
            let name = fd.name.clone();
            self.err(Diagnostic::error("E0307", method.span, format!("method `{}` is private to its module", name)).help("mark it `pub` in the module that defines it"));
        }
        if fd.self_mode.is_none() {
            let owner = fd.name.clone();
            self.err(Diagnostic::error("E0305", method.span, format!("`{}` is an associated function, not a method; call it as `{}(...)`", method.name, owner)));
            self.check_args_loosely(args);
            return Ty::Error;
        }
        let (t, targs) = self.call_fn(e, fid, impl_targs, args, method.span, expected);
        self.body.res.insert(e.id, Res::Method { id: fid, targs });
        t
    }

    fn method_names(&self, t: &Ty) -> Vec<String> {
        let mut out = Vec::new();
        match t {
            Ty::Adt(id, _) => out.extend(self.prog.methods.keys().filter(|(a, _)| a == id).map(|(_, n)| n.clone())),
            _ => {
                let bt = match t {
                    Ty::Int => Some(BuiltinTy::Int),
                    Ty::Float => Some(BuiltinTy::Float),
                    Ty::Prim(p) => Some(BuiltinTy::Prim(*p)),
                    Ty::Bool => Some(BuiltinTy::Bool),
                    Ty::Str => Some(BuiltinTy::Str),
                    Ty::List(_) => Some(BuiltinTy::List),
                    Ty::Map(..) => Some(BuiltinTy::Map),
                    Ty::Set(_) => Some(BuiltinTy::Set),
                    Ty::Ptr(_) => Some(BuiltinTy::Ptr),
                    _ => None,
                };
                if let Some(b) = bt {
                    out.extend(self.prog.builtin_methods.keys().filter(|(x, _)| *x == b).map(|(_, n)| n.clone()));
                }
            }
        }
        out.push("clone".into());
        out.push("to_string".into());
        out
    }

    fn lookup_method(&mut self, rs: &Ty, name: &str) -> Option<(FnId, Vec<Ty>)> {
        let found = match rs {
            Ty::Adt(id, args) => self.prog.methods.get(&(*id, name.to_string())).map(|f| (*f, args.clone())),
            Ty::List(el) => self.prog.builtin_methods.get(&(BuiltinTy::List, name.to_string())).map(|f| (*f, vec![(**el).clone()])),
            Ty::Map(k, v) => self.prog.builtin_methods.get(&(BuiltinTy::Map, name.to_string())).map(|f| (*f, vec![(**k).clone(), (**v).clone()])),
            Ty::Set(el) => self.prog.builtin_methods.get(&(BuiltinTy::Set, name.to_string())).map(|f| (*f, vec![(**el).clone()])),
            Ty::Ptr(el) => self.prog.builtin_methods.get(&(BuiltinTy::Ptr, name.to_string())).map(|f| (*f, vec![(**el).clone()])),
            Ty::Str => self.prog.builtin_methods.get(&(BuiltinTy::Str, name.to_string())).map(|f| (*f, vec![])),
            Ty::Int => self.prog.builtin_methods.get(&(BuiltinTy::Int, name.to_string())).map(|f| (*f, vec![])),
            Ty::Float => self.prog.builtin_methods.get(&(BuiltinTy::Float, name.to_string())).map(|f| (*f, vec![])),
            Ty::Prim(p) => self.prog.builtin_methods.get(&(BuiltinTy::Prim(*p), name.to_string())).map(|f| (*f, vec![])),
            Ty::Bool => self.prog.builtin_methods.get(&(BuiltinTy::Bool, name.to_string())).map(|f| (*f, vec![])),
            Ty::CFn(..) if name == "is_null" => builtins::fn_is_null(self.prog).map(|f| (f, vec![rs.clone()])),
            Ty::Var(_) | Ty::Error | Ty::Never => return None,
            _ => None,
        };
        if found.is_some() {
            return found;
        }
        builtins::universal_method(self.prog, name).map(|f| (f, vec![rs.clone()]))
    }

    // ----- operators, structs --------------------------------------------------------------

    fn check_binary(&mut self, e: &Expr, op: BinOp, lhs: &Expr, rhs: &Expr, expected: Option<&Ty>) -> Ty {
        use BinOp::*;
        match op {
            And | Or => {
                self.check_cond(lhs);
                self.check_cond(rhs);
                Ty::Bool
            }
            Eq | Ne | Lt | Le | Gt | Ge => {
                // a number literal takes the type of the other operand, so that one goes first
                let (first, second) = if is_num_lit(lhs) && !is_num_lit(rhs) { (rhs, lhs) } else { (lhs, rhs) };
                let lt = self.check_expr(first, None);
                let ls = self.shallow(&lt);
                if matches!(op, Lt | Le | Gt | Ge) && !matches!(ls, Ty::Int | Ty::Float | Ty::Prim(_) | Ty::Str | Ty::Bool | Ty::Error | Ty::Never | Ty::Var(_) | Ty::Param(_)) {
                    // report the operator once, without also comparing the right operand's type
                    let shown = self.prog.display(&ls, &self.generics);
                    self.err(Diagnostic::error("E0403", e.span, format!("`{}` values cannot be ordered with `{}`", shown, op.symbol())).help("ordering works on numbers, String and Bool; compare a field instead"));
                    self.check_expr(second, None);
                    return Ty::Bool;
                }
                let hint = if matches!(ls, Ty::Var(_)) { None } else { Some(lt.clone()) };
                let rt = self.check_expr(second, hint.as_ref());
                if hint.is_none() {
                    self.unify(&lt, &rt);
                }
                let t = self.shallow(&lt);
                if matches!(op, Lt | Le | Gt | Ge) {
                    match &t {
                        Ty::Int | Ty::Float | Ty::Prim(_) | Ty::Str | Ty::Bool | Ty::Error | Ty::Never | Ty::Var(_) => {}
                        Ty::Param(_) => self.obligations.push((t.clone(), Bounds::ORD, e.span)),
                        other => {
                            let shown = self.prog.display(other, &self.generics);
                            self.err(Diagnostic::error("E0403", e.span, format!("`{}` values cannot be ordered with `{}`", shown, op.symbol())).help("ordering works on numbers, String and Bool; compare a field instead"));
                        }
                    }
                } else {
                    self.obligations.push((t, Bounds::EQ, e.span));
                }
                Ty::Bool
            }
            Add | Sub | Mul | Div | Rem | BitAnd | BitOr | BitXor | Shl | Shr => {
                let hint = expected.map(|x| self.shallow(x)).filter(|x| matches!(x, Ty::Int | Ty::Float | Ty::Prim(_) | Ty::Str));
                // a number literal takes the sized type of the other operand: `x + 1` with `x: UInt8`
                let (lt, rt) = if is_num_lit(lhs) && !is_num_lit(rhs) {
                    let rt = self.check_expr(rhs, None);
                    let lhint = match self.shallow(&rt) {
                        Ty::Prim(p) => Some(Ty::Prim(p)),
                        _ => hint.clone(),
                    };
                    (self.check_expr(lhs, lhint.as_ref()), rt)
                } else {
                    let lt = self.check_expr(lhs, hint.as_ref());
                    let rhint = match self.shallow(&lt) {
                        Ty::Prim(p) if is_num_lit(rhs) => Some(Ty::Prim(p)),
                        _ => None,
                    };
                    let rt = self.check_expr(rhs, rhint.as_ref());
                    (lt, rt)
                };
                let (mut a, mut b) = (self.shallow(&lt), self.shallow(&rt));
                if matches!(a, Ty::Var(_)) && !matches!(b, Ty::Var(_)) {
                    self.unify(&lt, &rt);
                    a = self.shallow(&lt);
                } else if matches!(b, Ty::Var(_)) && !matches!(a, Ty::Var(_)) {
                    self.unify(&rt, &lt);
                    b = self.shallow(&rt);
                }
                let bitwise = matches!(op, BitAnd | BitOr | BitXor | Shl | Shr);
                match (&a, &b) {
                    (Ty::Error, _) | (_, Ty::Error) => Ty::Error,
                    (Ty::Never, x) | (x, Ty::Never) => x.clone(),
                    (Ty::Int, Ty::Int) => Ty::Int,
                    (Ty::Float, Ty::Float) if !bitwise => Ty::Float,
                    (Ty::Prim(p), Ty::Prim(q)) if p == q && !(bitwise && p.is_float()) => Ty::Prim(*p),
                    (Ty::Str, Ty::Str) if op == Add => Ty::Str,
                    _ => {
                        let (x, y) = (self.prog.display(&a, &self.generics), self.prog.display(&b, &self.generics));
                        let mut d = Diagnostic::error("E0403", e.span, format!("`{}` cannot be applied to `{}` and `{}`", op.symbol(), x, y));
                        // the operand converted with `method`, as source text
                        let convert = |ex: &Expr, method: &str| -> Option<(Span, String)> {
                            let t = self.prog.sources.text(ex.span);
                            if t.contains('\n') || t.is_empty() {
                                return None;
                            }
                            if method == "to_float" && t.bytes().all(|b| b.is_ascii_digit()) {
                                return Some((ex.span, format!("{}.0", t)));
                            }
                            let simple = matches!(ex.kind, ExprKind::Name(_) | ExprKind::Field { .. } | ExprKind::Call { .. } | ExprKind::MethodCall { .. } | ExprKind::Index { .. } | ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::SelfValue);
                            Some((ex.span, if simple { format!("{}.{}()", t, method) } else { format!("({}).{}()", t, method) }))
                        };
                        let fix = match (&a, &b) {
                            (Ty::Int, Ty::Float) if !bitwise => convert(lhs, "to_float"),
                            (Ty::Float, Ty::Int) if !bitwise => convert(rhs, "to_float"),
                            (Ty::Str, Ty::Int | Ty::Float | Ty::Prim(_) | Ty::Bool) if op == Add => convert(rhs, "to_string"),
                            (Ty::Int | Ty::Float | Ty::Prim(_) | Ty::Bool, Ty::Str) if op == Add => convert(lhs, "to_string"),
                            _ => None,
                        };
                        if let Some((at, text)) = fix {
                            d = d.fix(at, text.clone(), format!("write `{}`", text));
                        }
                        d = match (&a, &b) {
                            (Ty::Int, Ty::Float) => d.help("convert the Int with `.to_float()`"),
                            (Ty::Float, Ty::Int) => d.help("convert the Int with `.to_float()`, or the Float with `.to_int()`"),
                            (Ty::Str, _) | (_, Ty::Str) => d.help("build text with an f-string: `f\"{a}{b}\"`, or convert with `.to_string()`"),
                            (Ty::Prim(p), Ty::Prim(q)) if p == q => d.help("bitwise operators need integers"),
                            (Ty::Prim(p), _) | (_, Ty::Prim(p)) => d.help(format!(
                                "both operands must have the same type; convert one with a method such as `.to_{}()` or `.to_int()`",
                                p.method()
                            )),
                            _ if bitwise => d.help("bitwise operators need two integers of the same type"),
                            _ => d,
                        };
                        self.err(d);
                        Ty::Error
                    }
                }
            }
        }
    }

    /// A generic type built where a type is expected takes the expected type arguments first,
    /// so that its fields are checked against them: `let x: Option<UInt8> = Some(3)`.
    fn take_expected_args(&mut self, adt: AdtId, targs: &[Ty], expected: Option<&Ty>) {
        if targs.is_empty() {
            return;
        }
        if let Some(Ty::Adt(id, eargs)) = expected.map(|x| self.shallow(x)) {
            if id == adt && eargs.len() == targs.len() {
                for (t, x) in targs.iter().zip(eargs.iter()) {
                    // a fresh variable takes any type, so this cannot fail
                    self.unify(t, x);
                }
            }
        }
    }

    fn check_struct_lit(&mut self, e: &Expr, path: &Expr, fields: &[FieldInit], expected: Option<&Ty>) -> Ty {
        let r = self.resolve_path(path);
        self.body.res.insert(path.id, Res::Path);
        let adt_id = match r {
            Some(PathRes::Adt(a)) if !self.prog.adt(a).is_enum() => a,
            Some(PathRes::Error) => {
                for f in fields {
                    self.check_expr(&f.value, None);
                }
                return Ty::Error;
            }
            Some(PathRes::Adt(a)) => {
                let name = self.prog.adt(a).name.clone();
                self.err(Diagnostic::error("E0405", path.span, format!("`{}` is an enum; create a value with one of its variants, e.g. `{}.Variant(...)`", name, name)));
                return Ty::Error;
            }
            _ => {
                let mut d = Diagnostic::error("E0302", path.span, "unknown struct");
                if let ExprKind::Name(n) = &path.kind {
                    d = Diagnostic::error("E0302", path.span, format!("unknown struct `{}`", n.name));
                }
                self.err(d);
                for f in fields {
                    self.check_expr(&f.value, None);
                }
                return Ty::Error;
            }
        };
        let adt = self.prog.adt(adt_id).clone();
        let defs = adt.fields().to_vec();
        let targs: Vec<Ty> = if Some(adt_id) == self.self_ty.as_ref().and_then(|t| if let Ty::Adt(i, _) = t { Some(*i) } else { None }) && matches!(path.kind, ExprKind::SelfType) {
            match &self.self_ty {
                Some(Ty::Adt(_, a)) => a.clone(),
                _ => vec![],
            }
        } else {
            let fresh: Vec<Ty> = (0..adt.generics.len()).map(|_| self.fresh()).collect();
            self.take_expected_args(adt_id, &fresh, expected);
            fresh
        };
        let mut seen: Vec<bool> = vec![false; defs.len()];
        for fi in fields {
            match defs.iter().position(|d| d.name == fi.name.name) {
                Some(i) => {
                    if seen[i] {
                        self.err(Diagnostic::error("E0304", fi.name.span, format!("field `{}` is given twice", fi.name.name)));
                    }
                    seen[i] = true;
                    if adt.module != self.module && !defs[i].is_pub {
                        self.err(Diagnostic::error("E0307", fi.name.span, format!("field `{}` of `{}` is private", fi.name.name, adt.name)).help("mark the field `pub`, or create the value with a constructor function from its module"));
                    }
                    let ft = defs[i].ty.subst(&targs);
                    self.check_expr(&fi.value, Some(&ft));
                }
                None => {
                    let mut d = Diagnostic::error("E0304", fi.name.span, format!("`{}` has no field `{}`", adt.name, fi.name.name));
                    if let Some(s) = suggest_name(&fi.name.name, defs.iter().map(|d| d.name.as_str())) {
                        d = d.help(format!("did you mean `{}`?", s)).fix(fi.name.span, s, "use the similar field");
                    }
                    self.err(d);
                    self.check_expr(&fi.value, None);
                }
            }
        }
        let missing: Vec<&str> = defs.iter().zip(seen.iter()).filter(|(_, s)| !**s).map(|(d, _)| d.name.as_str()).collect();
        if !missing.is_empty() {
            self.err(Diagnostic::error("E0311", e.span, format!("missing field{} {} in `{}`", if missing.len() == 1 { "" } else { "s" }, missing.iter().map(|m| format!("`{}`", m)).collect::<Vec<_>>().join(", "), adt.name)));
        }
        self.body.res.insert(e.id, Res::Struct { adt: adt_id, targs: targs.clone() });
        Ty::Adt(adt_id, targs)
    }

    // ----- patterns ------------------------------------------------------------------------

    fn check_pattern(&mut self, p: &Pattern, expected: &Ty, names: &mut Vec<String>) {
        self.record(p.id, expected);
        match &p.kind {
            PatKind::Wild => {}
            PatKind::Bind(id) => {
                if names.contains(&id.name) {
                    self.err(Diagnostic::error("E0303", id.span, format!("`{}` is bound twice in this pattern", id.name)));
                }
                names.push(id.name.clone());
                let lid = self.declare(&id.name, expected.clone(), LocalKind::Pattern, id.span);
                self.body.binding.insert(p.id, lid);
            }
            PatKind::Int(v) => {
                if let Ty::Prim(prim) = self.shallow(expected) {
                    if !prim.is_float() {
                        let (lo, hi) = prim.range();
                        if *v < lo || *v > hi {
                            self.err(Diagnostic::error("E0415", p.span, format!("{} does not fit in `{}`, whose values go from {} to {}", v, prim.name(), lo, hi)));
                        }
                        self.record(p.id, &Ty::Prim(prim));
                        return;
                    }
                }
                if *v < i64::MIN as i128 || *v > i64::MAX as i128 {
                    self.err(Diagnostic::error("E0415", p.span, "integer pattern does not fit in `Int`"));
                }
                self.pattern_ty(p, &Ty::Int, expected);
            }
            PatKind::Str(_) => self.pattern_ty(p, &Ty::Str, expected),
            PatKind::Bool(_) => self.pattern_ty(p, &Ty::Bool, expected),
            PatKind::Variant { path, dot, args } => {
                let st = self.shallow(expected);
                let resolved: Option<(AdtId, u32)> = if *dot || (path.len() == 1 && !matches!(path[0].name.as_str(), "Some" | "None" | "Ok" | "Err")) {
                    let name = &path[0];
                    match &st {
                        Ty::Adt(id, _) if self.prog.adt(*id).is_enum() => {
                            let adt = self.prog.adt(*id);
                            match adt.variants().iter().position(|v| v.name == name.name) {
                                Some(v) => Some((*id, v as u32)),
                                None => {
                                    let mut d = Diagnostic::error("E0306", name.span, format!("`{}` has no variant `{}`", adt.name, name.name));
                                    if let Some(s) = suggest_name(&name.name, adt.variants().iter().map(|v| v.name.as_str())) {
                                        d = d.help(format!("did you mean `{}`?", s)).fix(name.span, s, "use the similar variant");
                                    }
                                    self.err(d);
                                    None
                                }
                            }
                        }
                        Ty::Var(_) if *dot => {
                            self.err(Diagnostic::error("E0404", p.span, "the matched value's type must be known to use `.Variant` patterns"));
                            None
                        }
                        Ty::Error | Ty::Never => None,
                        _ if path.len() == 1 && !*dot => {
                            let shown = self.show(expected);
                            let mut d = Diagnostic::error("E0306", name.span, format!("unknown variant `{}` for a value of type `{}`", name.name, shown));
                            d = if name.name.chars().all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit()) {
                                d.help(format!("constants cannot be used as patterns; bind the value and compare in a guard: `x if x == {}`", name.name))
                            } else {
                                d.help("patterns that start with an upper-case letter name enum variants; bind a variable with a lower-case name")
                            };
                            self.err(d);
                            None
                        }
                        _ => {
                            let shown = self.show(expected);
                            self.err(Diagnostic::error("E0413", p.span, format!("a variant pattern cannot match a value of type `{}`", shown)));
                            None
                        }
                    }
                } else if path.len() == 1 {
                    match self.resolve_name(&path[0].name) {
                        Some(PathRes::Variant(a, v)) => Some((a, v)),
                        _ => None,
                    }
                } else {
                    // Type.Variant or module.Type.Variant
                    let mut r = match path[0].name.as_str() {
                        "Self" => match &self.self_ty {
                            Some(Ty::Adt(id, _)) => Some(PathRes::Adt(*id)),
                            _ => None,
                        },
                        n => self.resolve_name(n),
                    };
                    for seg in &path[1..] {
                        r = r.map(|b| self.path_member(b, seg));
                    }
                    match r {
                        Some(PathRes::Variant(a, v)) => Some((a, v)),
                        Some(PathRes::Error) => None,
                        _ => {
                            self.err(Diagnostic::error("E0306", p.span, "this path does not name an enum variant"));
                            None
                        }
                    }
                };
                let Some((adt, v)) = resolved else {
                    if let Some(ps) = args {
                        for q in ps {
                            let t = self.fresh();
                            self.check_pattern(q, &t, names);
                        }
                    }
                    return;
                };
                let a = self.prog.adt(adt).clone();
                let targs: Vec<Ty> = (0..a.generics.len()).map(|_| self.fresh()).collect();
                let pty = Ty::Adt(adt, targs.clone());
                if !self.unify(&pty, expected) {
                    let (x, y) = (self.show(&pty), self.show(expected));
                    let mut d = Diagnostic::error("E0413", p.span, format!("this pattern matches `{}`, but the value is `{}`", x, y));
                    // `Ok(n)` / `Err(_)` on an `Option`, and `Some(n)` / `None` on a `Result`
                    let text = self.prog.sources.text(p.span).to_string();
                    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                    let want = self.shallow(expected);
                    let on_option = matches!(&want, Ty::Adt(o, _) if *o == self.prog.option) && adt == self.prog.result;
                    let on_result = matches!(&want, Ty::Adt(r, _) if *r == self.prog.result) && adt == self.prog.option;
                    let fixed = if on_option && text.starts_with("Ok(") {
                        Some(format!("Some{}", &text[2..]))
                    } else if on_option && compact == "Err(_)" {
                        Some("None".to_string())
                    } else if on_result && text.starts_with("Some(") {
                        Some(format!("Ok{}", &text[4..]))
                    } else if on_result && compact == "None" {
                        Some("Err(_)".to_string())
                    } else {
                        None
                    };
                    if let Some(f) = fixed {
                        d = d.help(if on_option { "an `Option` is matched with `Some(x)` and `None`" } else { "a `Result` is matched with `Ok(x)` and `Err(e)`" }).fix(p.span, f.clone(), format!("match with `{}`", f));
                    }
                    self.err(d);
                    // the names in the pattern still exist, so their uses are not reported as unknown
                    if let Some(ps) = args {
                        for q in ps {
                            let t = Ty::Error;
                            self.check_pattern(q, &t, names);
                        }
                    }
                    return;
                }
                self.body.res.insert(p.id, Res::Variant { adt, variant: v, targs: targs.clone() });
                let var = &a.variants()[v as usize];
                let ftys: Vec<Ty> = var.fields.iter().map(|f| f.subst(&targs)).collect();
                match args {
                    None => {
                        if !ftys.is_empty() {
                            let n = ftys.len();
                            self.err(
                                Diagnostic::error("E0413", p.span, format!("variant `{}` holds {} value{}", var.name, n, if n == 1 { "" } else { "s" }))
                                    .help(format!("write `{}({})`", var.name, vec!["_"; n].join(", "))),
                            );
                        }
                    }
                    Some(ps) => {
                        if ps.len() != ftys.len() {
                            let n = ftys.len();
                            self.err(Diagnostic::error("E0413", p.span, format!("variant `{}` holds {} value{}, but the pattern has {}", var.name, n, if n == 1 { "" } else { "s" }, ps.len())));
                            for q in ps {
                                let t = Ty::Error;
                                self.check_pattern(q, &t, names);
                            }
                            return;
                        }
                        for (q, t) in ps.iter().zip(ftys.iter()) {
                            self.check_pattern(q, t, names);
                        }
                    }
                }
            }
        }
    }

    fn pattern_ty(&mut self, p: &Pattern, t: &Ty, expected: &Ty) {
        if !self.unify(t, expected) {
            let (x, y) = (self.show(t), self.show(expected));
            self.err(Diagnostic::error("E0413", p.span, format!("this pattern is `{}`, but the matched value is `{}`", x, y)));
        }
    }
}


fn erase_vars(t: Ty) -> Ty {
    match t {
        Ty::Var(_) => Ty::Error,
        Ty::List(e) => Ty::list(erase_vars(*e)),
        Ty::Map(k, v) => Ty::map(erase_vars(*k), erase_vars(*v)),
        Ty::Set(e) => Ty::set(erase_vars(*e)),
        Ty::Ptr(e) => Ty::ptr(erase_vars(*e)),
        Ty::CFn(ps, r) => Ty::CFn(ps.into_iter().map(erase_vars).collect(), Box::new(erase_vars(*r))),
        Ty::Fn(ps, r) => Ty::Fn(ps.into_iter().map(erase_vars).collect(), Box::new(erase_vars(*r))),
        Ty::Adt(id, args) => Ty::Adt(id, args.into_iter().map(erase_vars).collect()),
        other => other,
    }
}

/// A number literal, possibly negated: it takes the type the context expects.
fn is_num_lit(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Float(_) => true,
        ExprKind::Unary { op: UnOp::Neg, expr } => is_num_lit(expr),
        _ => false,
    }
}

/// The Sigra name of a method that other languages call `name`: Python's `strip` and `upper`,
/// JavaScript's `toUpperCase`, Rust's `to_uppercase` and `to_owned`. The caller checks that the
/// receiver has the method.
/// Would replacing `written` by the similar name `suggested` drop a word that changes what the
/// call does? `pop_front` is not `pop`, `trim_left` is not `trim` and `sort_desc` is not `sort`,
/// although each is one edit away; `to_upper_case` and `get_value` keep their meaning.
fn changes_meaning(written: &str, suggested: &str) -> bool {
    const MODIFIERS: &[&str] = &["front", "back", "left", "right", "start", "end", "first", "last", "desc", "descending", "asc", "rev", "reverse", "reversed", "index", "idx", "by", "key", "mut", "all", "any", "not", "un", "except", "until", "while", "max", "min", "count", "range"];
    let words = |s: &str| -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        for c in s.chars() {
            if c == '_' || c.is_ascii_uppercase() {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                if c != '_' {
                    cur.push(c.to_ascii_lowercase());
                }
            } else {
                cur.push(c);
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        out
    };
    let have = words(suggested);
    words(written).iter().any(|w| !have.contains(w) && MODIFIERS.contains(&w.as_str()))
}

fn method_synonym(name: &str) -> &'static [&'static str] {
    match name {
        "strip" | "trim_whitespace" => &["trim"],
        "trim_left" | "lstrip" | "trimStart" | "trimLeft" => &["trim_start"],
        "trim_right" | "rstrip" | "trimEnd" | "trimRight" => &["trim_end"],
        "substring" => &["slice"],
        "upper" | "to_uppercase" | "toUpperCase" | "uppercase" | "upcase" => &["to_upper"],
        "lower" | "to_lowercase" | "toLowerCase" | "lowercase" | "downcase" => &["to_lower"],
        "startswith" | "startsWith" | "has_prefix" => &["starts_with"],
        "endswith" | "endsWith" | "has_suffix" => &["ends_with"],
        "includes" | "has" => &["contains"],
        "push_back" | "emplace_back" | "append" => &["push"],
        "add" => &["push", "insert"],
        "contains_key" | "containsKey" | "has_key" => &["contains"],
        "rev" | "reverse" => &["reversed"],
        "indexOf" => &["index_of", "find"],
        "lastIndexOf" => &["rfind"],
        "charAt" | "at" => &["char_at"],
        "localeCompare" | "cmp" | "compareTo" => &["compare"],
        "pop_back" => &["pop"],
        "to_owned" | "copy" | "deepcopy" => &["clone"],
        "position" => &["index_of"],
        "splitlines" => &["lines"],
        "isEmpty" | "empty" => &["is_empty"],
        _ => &[],
    }
}

/// Sigra's collection type for another language's name of it (the same names as the type-name
/// fixes in `collect`), for `Vec.new()` written as a value.
fn collection_type_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "Vec" | "VecDeque" | "ArrayList" | "vector" | "Array" => "List",
        "HashMap" | "BTreeMap" | "Dict" | "unordered_map" | "Dictionary" => "Map",
        "HashSet" | "BTreeSet" | "unordered_set" => "Set",
        _ => return None,
    })
}
