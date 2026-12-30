// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Lowering: checked AST to Sigra IR.
//!
//! Generic functions are instantiated per type-argument list, starting from `main` (only
//! reachable code is lowered). Every owned value that needs dropping lives in a local with a drop
//! flag; scopes drop their locals in reverse order at their end, and early exits (`return`,
//! `break`, `continue`) drop every scope they leave. Panics abort the program, so there is no
//! unwinding.

use std::collections::HashMap;

use crate::diag::Span;
use crate::frontend::ast::{self, BinOp as ABin, Block, Expr, ExprKind, FStrPart, FnDecl, ForIter, ParamMode, PatKind, Pattern, StmtKind, UnOp as AUn};
use crate::frontend::lexer::FSpec;
use crate::ir::*;
use crate::semantic::builtins::Builtin;
use crate::semantic::types::{self as st, AdtKind, Body, ConstValue, FnId, FnKind, LocalId, LocalKind, Program, Res, Ty};

/// Lower a checked program. `prog.main` must be set.
pub fn lower_program(prog: &Program) -> IrProgram {
    let (mut out, roots) = lower_roots(prog, &[prog.main.expect("main")]);
    out.main = roots[0];
    out
}

/// Lower a checked program for `sigra test`: the given tests are the roots, and the program's
/// entry point runs the test whose index is its first argument.
pub fn lower_tests(prog: &Program, tests: &[FnId]) -> IrProgram {
    let (mut out, roots) = lower_roots(prog, tests);
    out.main = roots.first().copied().unwrap_or(0);
    out.tests = roots;
    out
}

fn lower_roots(prog: &Program, roots: &[FnId]) -> (IrProgram, Vec<FuncId>) {
    let mut l = Lowerer {
        prog,
        types: Vec::new(),
        type_map: HashMap::new(),
        funcs: Vec::new(),
        fn_map: HashMap::new(),
        work: Vec::new(),
        externs: Vec::new(),
        extern_seen: HashMap::new(),
    };
    for t in [Ty::Int, Ty::Float, Ty::Bool, Ty::Unit, Ty::Str] {
        l.intern(&t);
    }
    let ids: Vec<FuncId> = roots.iter().map(|r| l.instance(*r, vec![])).collect();
    while let Some((id, fid, targs)) = l.work.pop() {
        let f = FnLower::new(&mut l, fid, targs).lower();
        l.funcs[id as usize] = Some(f);
    }
    let mut out = IrProgram {
        types: l.types,
        funcs: l.funcs.into_iter().map(|f| f.expect("lowered")).collect(),
        externs: l.externs,
        main: 0,
        tests: Vec::new(),
        files: prog.sources.files.iter().map(|f| f.path.clone()).collect(),
    };
    compute_boxing(&mut out);
    (out, ids)
}

/// Mark the fields that must be stored behind a pointer: those whose type contains the
/// enclosing type by value (directly or through other structs and enums).
fn compute_boxing(p: &mut IrProgram) {
    let n = p.types.len();
    // by-value containment edges (lists store their elements on the heap already)
    let edges: Vec<Vec<TyId>> = p
        .types
        .iter()
        .map(|t| match &t.kind {
            TyKind::Struct(fs) => fs.iter().map(|(_, t)| *t).collect(),
            TyKind::Enum(vs) => vs.iter().flat_map(|(_, fs)| fs.iter().copied()).collect(),
            _ => vec![],
        })
        .collect();
    let reaches = |from: TyId, to: TyId| -> bool {
        let mut seen = vec![false; n];
        let mut stack = vec![from];
        while let Some(x) = stack.pop() {
            if x == to {
                return true;
            }
            if seen[x as usize] {
                continue;
            }
            seen[x as usize] = true;
            stack.extend(edges[x as usize].iter().copied());
        }
        false
    };
    for i in 0..n {
        let boxed = match &p.types[i].kind {
            TyKind::Struct(fs) => vec![fs.iter().map(|(_, t)| reaches(*t, i as TyId)).collect()],
            TyKind::Enum(vs) => vs.iter().map(|(_, fs)| fs.iter().map(|t| reaches(*t, i as TyId)).collect()).collect(),
            _ => vec![],
        };
        p.types[i].boxed = boxed;
    }
}

fn normalize(t: &Ty) -> Ty {
    match t {
        Ty::Never | Ty::Error | Ty::Param(_) | Ty::Var(_) => Ty::Unit,
        Ty::List(e) => Ty::list(normalize(e)),
        Ty::Map(k, v) => Ty::map(normalize(k), normalize(v)),
        Ty::Set(e) => Ty::set(normalize(e)),
        Ty::Ptr(e) => Ty::ptr(normalize(e)),
        Ty::CFn(ps, r) => Ty::CFn(ps.iter().map(normalize).collect(), Box::new(normalize(r))),
        Ty::Fn(ps, r) => Ty::Fn(ps.iter().map(normalize).collect(), Box::new(normalize(r))),
        Ty::Adt(id, args) => Ty::Adt(*id, args.iter().map(normalize).collect()),
        other => other.clone(),
    }
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

struct Lowerer<'a> {
    prog: &'a Program,
    types: Vec<IrType>,
    type_map: HashMap<Ty, TyId>,
    funcs: Vec<Option<IrFunc>>,
    fn_map: HashMap<(FnId, Vec<Ty>), FuncId>,
    work: Vec<(FuncId, FnId, Vec<Ty>)>,
    externs: Vec<IrExtern>,
    extern_seen: HashMap<String, ()>,
}

impl<'a> Lowerer<'a> {
    fn intern(&mut self, ty: &Ty) -> TyId {
        let ty = normalize(ty);
        if let Some(id) = self.type_map.get(&ty) {
            return *id;
        }
        let id = self.types.len() as TyId;
        let name = self.prog.display(&ty, &[]);
        let needs_drop = !self.prog.is_copy(&ty, &[]);
        self.types.push(IrType { kind: TyKind::Unit, name, needs_drop, boxed: Vec::new() });
        self.type_map.insert(ty.clone(), id);
        let kind = match &ty {
            Ty::Int => TyKind::Int,
            Ty::Float => TyKind::Float,
            Ty::Prim(p) => TyKind::Prim(*p),
            Ty::Bool => TyKind::Bool,
            Ty::Unit => TyKind::Unit,
            Ty::Str => TyKind::Str,
            Ty::List(e) => TyKind::List(self.intern(e)),
            Ty::Map(k, v) => {
                let k = self.intern(k);
                TyKind::Map(k, self.intern(v))
            }
            Ty::Set(e) => TyKind::Set(self.intern(e)),
            Ty::Ptr(e) => TyKind::Ptr(self.intern(e)),
            Ty::CFn(ps, r) => {
                let ps = ps.iter().map(|p| self.intern(p)).collect();
                TyKind::CFn(ps, self.intern(r))
            }
            Ty::Fn(ps, r) => {
                let ps = ps.iter().map(|p| self.intern(p)).collect();
                TyKind::Fn(ps, self.intern(r))
            }
            Ty::Adt(aid, args) => {
                let adt = self.prog.adt(*aid).clone();
                match &adt.kind {
                    AdtKind::Struct(fs) => TyKind::Struct(fs.iter().map(|f| (f.name.clone(), self.intern(&f.ty.subst(args)))).collect()),
                    AdtKind::Enum(vs) => TyKind::Enum(vs.iter().map(|v| (v.name.clone(), v.fields.iter().map(|f| self.intern(&f.subst(args))).collect())).collect()),
                }
            }
            _ => TyKind::Unit,
        };
        self.types[id as usize].kind = kind;
        id
    }

    fn instance(&mut self, fid: FnId, targs: Vec<Ty>) -> FuncId {
        let targs: Vec<Ty> = targs.iter().map(normalize).collect();
        let key = (fid, targs.clone());
        if let Some(id) = self.fn_map.get(&key) {
            return *id;
        }
        let id = self.funcs.len() as FuncId;
        self.funcs.push(None);
        self.fn_map.insert(key, id);
        self.work.push((id, fid, targs));
        id
    }
}

#[derive(Clone, Copy)]
enum ArmBody<'x> {
    Expr(&'x Expr),
    Block(&'x Block),
}

enum Check {
    Tag(Place, u32),
    /// The place, the integer type it has, and the value.
    Int(Place, TyId, i64),
    Bool(Place, bool),
    Str(Place, String),
}

struct FnLower<'l, 'a> {
    l: &'l mut Lowerer<'a>,
    prog: &'a Program,
    fid: FnId,
    body: &'a Body,
    decl: &'a FnDecl,
    targs: Vec<Ty>,
    locals: Vec<IrLocal>,
    map: HashMap<LocalId, LocalIx>,
    flags: HashMap<LocalIx, LocalIx>,
    all_flags: Vec<LocalIx>,
    /// Drop entries per scope: (drop flag, place to drop).
    scopes: Vec<Vec<(LocalIx, Place)>>,
    local_scope: HashMap<LocalIx, usize>,
    /// Per-field drop flags of locals that have fields moved out of them.
    field_flags: HashMap<LocalIx, Vec<Option<LocalIx>>>,
    stack: Vec<Vec<Stmt>>,
    pending: Vec<Stmt>,
    loops: Vec<(Label, usize)>,
    next_label: Label,
    ret: TyId,
}

impl<'l, 'a> FnLower<'l, 'a> {
    fn new(l: &'l mut Lowerer<'a>, fid: FnId, targs: Vec<Ty>) -> Self {
        let prog = l.prog;
        let body = &prog.bodies[&fid];
        let decl = prog.fn_decl(fid).expect("decl");
        let ret_ty = prog.func(fid).ret.subst(&targs);
        let ret = l.intern(&ret_ty);
        FnLower {
            l,
            prog,
            fid,
            body,
            decl,
            targs,
            locals: Vec::new(),
            map: HashMap::new(),
            flags: HashMap::new(),
            all_flags: Vec::new(),
            scopes: Vec::new(),
            local_scope: HashMap::new(),
            field_flags: HashMap::new(),
            stack: vec![Vec::new()],
            pending: Vec::new(),
            loops: Vec::new(),
            next_label: 0,
            ret,
        }
    }

    // ----- helpers -------------------------------------------------------------------------

    fn ity(&mut self, t: &Ty) -> TyId {
        let c = t.subst(&self.targs);
        self.l.intern(&c)
    }
    fn ety(&mut self, e: &Expr) -> TyId {
        let t = self.body.ty(e.id).clone();
        self.ity(&t)
    }
    fn is_never(&self, e: &Expr) -> bool {
        matches!(self.body.ty(e.id), Ty::Never)
    }
    fn needs_drop(&self, t: TyId) -> bool {
        self.l.types[t as usize].needs_drop
    }
    fn kind(&self, t: TyId) -> TyKind {
        self.l.types[t as usize].kind.clone()
    }
    fn loc(&self, span: Span) -> Loc {
        let f = self.prog.sources.file(span.file);
        let (line, col) = f.line_col(span.lo);
        Loc { file: span.file.0, line, col }
    }
    fn src(&self, span: Span) -> String {
        self.prog.sources.text(span).to_string()
    }
    fn emit(&mut self, s: Stmt) {
        self.stack.last_mut().unwrap().push(s);
    }
    fn flush(&mut self) {
        let p = std::mem::take(&mut self.pending);
        for s in p {
            self.emit(s);
        }
    }
    fn label(&mut self) -> Label {
        self.next_label += 1;
        self.next_label
    }
    fn local(&mut self, name: &str, ty: TyId, by_ref: bool) -> LocalIx {
        self.locals.push(IrLocal { name: name.to_string(), ty, by_ref });
        self.locals.len() as LocalIx - 1
    }
    /// A local that owns its value; if the type needs dropping it gets a drop flag and is
    /// registered in scope `scope` (default: the innermost).
    fn owned_in(&mut self, name: &str, ty: TyId, scope: Option<usize>) -> LocalIx {
        let l = self.local(name, ty, false);
        if self.needs_drop(ty) {
            let f = self.local(&format!("{}.flag", name), T_BOOL, false);
            self.flags.insert(l, f);
            self.all_flags.push(f);
            let i = scope.unwrap_or(self.scopes.len() - 1);
            self.scopes[i].push((f, Place::local(l)));
            self.local_scope.insert(l, i);
        }
        l
    }

    /// Give a local whose fields are moved out separately one drop flag per field.
    fn setup_partial(&mut self, lid: LocalId, ix: LocalIx) {
        if !self.body.partial.contains(&lid) || !self.flags.contains_key(&ix) {
            return;
        }
        let ty = self.locals[ix as usize].ty;
        let TyKind::Struct(fs) = self.kind(ty) else { return };
        let scope = self.local_scope[&ix];
        let mut flags = Vec::new();
        for (i, (fname, ft)) in fs.iter().enumerate() {
            if self.needs_drop(*ft) {
                let f = self.local(&format!("{}.{}.flag", self.locals[ix as usize].name, fname), T_BOOL, false);
                self.all_flags.push(f);
                self.scopes[scope].push((f, Place::local(ix).field(i as u32)));
                flags.push(Some(f));
            } else {
                flags.push(None);
            }
        }
        self.field_flags.insert(ix, flags);
    }

    /// Switch a local from its whole-value flag to its field flags (at run time, if the whole
    /// value is still owned).
    fn to_field_flags(&mut self, ix: LocalIx) {
        let w = self.flags[&ix];
        let mut then: Vec<Stmt> = self.field_flags[&ix].iter().flatten().map(|f| Stmt::SetFlag(*f, true)).collect();
        then.push(Stmt::SetFlag(w, false));
        self.emit(Stmt::If(Operand::Copy(Place::local(w)), then, vec![]));
    }
    fn owned(&mut self, name: &str, ty: TyId) -> LocalIx {
        self.owned_in(name, ty, None)
    }
    fn set_init(&mut self, l: LocalIx) {
        if let Some(f) = self.flags.get(&l).copied() {
            self.emit(Stmt::SetFlag(f, true));
        }
    }
    /// Hand over an owned local's value (its flag is cleared after the consuming statement).
    fn take(&mut self, l: LocalIx, t: TyId) -> Operand {
        if self.needs_drop(t) {
            if let Some(f) = self.flags.get(&l).copied() {
                self.pending.push(Stmt::SetFlag(f, false));
            }
            Operand::Move(Place::local(l))
        } else {
            Operand::Copy(Place::local(l))
        }
    }
    fn scope_enter(&mut self) {
        self.scopes.push(Vec::new());
    }
    fn scope_exit(&mut self) {
        let s = self.scopes.pop().unwrap_or_default();
        for (f, p) in s.into_iter().rev() {
            let d = Self::scope_drop(f, p);
            self.emit(d);
        }
    }
    /// The drop at the end of a scope. A field with a flag of its own belongs to a local whose
    /// fields are tracked one by one (its flag is set only then), so the whole value's drop will
    /// not run, and a field stored in a box needs that box freed as well.
    fn scope_drop(f: LocalIx, p: Place) -> Stmt {
        if matches!(p.projs.as_slice(), [Proj::Field(_)]) {
            Stmt::If(Operand::Copy(Place::local(f)), vec![Stmt::Drop(p.clone()), Stmt::FreeBox(p), Stmt::SetFlag(f, false)], vec![])
        } else {
            Stmt::DropIf(f, p)
        }
    }
    fn drop_scopes_from(&mut self, depth: usize) {
        let mut out = Vec::new();
        for s in self.scopes[depth..].iter().rev() {
            for (f, p) in s.iter().rev() {
                out.push(Self::scope_drop(*f, p.clone()));
            }
        }
        for s in out {
            self.emit(s);
        }
    }
    fn block_of(&mut self, f: impl FnOnce(&mut Self)) -> Vec<Stmt> {
        self.stack.push(Vec::new());
        f(self);
        self.stack.pop().unwrap()
    }
    fn bool_tmp(&mut self, rv: Rvalue) -> Operand {
        let t = self.local("cond", T_BOOL, false);
        self.emit(Stmt::Assign(Place::local(t), rv));
        self.flush();
        Operand::Copy(Place::local(t))
    }

    // ----- entry ---------------------------------------------------------------------------

    fn lower(mut self) -> IrFunc {
        let f = self.prog.func(self.fid).clone();
        self.scope_enter();
        let mut params = Vec::new();
        for p in &self.decl.params {
            let lid = self.body.binding[&p.id];
            let lt = self.body.locals[lid as usize].ty.clone();
            let t = self.ity(&lt);
            let copy = !self.needs_drop(t);
            let (ix, mode) = match p.mode {
                ParamMode::Borrow if copy => (self.local(&p.name.name, t, false), PassMode::Value),
                ParamMode::Borrow => (self.local(&p.name.name, t, true), PassMode::Ref),
                ParamMode::Mut => (self.local(&p.name.name, t, true), PassMode::MutRef),
                ParamMode::Own => (self.owned(&p.name.name, t), PassMode::Value),
            };
            self.setup_partial(lid, ix);
            self.map.insert(lid, ix);
            params.push((ix, mode));
        }
        let own_flags: Vec<LocalIx> = params.iter().filter_map(|(ix, _)| self.flags.get(ix).copied()).collect();
        for fl in own_flags {
            self.emit(Stmt::SetFlag(fl, true));
        }
        // preconditions
        for r in &self.decl.requires {
            self.scope_enter();
            let c = self.operand(r);
            let msg = format!("precondition failed in `{}`: requires {}", f.name, self.src(r.span));
            let loc = self.loc(r.span);
            self.emit(Stmt::If(c, vec![], vec![Stmt::Panic(msg, loc)]));
            self.scope_exit();
        }
        let body = self.decl.body.as_ref().expect("body");
        if self.ret == T_UNIT && f.ret == Ty::Unit {
            self.block_stmts(body);
            self.do_return(Operand::Const(Const::Unit));
        } else {
            let ret = self.ret;
            let r = self.owned("result", ret);
            self.block_value(body, r);
            let op = self.take(r, ret);
            self.do_return(op);
        }
        self.scopes.clear();
        let mut out = Vec::new();
        for fl in &self.all_flags {
            if !params.iter().any(|(ix, _)| self.flags.get(ix) == Some(fl)) {
                out.push(Stmt::SetFlag(*fl, false));
            }
        }
        out.extend(self.stack.pop().unwrap());
        let mut name = f.name.clone();
        if !self.targs.is_empty() {
            name.push_str(&format!("<{}>", self.targs.iter().map(|t| self.prog.display(t, &[])).collect::<Vec<_>>().join(", ")));
        }
        let id = self.l.fn_map[&(self.fid, self.targs.clone())];
        IrFunc { symbol: format!("sg_{}_{}", sanitize(&f.name), id), name, source: self.fid, params, ret: self.ret, locals: self.locals, body: out }
    }

    fn do_return(&mut self, op: Operand) {
        let ret = self.ret;
        let r = self.local("ret", ret, false);
        self.emit(Stmt::Assign(Place::local(r), Rvalue::Use(op)));
        self.flush();
        if !self.decl.ensures.is_empty() {
            if let Some(rl) = self.body.result_local {
                self.map.insert(rl, r);
            }
            let name = self.prog.func(self.fid).name.clone();
            for e in &self.decl.ensures {
                self.scope_enter();
                let c = self.operand(e);
                let msg = format!("postcondition failed in `{}`: ensures {}", name, self.src(e.span));
                let loc = self.loc(e.span);
                self.emit(Stmt::If(c, vec![], vec![Stmt::Panic(msg, loc)]));
                self.scope_exit();
            }
        }
        self.drop_scopes_from(0);
        self.emit(Stmt::Return(Operand::Move(Place::local(r))));
    }

    // ----- blocks and statements -----------------------------------------------------------

    fn block_stmts(&mut self, b: &Block) {
        self.scope_enter();
        for s in &b.stmts {
            self.stmt(s);
        }
        self.scope_exit();
    }

    fn block_value(&mut self, b: &Block, dest: LocalIx) {
        self.scope_enter();
        let n = b.stmts.len();
        for (i, s) in b.stmts.iter().enumerate() {
            match (&s.kind, i + 1 == n) {
                (StmtKind::Expr(e), true) => {
                    self.scope_enter();
                    self.into_dest(e, dest);
                    self.scope_exit();
                }
                _ => self.stmt(s),
            }
        }
        self.scope_exit();
    }

    fn into_dest(&mut self, e: &Expr, dest: LocalIx) {
        match &e.kind {
            ExprKind::If { cond, then, els } => self.lower_if(cond, then, els.as_deref(), Some(dest)),
            ExprKind::IfLet { pat, scrut, then, els } => self.lower_match(scrut, &[(pat, None, ArmBody::Block(then))], Some(dest), Some(els.as_deref()), e.span),
            ExprKind::Match { scrut, arms } => {
                let arms: Vec<(&Pattern, Option<&Expr>, ArmBody)> = arms.iter().map(|a| (&a.pat, a.guard.as_ref(), ArmBody::Expr(&a.body))).collect();
                self.lower_match(scrut, &arms, Some(dest), None, e.span);
            }
            ExprKind::Block(b) | ExprKind::Unsafe { block: b, .. } => self.block_value(b, dest),
            _ => {
                let op = self.operand(e);
                self.emit(Stmt::Assign(Place::local(dest), Rvalue::Use(op)));
                self.flush();
                self.set_init(dest);
            }
        }
    }

    fn stmt(&mut self, s: &ast::Stmt) {
        match &s.kind {
            StmtKind::Let { id, name, init, .. } => {
                let lid = self.body.binding[id];
                let lt = self.body.locals[lid as usize].ty.clone();
                let t = self.ity(&lt);
                self.scope_enter();
                let op = self.operand(init);
                let scope = self.scopes.len() - 2;
                let x = self.owned_in(&name.name, t, Some(scope));
                self.setup_partial(lid, x);
                self.emit(Stmt::Assign(Place::local(x), Rvalue::Use(op)));
                self.flush();
                self.set_init(x);
                self.map.insert(lid, x);
                self.scope_exit();
            }
            StmtKind::Assign { target, op, value } => {
                self.scope_enter();
                self.assign(target, *op, value);
                self.scope_exit();
            }
            StmtKind::Expr(e) => {
                self.scope_enter();
                self.expr_stmt(e);
                self.scope_exit();
            }
            StmtKind::Return(v) => {
                self.scope_enter();
                let op = match v {
                    Some(e) => self.operand(e),
                    None => Operand::Const(Const::Unit),
                };
                self.do_return(op);
                self.scope_exit();
            }
            StmtKind::Break | StmtKind::Continue => {
                if let Some((label, depth)) = self.loops.last().copied() {
                    self.drop_scopes_from(depth);
                    self.emit(if matches!(s.kind, StmtKind::Break) { Stmt::Break(label) } else { Stmt::Continue(label) });
                }
            }
            StmtKind::While { cond, body } => {
                let lbl = self.label();
                let depth = self.scopes.len();
                self.loops.push((lbl, depth));
                let b = self.block_of(|s| {
                    s.scope_enter();
                    let c = s.operand(cond);
                    let exit = s.block_of(|s2| {
                        s2.drop_scopes_from(depth);
                        s2.emit(Stmt::Break(lbl));
                    });
                    s.emit(Stmt::If(c, vec![], exit));
                    s.block_stmts(body);
                    s.scope_exit();
                });
                self.loops.pop();
                self.emit(Stmt::Loop { label: lbl, body: b, latch: vec![] });
            }
            StmtKind::WhileLet { pat, scrut, body } => {
                let lbl = self.label();
                let depth = self.scopes.len();
                self.loops.push((lbl, depth));
                let b = self.block_of(|s| {
                    s.scope_enter();
                    let consuming = s.body.consuming.contains(&scrut.id);
                    let sty = s.ety(scrut);
                    let sp = s.scrutinee(scrut, consuming, sty);
                    let inner = s.label();
                    let match_depth = s.scopes.len();
                    let blk = s.block_of(|s2| {
                        s2.arm(&sp, sty, pat, None, ArmBody::Block(body), consuming, None, inner, match_depth);
                        if consuming && s2.needs_drop(sty) {
                            s2.emit(Stmt::Drop(sp.clone()));
                        }
                        s2.drop_scopes_from(depth);
                        s2.emit(Stmt::Break(lbl));
                    });
                    s.emit(Stmt::Block { label: inner, body: blk });
                    s.scope_exit();
                });
                self.loops.pop();
                self.emit(Stmt::Loop { label: lbl, body: b, latch: vec![] });
            }
            StmtKind::For { id, iter, body, .. } => {
                let lid = self.body.binding[id];
                self.scope_enter();
                match iter {
                    ForIter::Range { start, end, inclusive } => {
                        let a = self.operand(start);
                        let b = self.operand(end);
                        let cur = self.local("i", T_INT, false);
                        let endl = self.local("end", T_INT, false);
                        self.emit(Stmt::Assign(Place::local(cur), Rvalue::Use(a)));
                        self.emit(Stmt::Assign(Place::local(endl), Rvalue::Use(b)));
                        let lbl = self.label();
                        let depth = self.scopes.len();
                        self.loops.push((lbl, depth));
                        let loc = self.loc(s.span);
                        let incl = *inclusive;
                        let bstmts = self.block_of(|s| {
                            let cmp = if incl { BinOp::Le } else { BinOp::Lt };
                            let c = s.bool_tmp(Rvalue::Bin(cmp, T_INT, Operand::Copy(Place::local(cur)), Operand::Copy(Place::local(endl)), loc));
                            s.emit(Stmt::If(c, vec![], vec![Stmt::Break(lbl)]));
                            s.scope_enter();
                            let v = s.local(&s.body.locals[lid as usize].name.clone(), T_INT, false);
                            s.emit(Stmt::Assign(Place::local(v), Rvalue::Use(Operand::Copy(Place::local(cur)))));
                            s.map.insert(lid, v);
                            s.block_stmts(body);
                            s.scope_exit();
                        });
                        let latch = self.block_of(|s| {
                            if incl {
                                let c = s.bool_tmp(Rvalue::Bin(BinOp::Eq, T_INT, Operand::Copy(Place::local(cur)), Operand::Copy(Place::local(endl)), loc));
                                s.emit(Stmt::If(c, vec![Stmt::Break(lbl)], vec![]));
                            }
                            s.emit(Stmt::Assign(Place::local(cur), Rvalue::Bin(BinOp::Add, T_INT, Operand::Copy(Place::local(cur)), Operand::Const(Const::Int(1)), loc)));
                        });
                        self.loops.pop();
                        self.emit(Stmt::Loop { label: lbl, body: bstmts, latch });
                    }
                    ForIter::Each(it) if self.body.consuming.contains(&it.id) && self.list_elem(it).map_or(false, |e| self.needs_drop(e)) => {
                        // a consuming `for` over a temporary list: reverse it once, then take the
                        // last element each time. The list holds exactly the elements not yet
                        // visited, so a `break` or `return` drops only those, and an element moved
                        // out of the loop variable is not dropped twice.
                        let elem = self.list_elem(it).unwrap();
                        let lp = self.place_or_temp(it);
                        let loc = self.loc(s.span);
                        let unit = self.local("unit", T_UNIT, false);
                        self.emit(Stmt::Assign(Place::local(unit), Rvalue::Op(Op::Builtin(Builtin::ListReverse, vec![elem]), vec![Arg::Mut(lp.clone())], loc)));
                        let lbl = self.label();
                        let depth = self.scopes.len();
                        self.loops.push((lbl, depth));
                        let bstmts = self.block_of(|s| {
                            let len = s.local("len", T_INT, false);
                            s.emit(Stmt::Assign(Place::local(len), Rvalue::Op(Op::Builtin(Builtin::ListLen, vec![elem]), vec![Arg::Ref(lp.clone())], loc)));
                            let c = s.bool_tmp(Rvalue::Bin(BinOp::Lt, T_INT, Operand::Const(Const::Int(0)), Operand::Copy(Place::local(len)), loc));
                            s.emit(Stmt::If(c, vec![], vec![Stmt::Break(lbl)]));
                            s.scope_enter();
                            let name = s.body.locals[lid as usize].name.clone();
                            let v = s.owned(&name, elem);
                            s.emit(Stmt::Assign(Place::local(v), Rvalue::Op(Op::Builtin(Builtin::ListTakeLast, vec![elem]), vec![Arg::Mut(lp.clone())], loc)));
                            s.flush();
                            s.set_init(v);
                            s.map.insert(lid, v);
                            s.block_stmts(body);
                            s.scope_exit();
                        });
                        self.loops.pop();
                        self.emit(Stmt::Loop { label: lbl, body: bstmts, latch: vec![] });
                    }
                    ForIter::Each(it) => {
                        let lp = self.place_or_temp(it);
                        let lt = self.ety(it);
                        let elem = match self.kind(lt) {
                            TyKind::List(e) => e,
                            _ => T_UNIT,
                        };
                        let idx = self.local("idx", T_INT, false);
                        self.emit(Stmt::Assign(Place::local(idx), Rvalue::Use(Operand::Const(Const::Int(0)))));
                        let lbl = self.label();
                        let depth = self.scopes.len();
                        self.loops.push((lbl, depth));
                        let loc = self.loc(s.span);
                        let bstmts = self.block_of(|s| {
                            let len = s.local("len", T_INT, false);
                            s.emit(Stmt::Assign(Place::local(len), Rvalue::Op(Op::Builtin(Builtin::ListLen, vec![elem]), vec![Arg::Ref(lp.clone())], loc)));
                            let c = s.bool_tmp(Rvalue::Bin(BinOp::Lt, T_INT, Operand::Copy(Place::local(idx)), Operand::Copy(Place::local(len)), loc));
                            s.emit(Stmt::If(c, vec![], vec![Stmt::Break(lbl)]));
                            s.scope_enter();
                            let mut ep = lp.clone();
                            ep.projs.push(Proj::Index(Operand::Copy(Place::local(idx)), None));
                            let name = s.body.locals[lid as usize].name.clone();
                            let v = if s.needs_drop(elem) {
                                let v = s.local(&name, elem, true);
                                s.emit(Stmt::Assign(Place::local(v), Rvalue::AddrOf(ep)));
                                v
                            } else {
                                let v = s.local(&name, elem, false);
                                s.emit(Stmt::Assign(Place::local(v), Rvalue::Use(Operand::Copy(ep))));
                                v
                            };
                            s.map.insert(lid, v);
                            s.block_stmts(body);
                            s.scope_exit();
                        });
                        let latch = vec![Stmt::Assign(Place::local(idx), Rvalue::Bin(BinOp::Add, T_INT, Operand::Copy(Place::local(idx)), Operand::Const(Const::Int(1)), loc))];
                        self.loops.pop();
                        self.emit(Stmt::Loop { label: lbl, body: bstmts, latch });
                    }
                }
                self.scope_exit();
            }
        }
    }

    fn assign(&mut self, target: &Expr, op: Option<ABin>, value: &Expr) {
        let tt = self.ety(target);
        // `m[key] = value` inserts the key or replaces its value
        if let (None, ExprKind::Index { base, index }) = (op, &target.kind) {
            let bt = self.ety(base);
            if let TyKind::Map(kt, vt) = self.kind(bt) {
                let loc = self.loc(target.span);
                let v = self.operand(value);
                let vtmp = self.local("val", vt, false);
                self.emit(Stmt::Assign(Place::local(vtmp), Rvalue::Use(v)));
                self.flush();
                let mp = self.try_place(base).expect("an assigned map is a place");
                // the map gets its own copy of a key that is a place; a temporary key moves in
                let key = match self.try_place(index) {
                    Some(kp) if self.needs_drop(kt) => {
                        let ktmp = self.local("key", kt, false);
                        self.emit(Stmt::Assign(Place::local(ktmp), Rvalue::Op(Op::Clone(kt), vec![Arg::Ref(kp)], loc)));
                        Operand::Move(Place::local(ktmp))
                    }
                    Some(kp) => Operand::Copy(kp),
                    None => self.operand(index),
                };
                self.emit(Stmt::Eval(Rvalue::Op(Op::Builtin(Builtin::MapSet, vec![kt, vt]), vec![Arg::Mut(mp), Arg::Val(key), Arg::Val(Operand::Move(Place::local(vtmp)))], loc)));
                self.flush();
                return;
            }
        }
        match op {
            None => {
                let v = self.operand(value);
                let tmp = self.local("val", tt, false);
                self.emit(Stmt::Assign(Place::local(tmp), Rvalue::Use(v)));
                self.flush();
                let p = self.try_place(target).expect("assignment target is a place");
                if let (Some(ff), true) = (self.field_flags.get(&p.local).cloned(), p.projs.len() == 1) {
                    if let Proj::Field(i) = p.projs[0] {
                        // a field of a variable tracked field by field
                        self.to_field_flags(p.local);
                        match ff.get(i as usize).copied().flatten() {
                            Some(f) => {
                                self.emit(Stmt::DropIf(f, p.clone()));
                                self.emit(Stmt::Assign(p, Rvalue::Use(Operand::Move(Place::local(tmp)))));
                                self.emit(Stmt::SetFlag(f, true));
                            }
                            None => self.emit(Stmt::Assign(p, Rvalue::Use(Operand::Move(Place::local(tmp))))),
                        }
                        return;
                    }
                }
                if p.projs.is_empty() && self.flags.contains_key(&p.local) {
                    let f = self.flags[&p.local];
                    if let Some(ff) = self.field_flags.get(&p.local).cloned() {
                        for (i, fl) in ff.iter().enumerate() {
                            if let Some(fl) = fl {
                                self.emit(Stmt::DropIf(*fl, p.field(i as u32)));
                            }
                        }
                    }
                    self.emit(Stmt::DropIf(f, p.clone()));
                    self.emit(Stmt::Assign(p.clone(), Rvalue::Use(Operand::Move(Place::local(tmp)))));
                    self.emit(Stmt::SetFlag(f, true));
                } else {
                    if self.needs_drop(tt) {
                        self.emit(Stmt::Drop(p.clone()));
                    }
                    self.emit(Stmt::Assign(p, Rvalue::Use(Operand::Move(Place::local(tmp)))));
                }
            }
            Some(ABin::Add) if tt == T_STR => {
                // `s += f"..."`: formatted straight into `s`, without a temporary string
                if let (ExprKind::FStr(parts), Some(dest)) = (&value.kind, self.plain_local(target)) {
                    if self.formats_into(parts, dest) {
                        let p = self.try_place(target).expect("place");
                        let loc = self.loc(value.span);
                        self.format_into(&p, parts, loc);
                        return;
                    }
                }
                let rhs = self.place_or_temp(value);
                let p = self.try_place(target).expect("place");
                let loc = self.loc(target.span);
                self.emit(Stmt::Eval(Rvalue::Op(Op::Builtin(Builtin::StrPush, vec![]), vec![Arg::Mut(p), Arg::Ref(rhs)], loc)));
            }
            Some(o) => {
                let v = self.operand(value);
                let p = self.try_place(target).expect("place");
                let loc = self.loc(target.span);
                let bop = bin_of(o);
                self.emit(Stmt::Assign(p.clone(), Rvalue::Bin(bop, tt, Operand::Copy(p), v, loc)));
                self.flush();
            }
        }
    }

    fn expr_stmt(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::If { cond, then, els } => self.lower_if(cond, then, els.as_deref(), None),
            ExprKind::IfLet { pat, scrut, then, els } => self.lower_match(scrut, &[(pat, None, ArmBody::Block(then))], None, Some(els.as_deref()), e.span),
            ExprKind::Match { scrut, arms } => {
                let arms: Vec<(&Pattern, Option<&Expr>, ArmBody)> = arms.iter().map(|a| (&a.pat, a.guard.as_ref(), ArmBody::Expr(&a.body))).collect();
                self.lower_match(scrut, &arms, None, None, e.span);
            }
            ExprKind::Block(b) | ExprKind::Unsafe { block: b, .. } => self.block_stmts(b),
            _ => {
                if let Some(p) = self.try_place(e) {
                    let t = self.ety(e);
                    if !self.needs_drop(t) {
                        let tmp = self.local("unused", t, false);
                        self.emit(Stmt::Assign(Place::local(tmp), Rvalue::Use(Operand::Copy(p))));
                    }
                    return;
                }
                if matches!(e.kind, ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Unit) {
                    return;
                }
                let t = self.ety(e);
                let rv = self.rvalue(e);
                if self.needs_drop(t) {
                    let d = self.owned("discard", t);
                    self.emit(Stmt::Assign(Place::local(d), rv));
                    self.flush();
                    self.set_init(d);
                } else if t != T_UNIT && matches!(rv, Rvalue::Op(..)) {
                    // a built-in operation builds its result for its destination's type, so an
                    // ignored result still gets a place of the right type
                    let d = self.local("discard", t, false);
                    self.emit(Stmt::Assign(Place::local(d), rv));
                    self.flush();
                } else {
                    self.emit(Stmt::Eval(rv));
                    self.flush();
                }
            }
        }
    }

    // ----- expressions ---------------------------------------------------------------------

    /// An owned value of `e` (moved or copied out of a place, or computed).
    fn operand(&mut self, e: &Expr) -> Operand {
        let t = self.ety(e);
        if matches!(e.kind, ExprKind::If { .. } | ExprKind::IfLet { .. } | ExprKind::Match { .. } | ExprKind::Block(_) | ExprKind::Unsafe { .. }) {
            let d = self.owned("tmp", t);
            self.into_dest(e, d);
            return self.take(d, t);
        }
        if self.is_never(e) {
            self.expr_stmt(e);
            return Operand::Const(Const::Zero(t));
        }
        if let Some(p) = self.try_place(e) {
            if !self.needs_drop(t) {
                return Operand::Copy(p);
            }
            return self.move_out(p);
        }
        match &e.kind {
            ExprKind::Int(v) => return Operand::Const(Const::Int(*v as i64)),
            ExprKind::Float(v) => return Operand::Const(Const::Float(*v)),
            ExprKind::Bool(b) => return Operand::Const(Const::Bool(*b)),
            ExprKind::Str(s) => return Operand::Const(Const::Str(s.clone())),
            ExprKind::Unit => return Operand::Const(Const::Unit),
            _ => {}
        }
        if let Some(Res::Const(c)) = self.body.res.get(&e.id) {
            return Operand::Const(const_of(self.prog.consts[*c as usize].value.as_ref()));
        }
        if let Some(Res::FnRef(f)) = self.body.res.get(&e.id).cloned() {
            if let Ty::Fn(..) = self.body.ty(e.id) {
                return Operand::Const(Const::Func(self.l.instance(f, Vec::new())));
            }
            return Operand::Const(self.fn_address(f));
        }
        let rv = self.rvalue(e);
        if self.needs_drop(t) {
            let d = self.owned("tmp", t);
            self.emit(Stmt::Assign(Place::local(d), rv));
            self.flush();
            self.set_init(d);
            self.take(d, t)
        } else {
            let d = self.local("tmp", t, false);
            self.emit(Stmt::Assign(Place::local(d), rv));
            self.flush();
            Operand::Copy(Place::local(d))
        }
    }

    /// The place of a place expression; index and base sub-expressions are evaluated.
    fn try_place(&mut self, e: &Expr) -> Option<Place> {
        match &e.kind {
            ExprKind::Name(_) | ExprKind::SelfValue => match self.body.res.get(&e.id) {
                Some(Res::Local(l)) => self.map.get(l).map(|ix| Place::local(*ix)),
                _ => None,
            },
            ExprKind::Field { base, .. } => match self.body.res.get(&e.id) {
                Some(Res::Field(i)) => {
                    let i = *i;
                    let bp = self.place_or_temp(base);
                    Some(bp.field(i))
                }
                _ => None,
            },
            ExprKind::Index { base, index } => {
                let bp = self.place_or_temp(base);
                let loc = self.loc(e.span);
                let mut p = bp;
                let bt = self.ety(base);
                if let TyKind::Map(..) = self.kind(bt) {
                    // the key is borrowed where it is, or held in a temporary
                    let kp = self.place_or_temp(index);
                    p.projs.push(Proj::Key(kp, loc));
                } else {
                    let i = self.operand(index);
                    p.projs.push(Proj::Index(i, Some(loc)));
                }
                Some(p)
            }
            _ => None,
        }
    }

    /// A place holding the value of `e`, borrowing it if it is a place, otherwise computing it
    /// into a temporary dropped at the end of the enclosing statement.
    /// The element type of a list-typed expression.
    fn list_elem(&mut self, e: &Expr) -> Option<TyId> {
        let t = self.ety(e);
        match self.kind(t) {
            TyKind::List(el) => Some(el),
            _ => None,
        }
    }

    fn place_or_temp(&mut self, e: &Expr) -> Place {
        if let Some(p) = self.try_place(e) {
            return p;
        }
        let t = self.ety(e);
        let d = self.owned("tmp", t);
        if matches!(e.kind, ExprKind::If { .. } | ExprKind::IfLet { .. } | ExprKind::Match { .. } | ExprKind::Block(_) | ExprKind::Unsafe { .. }) {
            self.into_dest(e, d);
        } else {
            let op = self.operand(e);
            self.emit(Stmt::Assign(Place::local(d), Rvalue::Use(op)));
            self.flush();
            self.set_init(d);
        }
        Place::local(d)
    }

    fn move_out(&mut self, p: Place) -> Operand {
        let root = p.local;
        if let Some(ff) = self.field_flags.get(&root).cloned() {
            match p.projs.first() {
                None => {
                    self.pending.push(Stmt::SetFlag(self.flags[&root], false));
                    for f in ff.iter().flatten() {
                        self.pending.push(Stmt::SetFlag(*f, false));
                    }
                }
                Some(Proj::Field(i)) => {
                    let i = *i;
                    self.to_field_flags(root);
                    if p.projs.len() > 1 {
                        let fty = match self.kind(self.locals[root as usize].ty) {
                            TyKind::Struct(fs) => fs[i as usize].1,
                            _ => T_UNIT,
                        };
                        let mut drops = Vec::new();
                        self.drop_except(&Place::local(root).field(i), fty, &[p.projs[1..].to_vec()], &mut drops);
                        self.pending.extend(drops);
                    }
                    if let Some(Some(f)) = ff.get(i as usize) {
                        self.pending.push(Stmt::SetFlag(*f, false));
                    }
                    // the field's contents are gone; a field stored in a box of its own frees it
                    self.pending.push(Stmt::FreeBox(Place::local(root).field(i)));
                }
                _ => {}
            }
            return Operand::Move(p);
        }
        if !p.projs.is_empty() {
            let rt = self.locals[root as usize].ty;
            let mut drops = Vec::new();
            self.drop_except(&Place::local(root), rt, &[p.projs.clone()], &mut drops);
            self.pending.extend(drops);
        }
        if let Some(f) = self.flags.get(&root).copied() {
            self.pending.push(Stmt::SetFlag(f, false));
        }
        Operand::Move(p)
    }

    /// Drop every part of `base` except the given sub-paths (which were moved out).
    fn drop_except(&mut self, base: &Place, ty: TyId, moved: &[Vec<Proj>], out: &mut Vec<Stmt>) {
        if moved.iter().any(|m| m.is_empty()) || !self.needs_drop(ty) {
            return;
        }
        if moved.is_empty() {
            out.push(Stmt::Drop(base.clone()));
            return;
        }
        match self.kind(ty) {
            TyKind::Struct(fs) => {
                for (i, (_, ft)) in fs.iter().enumerate() {
                    let sub: Vec<Vec<Proj>> = moved.iter().filter(|m| matches!(m[0], Proj::Field(j) if j == i as u32)).map(|m| m[1..].to_vec()).collect();
                    self.drop_except(&base.field(i as u32), *ft, &sub, out);
                    // a field moved out of, or dropped, here may live in a box of its own
                    out.push(Stmt::FreeBox(base.field(i as u32)));
                }
            }
            TyKind::Enum(vs) => {
                // only one variant can be present: the one the moved paths go through
                let v = moved.iter().find_map(|m| match m[0] {
                    Proj::VariantField(v, _) => Some(v),
                    _ => None,
                });
                match v {
                    Some(v) => {
                        for (i, ft) in vs[v as usize].1.iter().enumerate() {
                            let sub: Vec<Vec<Proj>> =
                                moved.iter().filter(|m| matches!(m[0], Proj::VariantField(w, j) if w == v && j == i as u32)).map(|m| m[1..].to_vec()).collect();
                            self.drop_except(&base.variant_field(v, i as u32), *ft, &sub, out);
                            out.push(Stmt::FreeBox(base.variant_field(v, i as u32)));
                        }
                    }
                    None => out.push(Stmt::Drop(base.clone())),
                }
            }
            _ => out.push(Stmt::Drop(base.clone())),
        }
    }

    fn rvalue(&mut self, e: &Expr) -> Rvalue {
        let loc = self.loc(e.span);
        match &e.kind {
            ExprKind::Unary { op, expr } => {
                let t = self.ety(expr);
                let a = self.operand(expr);
                Rvalue::Un(if *op == AUn::Neg { UnOp::Neg } else { UnOp::Not }, t, a, loc)
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, loc),
            ExprKind::Call { args, .. } => self.call(e, None, args),
            ExprKind::MethodCall { receiver, args, .. } => {
                let recv = match self.body.res.get(&e.id) {
                    Some(Res::Method { .. }) => Some(&**receiver),
                    _ => None,
                };
                self.call(e, recv, args)
            }
            ExprKind::StructLit { fields, .. } => {
                let t = self.ety(e);
                let n = match self.kind(t) {
                    TyKind::Struct(fs) => fs.len(),
                    _ => 0,
                };
                let defs: Vec<String> = match self.kind(t) {
                    TyKind::Struct(fs) => fs.iter().map(|(n, _)| n.clone()).collect(),
                    _ => vec![],
                };
                let mut ops: Vec<Option<Operand>> = vec![None; n];
                for fi in fields {
                    let v = self.operand(&fi.value);
                    if let Some(i) = defs.iter().position(|d| *d == fi.name.name) {
                        ops[i] = Some(v);
                    }
                }
                Rvalue::Struct(t, ops.into_iter().map(|o| o.unwrap_or(Operand::Const(Const::Unit))).collect())
            }
            ExprKind::List(items) => {
                let t = self.ety(e);
                let ops = items.iter().map(|x| self.operand(x)).collect();
                Rvalue::List(t, ops)
            }
            ExprKind::FStr(parts) => {
                let buf = self.owned("fmt", T_STR);
                self.emit(Stmt::Assign(Place::local(buf), Rvalue::Op(Op::Builtin(Builtin::StrNew, vec![]), vec![], loc)));
                self.set_init(buf);
                self.format_into(&Place::local(buf), parts, loc);
                Rvalue::Use(self.take(buf, T_STR))
            }
            ExprKind::Try(inner) => self.try_op(e, inner),
            ExprKind::Name(_) | ExprKind::Field { .. } => match self.body.res.get(&e.id).cloned() {
                Some(Res::Const(c)) => Rvalue::Use(Operand::Const(const_of(self.prog.consts[c as usize].value.as_ref()))),
                Some(Res::FnRef(_)) => Rvalue::Use(self.operand(e)),
                Some(Res::Variant { variant, .. }) => {
                    let t = self.ety(e);
                    Rvalue::Variant(t, variant, vec![])
                }
                _ => Rvalue::Use(Operand::Const(Const::Unit)),
            },
            _ => {
                let op = self.operand(e);
                Rvalue::Use(op)
            }
        }
    }

    fn binary(&mut self, op: ABin, lhs: &Expr, rhs: &Expr, loc: Loc) -> Rvalue {
        let lt = self.ety(lhs);
        match op {
            ABin::And | ABin::Or => {
                let res = self.local("logic", T_BOOL, false);
                let a = self.operand(lhs);
                self.emit(Stmt::Assign(Place::local(res), Rvalue::Use(a)));
                self.flush();
                let rest = self.block_of(|s| {
                    let b = s.operand(rhs);
                    s.emit(Stmt::Assign(Place::local(res), Rvalue::Use(b)));
                    s.flush();
                });
                let c = Operand::Copy(Place::local(res));
                if op == ABin::And {
                    self.emit(Stmt::If(c, rest, vec![]));
                } else {
                    self.emit(Stmt::If(c, vec![], rest));
                }
                Rvalue::Use(Operand::Copy(Place::local(res)))
            }
            _ => {
                let scalar = matches!(self.kind(lt), TyKind::Int | TyKind::Float | TyKind::Prim(_) | TyKind::Bool | TyKind::Unit);
                let bop = bin_of(op);
                if scalar {
                    let a = self.operand(lhs);
                    let b = self.operand(rhs);
                    return Rvalue::Bin(bop, lt, a, b, loc);
                }
                let a = self.place_or_temp(lhs);
                let b = self.place_or_temp(rhs);
                match op {
                    ABin::Add => Rvalue::Op(Op::Concat, vec![Arg::Ref(a), Arg::Ref(b)], loc),
                    ABin::Eq => Rvalue::Op(Op::Eq(lt), vec![Arg::Ref(a), Arg::Ref(b)], loc),
                    ABin::Ne => {
                        let eq = self.bool_tmp(Rvalue::Op(Op::Eq(lt), vec![Arg::Ref(a), Arg::Ref(b)], loc));
                        Rvalue::Un(UnOp::Not, T_BOOL, eq, loc)
                    }
                    _ => Rvalue::Op(Op::Compare(lt, bop), vec![Arg::Ref(a), Arg::Ref(b)], loc),
                }
            }
        }
    }

    fn arg_for(&mut self, e: &Expr, mode: ParamMode, pty: &Ty) -> Arg {
        let t = self.l.intern(pty);
        match mode {
            ParamMode::Borrow if !self.needs_drop(t) => Arg::Val(self.operand(e)),
            ParamMode::Borrow => Arg::Ref(self.place_or_temp(e)),
            ParamMode::Mut => Arg::Mut(self.try_place(e).expect("mut argument is a place")),
            ParamMode::Own => Arg::Val(self.operand(e)),
        }
    }

    fn lower_args(&mut self, fd: &st::FnDef, targs: &[Ty], receiver: Option<&Expr>, args: &[ast::Arg]) -> Vec<Arg> {
        let mut out = Vec::new();
        if let (Some(r), Some(mode)) = (receiver, fd.self_mode) {
            let pty = match fd.self_ty() {
                Some(t) => t.subst(targs),
                None => {
                    // universal methods (`clone`, `to_string`): the receiver's own type
                    let t = self.body.ty(r.id).clone();
                    t.subst(&self.targs)
                }
            };
            out.push(self.arg_for(r, mode, &pty));
        }
        for (i, a) in args.iter().enumerate() {
            let (mode, pty) = match fd.params.get(i) {
                Some(p) => (p.mode, p.ty.subst(targs)),
                None => (ParamMode::Borrow, Ty::Str),
            };
            out.push(self.arg_for(&a.expr, mode, &pty));
        }
        out
    }

    /// Make a foreign function known to the backend, which declares it.
    fn declare_extern(&mut self, fd: &st::FnDef, sym: &str) {
        let params: Vec<TyId> = fd.params.iter().map(|p| self.l.intern(&p.ty)).collect();
        let muts: Vec<bool> = fd.params.iter().map(|p| p.mode == ParamMode::Mut).collect();
        let ret = self.l.intern(&fd.ret);
        if self.l.extern_seen.insert(sym.to_string(), ()).is_none() {
            self.l.externs.push(IrExtern { symbol: sym.to_string(), params, muts, ret });
        }
    }

    /// The address C code calls for a function handed over as a callback.
    fn fn_address(&mut self, f: FnId) -> Const {
        let fd = self.prog.func(f).clone();
        match &fd.kind {
            FnKind::Extern(_, sym) => {
                self.declare_extern(&fd, sym);
                Const::ExternFn(sym.clone())
            }
            _ => Const::Fn(self.l.instance(f, Vec::new())),
        }
    }

    fn call(&mut self, e: &Expr, receiver: Option<&Expr>, args: &[ast::Arg]) -> Rvalue {
        let loc = self.loc(e.span);
        let res = self.body.res.get(&e.id).cloned();
        match res {
            Some(Res::PtrCall) => {
                // a call through a C function pointer: the callee is the expression
                let ExprKind::Call { callee, .. } = &e.kind else { unreachable!("a pointer call is a call expression") };
                let ft = self.body.ty(callee.id).clone().subst(&self.targs);
                let Ty::CFn(ps, r) = &ft else { unreachable!("the callee is a C function pointer") };
                let (ps, r) = (ps.clone(), (**r).clone());
                let fp = self.operand(callee);
                let a = args.iter().zip(ps.iter()).map(|(a, pt)| self.arg_for(&a.expr, ParamMode::Borrow, pt)).collect();
                let ft = self.l.intern(&ft);
                let ret = self.l.intern(&r);
                Rvalue::Extern(Callee::Pointer(fp, ft), a, ret, loc)
            }
            Some(Res::ValueCall) => {
                // a call through a function value: the callee is the expression
                let ExprKind::Call { callee, .. } = &e.kind else { unreachable!("a value call is a call expression") };
                let ft = self.body.ty(callee.id).clone().subst(&self.targs);
                let Ty::Fn(ps, r) = &ft else { unreachable!("the callee is a function value") };
                let (ps, r) = (ps.clone(), (**r).clone());
                let fp = self.operand(callee);
                let a = args.iter().zip(ps.iter()).map(|(a, pt)| self.arg_for(&a.expr, ParamMode::Borrow, pt)).collect();
                let ft = self.l.intern(&ft);
                let ret = self.l.intern(&r);
                Rvalue::Extern(Callee::Value(fp, ft), a, ret, loc)
            }
            Some(Res::Variant { variant, .. }) => {
                let t = self.ety(e);
                let ops = args.iter().map(|a| self.operand(&a.expr)).collect();
                Rvalue::Variant(t, variant, ops)
            }
            Some(Res::Fn { id, targs }) | Some(Res::Method { id, targs }) => {
                let targs: Vec<Ty> = targs.iter().map(|t| normalize(&t.subst(&self.targs))).collect();
                let fd = self.prog.func(id).clone();
                match &fd.kind {
                    FnKind::User(_) => {
                        let fi = self.l.instance(id, targs.clone());
                        let a = self.lower_args(&fd, &targs, receiver, args);
                        Rvalue::Call(fi, a)
                    }
                    FnKind::Extern(_, sym) => {
                        // strings and lists are borrowed, numbers passed by value
                        let a = self.lower_args(&fd, &[], None, args);
                        self.declare_extern(&fd, sym);
                        let ret = self.l.intern(&fd.ret);
                        Rvalue::Extern(Callee::Symbol(sym.clone()), a, ret, loc)
                    }
                    FnKind::Builtin(b) => self.builtin(e, *b, &fd, &targs, receiver, args, loc),
                }
            }
            _ => Rvalue::Use(Operand::Const(Const::Unit)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn builtin(&mut self, e: &Expr, b: Builtin, fd: &st::FnDef, targs: &[Ty], receiver: Option<&Expr>, args: &[ast::Arg], loc: Loc) -> Rvalue {
        let tys: Vec<TyId> = targs.iter().map(|t| self.l.intern(t)).collect();
        match b {
            Builtin::Print | Builtin::Println | Builtin::Eprint | Builtin::Eprintln => {
                let t = tys[0];
                let sp = if t == T_STR {
                    self.place_or_temp(&args[0].expr)
                } else {
                    let vp = self.place_or_temp(&args[0].expr);
                    let buf = self.owned("buf", T_STR);
                    self.emit(Stmt::Assign(Place::local(buf), Rvalue::Op(Op::Builtin(Builtin::StrNew, vec![]), vec![], loc)));
                    self.set_init(buf);
                    self.emit(Stmt::Eval(Rvalue::Op(Op::Show(t, FSpec::Display), vec![Arg::Mut(Place::local(buf)), Arg::Ref(vp)], loc)));
                    Place::local(buf)
                };
                let newline = matches!(b, Builtin::Println | Builtin::Eprintln);
                let stderr = matches!(b, Builtin::Eprint | Builtin::Eprintln);
                Rvalue::Op(Op::Print { newline, stderr }, vec![Arg::Ref(sp)], loc)
            }
            Builtin::Panic => {
                let p = self.place_or_temp(&args[0].expr);
                Rvalue::Op(Op::Panic, vec![Arg::Ref(p)], loc)
            }
            Builtin::Assert => {
                let c = self.operand(&args[0].expr);
                let fail = if args.len() == 2 {
                    let mp = self.place_or_temp(&args[1].expr);
                    vec![Stmt::Eval(Rvalue::Op(Op::Panic, vec![Arg::Ref(mp)], loc))]
                } else {
                    vec![Stmt::Panic(format!("assertion failed: {}", self.src(args[0].expr.span)), loc)]
                };
                self.emit(Stmt::If(c, vec![], fail));
                Rvalue::Use(Operand::Const(Const::Unit))
            }
            Builtin::ToString => {
                let r = receiver.expect("receiver");
                let t = self.ety(r);
                let vp = self.place_or_temp(r);
                let buf = self.owned("str", T_STR);
                self.emit(Stmt::Assign(Place::local(buf), Rvalue::Op(Op::Builtin(Builtin::StrNew, vec![]), vec![], loc)));
                self.set_init(buf);
                self.emit(Stmt::Eval(Rvalue::Op(Op::Show(t, FSpec::Display), vec![Arg::Mut(Place::local(buf)), Arg::Ref(vp)], loc)));
                Rvalue::Use(self.take(buf, T_STR))
            }
            Builtin::Clone => {
                let r = receiver.expect("receiver");
                let t = self.ety(r);
                if !self.needs_drop(t) {
                    return Rvalue::Use(self.operand(r));
                }
                let vp = self.place_or_temp(r);
                Rvalue::Op(Op::Clone(t), vec![Arg::Ref(vp)], loc)
            }
            Builtin::OptUnwrap | Builtin::OptExpect | Builtin::ResUnwrap | Builtin::ResExpect => {
                let r = receiver.expect("receiver");
                let st = self.ety(r);
                let v = self.operand(r);
                let msg = if matches!(b, Builtin::OptExpect | Builtin::ResExpect) { Some(self.place_or_temp(&args[0].expr)) } else { None };
                let m = self.local("unwrap", st, false);
                self.emit(Stmt::Assign(Place::local(m), Rvalue::Use(v)));
                self.flush();
                let tag = self.local("tag", T_INT, false);
                self.emit(Stmt::Assign(Place::local(tag), Rvalue::Tag(Place::local(m))));
                let bad = self.bool_tmp(Rvalue::Bin(BinOp::Eq, T_INT, Operand::Copy(Place::local(tag)), Operand::Const(Const::Int(1)), loc));
                let is_result = matches!(b, Builtin::ResUnwrap | Builtin::ResExpect);
                let fail = self.block_of(|s| {
                    if !is_result {
                        match &msg {
                            Some(mp) => s.emit(Stmt::Eval(Rvalue::Op(Op::Panic, vec![Arg::Ref(mp.clone())], loc))),
                            None => s.emit(Stmt::Panic("called `unwrap()` on `None`".into(), loc)),
                        }
                        return;
                    }
                    let et = match s.kind(st) {
                        TyKind::Enum(vs) => vs[1].1[0],
                        _ => T_UNIT,
                    };
                    let buf = s.local("panic_msg", T_STR, false);
                    s.emit(Stmt::Assign(Place::local(buf), Rvalue::Op(Op::Builtin(Builtin::StrNew, vec![]), vec![], loc)));
                    match &msg {
                        Some(mp) => {
                            s.emit(Stmt::Eval(Rvalue::Op(Op::Show(T_STR, FSpec::Display), vec![Arg::Mut(Place::local(buf)), Arg::Ref(mp.clone())], loc)));
                            s.emit(Stmt::Eval(Rvalue::Op(Op::AppendLit(": ".into()), vec![Arg::Mut(Place::local(buf))], loc)));
                        }
                        None => s.emit(Stmt::Eval(Rvalue::Op(Op::AppendLit("called `unwrap()` on `Err`: ".into()), vec![Arg::Mut(Place::local(buf))], loc))),
                    }
                    s.emit(Stmt::Eval(Rvalue::Op(Op::Show(et, FSpec::Debug), vec![Arg::Mut(Place::local(buf)), Arg::Ref(Place::local(m).variant_field(1, 0))], loc)));
                    s.emit(Stmt::Eval(Rvalue::Op(Op::Panic, vec![Arg::Ref(Place::local(buf))], loc)));
                });
                self.emit(Stmt::If(bad, fail, vec![]));
                Rvalue::Use(Operand::Move(Place::local(m).variant_field(0, 0)))
            }
            // `s.push(f"...")`: formatted straight into `s`, as for `s += f"..."`
            Builtin::StrPush
                if matches!((receiver, args), (Some(r), [a]) if matches!(&a.expr.kind, ExprKind::FStr(_)) && self.plain_local(r).is_some_and(|d| match &a.expr.kind {
                    ExprKind::FStr(parts) => self.formats_into(parts, d),
                    _ => false,
                })) =>
            {
                let (Some(r), [a]) = (receiver, args) else { unreachable!("checked above") };
                let ExprKind::FStr(parts) = &a.expr.kind else { unreachable!("checked above") };
                let p = self.try_place(r).expect("a string variable is a place");
                self.format_into(&p, parts, loc);
                Rvalue::Use(Operand::Const(Const::Unit))
            }
            _ => {
                let a = self.lower_args(fd, targs, receiver, args);
                let _ = e;
                let mut tys = tys;
                // number methods are shared between number types: the backend needs the receiver's
                if tys.is_empty() && b.on_numbers() {
                    if let Some(r) = receiver {
                        tys.push(self.ety(r));
                    }
                }
                Rvalue::Op(Op::Builtin(b, tys), a, loc)
            }
        }
    }

    /// Append the parts of an f-string to the string at `dest`.
    fn format_into(&mut self, dest: &Place, parts: &[FStrPart], loc: Loc) {
        for p in parts {
            match p {
                FStrPart::Lit(s) => self.emit(Stmt::Eval(Rvalue::Op(Op::AppendLit(s.clone()), vec![Arg::Mut(dest.clone())], loc))),
                FStrPart::Expr(x, spec) => {
                    let t = self.ety(x);
                    let vp = self.place_or_temp(x);
                    self.emit(Stmt::Eval(Rvalue::Op(Op::Show(t, *spec), vec![Arg::Mut(dest.clone()), Arg::Ref(vp)], loc)));
                }
            }
        }
    }

    /// The body local that `e` names, when it is a plain variable (or `self`).
    fn plain_local(&self, e: &Expr) -> Option<LocalId> {
        match (&e.kind, self.body.res.get(&e.id)) {
            (ExprKind::Name(_) | ExprKind::SelfValue, Some(Res::Local(l))) => Some(*l),
            _ => None,
        }
    }

    /// Can an f-string be formatted straight into the string variable `dest`, instead of into a
    /// temporary that is appended afterwards? Only if no part can see the variable half-written:
    /// no part mentions it, and nothing can leave the statement early (`?`, or a block that may
    /// `return`, `break` or `continue`). A panic part-way leaves nothing observable behind.
    fn formats_into(&self, parts: &[FStrPart], dest: LocalId) -> bool {
        fn plain(me: &FnLower, e: &Expr, dest: LocalId) -> bool {
            let all = |xs: &mut dyn Iterator<Item = &Expr>| {
                for x in xs {
                    if !plain(me, x, dest) {
                        return false;
                    }
                }
                true
            };
            match &e.kind {
                ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Unit | ExprKind::SelfType => true,
                ExprKind::Name(_) | ExprKind::SelfValue => !matches!(me.body.res.get(&e.id), Some(Res::Local(l)) if *l == dest),
                ExprKind::FStr(ps) => all(&mut ps.iter().filter_map(|p| match p {
                    FStrPart::Expr(x, _) => Some(&**x),
                    FStrPart::Lit(_) => None,
                })),
                ExprKind::Field { base, .. } => plain(me, base, dest),
                ExprKind::Call { callee, args } => plain(me, callee, dest) && all(&mut args.iter().map(|a| &a.expr)),
                ExprKind::MethodCall { receiver, args, .. } => plain(me, receiver, dest) && all(&mut args.iter().map(|a| &a.expr)),
                ExprKind::Index { base, index } => plain(me, base, dest) && plain(me, index, dest),
                ExprKind::Unary { expr, .. } => plain(me, expr, dest),
                ExprKind::Binary { lhs, rhs, .. } => plain(me, lhs, dest) && plain(me, rhs, dest),
                ExprKind::StructLit { path, fields } => plain(me, path, dest) && all(&mut fields.iter().map(|f| &f.value)),
                ExprKind::List(xs) => all(&mut xs.iter()),
                ExprKind::If { .. } | ExprKind::IfLet { .. } | ExprKind::Match { .. } | ExprKind::Block(_) | ExprKind::Unsafe { .. } | ExprKind::Try(_) => false,
            }
        }
        parts.iter().all(|p| match p {
            FStrPart::Lit(_) => true,
            FStrPart::Expr(x, _) => plain(self, x, dest),
        })
    }

    fn try_op(&mut self, e: &Expr, inner: &Expr) -> Rvalue {
        let loc = self.loc(e.span);
        let it = self.ety(inner);
        let v = self.operand(inner);
        let m = self.local("try", it, false);
        self.emit(Stmt::Assign(Place::local(m), Rvalue::Use(v)));
        self.flush();
        let tag = self.local("tag", T_INT, false);
        self.emit(Stmt::Assign(Place::local(tag), Rvalue::Tag(Place::local(m))));
        let bad = self.bool_tmp(Rvalue::Bin(BinOp::Eq, T_INT, Operand::Copy(Place::local(tag)), Operand::Const(Const::Int(1)), loc));
        let is_result = matches!(&self.kind(it), TyKind::Enum(vs) if vs.len() == 2 && vs[1].0 == "Err");
        let ret = self.ret;
        let early = self.block_of(|s| {
            let r = if is_result {
                Rvalue::Variant(ret, 1, vec![Operand::Move(Place::local(m).variant_field(1, 0))])
            } else {
                Rvalue::Variant(ret, 1, vec![])
            };
            let tmp = s.local("early", ret, false);
            s.emit(Stmt::Assign(Place::local(tmp), r));
            s.do_return(Operand::Move(Place::local(tmp)));
        });
        self.emit(Stmt::If(bad, early, vec![]));
        Rvalue::Use(Operand::Move(Place::local(m).variant_field(0, 0)))
    }

    // ----- if and match --------------------------------------------------------------------

    fn lower_if(&mut self, cond: &Expr, then: &Block, els: Option<&Expr>, dest: Option<LocalIx>) {
        let c = self.operand(cond);
        let t = self.block_of(|s| match dest {
            Some(d) => s.block_value(then, d),
            None => s.block_stmts(then),
        });
        let f = self.block_of(|s| {
            if let Some(x) = els {
                match dest {
                    Some(d) => s.into_dest(x, d),
                    None => s.expr_stmt(x),
                }
            }
        });
        self.emit(Stmt::If(c, t, f));
    }

    fn scrutinee(&mut self, scrut: &Expr, consuming: bool, sty: TyId) -> Place {
        if consuming {
            let v = self.operand(scrut);
            let m = self.local("scrut", sty, false);
            self.emit(Stmt::Assign(Place::local(m), Rvalue::Use(v)));
            self.flush();
            Place::local(m)
        } else {
            self.place_or_temp(scrut)
        }
    }

    /// `els`: `None` for `match`; `Some(else-branch)` for `if let` (the branch may be absent).
    fn lower_match(&mut self, scrut: &Expr, arms: &[(&Pattern, Option<&Expr>, ArmBody)], dest: Option<LocalIx>, els: Option<Option<&Expr>>, span: Span) {
        let consuming = self.body.consuming.contains(&scrut.id);
        let sty = self.ety(scrut);
        let sp = self.scrutinee(scrut, consuming, sty);
        let exit = self.label();
        let depth = self.scopes.len();
        let loc = self.loc(span);
        let body = self.block_of(|s| {
            for (pat, guard, ab) in arms {
                s.arm(&sp, sty, pat, *guard, *ab, consuming, dest, exit, depth);
            }
            match els {
                Some(e) => {
                    if consuming && s.needs_drop(sty) {
                        s.emit(Stmt::Drop(sp.clone()));
                    }
                    if let Some(x) = e {
                        match dest {
                            Some(d) => s.into_dest(x, d),
                            None => s.expr_stmt(x),
                        }
                    }
                }
                None => s.emit(Stmt::Panic("no match arm matched (compiler bug: the match was checked to be exhaustive)".into(), loc)),
            }
        });
        self.emit(Stmt::Block { label: exit, body });
    }

    fn flatten(&mut self, place: Place, ty: TyId, pat: &Pattern, checks: &mut Vec<Check>, binds: &mut Vec<(LocalId, Place, TyId)>) {
        match &pat.kind {
            PatKind::Wild => {}
            PatKind::Bind(_) => {
                if let Some(l) = self.body.binding.get(&pat.id) {
                    binds.push((*l, place, ty));
                }
            }
            PatKind::Int(v) => checks.push(Check::Int(place, ty, *v as i64)),
            PatKind::Bool(b) => checks.push(Check::Bool(place, *b)),
            PatKind::Str(s) => checks.push(Check::Str(place, s.clone())),
            PatKind::Variant { args, .. } => {
                let v = match self.body.res.get(&pat.id) {
                    Some(Res::Variant { variant, .. }) => *variant,
                    _ => return,
                };
                checks.push(Check::Tag(place.clone(), v));
                let ftys = match self.kind(ty) {
                    TyKind::Enum(vs) => vs[v as usize].1.clone(),
                    _ => vec![],
                };
                if let Some(ps) = args {
                    for (i, (q, ft)) in ps.iter().zip(ftys.iter()).enumerate() {
                        self.flatten(place.variant_field(v, i as u32), *ft, q, checks, binds);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn arm(&mut self, sp: &Place, sty: TyId, pat: &Pattern, guard: Option<&Expr>, body: ArmBody, consuming: bool, dest: Option<LocalIx>, exit: Label, depth: usize) {
        let mut checks = Vec::new();
        let mut binds = Vec::new();
        self.flatten(sp.clone(), sty, pat, &mut checks, &mut binds);
        let loc = self.loc(pat.span);
        let mut inner = self.block_of(|s| {
            s.scope_enter();
            // bindings for the guard: copies, or references into the matched value
            for (lid, place, t) in &binds {
                let name = s.body.locals[*lid as usize].name.clone();
                let ix = if s.needs_drop(*t) {
                    let ix = s.local(&name, *t, true);
                    s.emit(Stmt::Assign(Place::local(ix), Rvalue::AddrOf(place.clone())));
                    ix
                } else {
                    let ix = s.local(&name, *t, false);
                    s.emit(Stmt::Assign(Place::local(ix), Rvalue::Use(Operand::Copy(place.clone()))));
                    ix
                };
                s.map.insert(*lid, ix);
            }
            let run = s.block_of(|s2| {
                s2.scope_enter();
                if consuming {
                    let mut moved = Vec::new();
                    for (lid, place, t) in &binds {
                        if s2.needs_drop(*t) {
                            let name = s2.body.locals[*lid as usize].name.clone();
                            let o = s2.owned(&name, *t);
                            s2.setup_partial(*lid, o);
                            s2.emit(Stmt::Assign(Place::local(o), Rvalue::Use(Operand::Move(place.clone()))));
                            s2.set_init(o);
                            s2.map.insert(*lid, o);
                            moved.push(place.projs.clone());
                        }
                    }
                    let mut drops = Vec::new();
                    s2.drop_except(sp, sty, &moved, &mut drops);
                    for d in drops {
                        s2.emit(d);
                    }
                }
                match (body, dest) {
                    (ArmBody::Expr(x), Some(d)) => s2.into_dest(x, d),
                    (ArmBody::Expr(x), None) => s2.expr_stmt(x),
                    (ArmBody::Block(b), Some(d)) => s2.block_value(b, d),
                    (ArmBody::Block(b), None) => s2.block_stmts(b),
                }
                s2.scope_exit();
                s2.drop_scopes_from(depth);
                s2.emit(Stmt::Break(exit));
            });
            match guard {
                Some(g) => {
                    let c = s.operand(g);
                    s.emit(Stmt::If(c, run, vec![]));
                }
                None => {
                    for st in run {
                        s.emit(st);
                    }
                }
            }
            s.scope_exit();
        });
        for chk in checks.into_iter().rev() {
            let mut pre = self.block_of(|s| {
                let c = match chk {
                    Check::Tag(p, v) => {
                        let tag = s.local("tag", T_INT, false);
                        s.emit(Stmt::Assign(Place::local(tag), Rvalue::Tag(p)));
                        s.bool_tmp(Rvalue::Bin(BinOp::Eq, T_INT, Operand::Copy(Place::local(tag)), Operand::Const(Const::Int(v as i64)), loc))
                    }
                    Check::Int(p, t, v) => s.bool_tmp(Rvalue::Bin(BinOp::Eq, t, Operand::Copy(p), Operand::Const(Const::Int(v)), loc)),
                    Check::Bool(p, b) => s.bool_tmp(Rvalue::Bin(BinOp::Eq, T_BOOL, Operand::Copy(p), Operand::Const(Const::Bool(b)), loc)),
                    Check::Str(p, text) => {
                        let lit = s.local("pattern", T_STR, false);
                        s.emit(Stmt::Assign(Place::local(lit), Rvalue::Use(Operand::Const(Const::Str(text)))));
                        s.bool_tmp(Rvalue::Op(Op::Eq(T_STR), vec![Arg::Ref(p), Arg::Ref(Place::local(lit))], loc))
                    }
                };
                s.emit(Stmt::If(c, vec![], vec![]));
            });
            if let Some(Stmt::If(_, then, _)) = pre.last_mut() {
                *then = inner;
            }
            inner = pre;
        }
        for st in inner {
            self.emit(st);
        }
    }
}

fn bin_of(op: ABin) -> BinOp {
    match op {
        ABin::Add => BinOp::Add,
        ABin::Sub => BinOp::Sub,
        ABin::Mul => BinOp::Mul,
        ABin::Div => BinOp::Div,
        ABin::Rem => BinOp::Rem,
        ABin::BitAnd => BinOp::BitAnd,
        ABin::BitOr => BinOp::BitOr,
        ABin::BitXor => BinOp::BitXor,
        ABin::Shl => BinOp::Shl,
        ABin::Shr => BinOp::Shr,
        ABin::Eq => BinOp::Eq,
        ABin::Ne => BinOp::Ne,
        ABin::Lt => BinOp::Lt,
        ABin::Le => BinOp::Le,
        ABin::Gt => BinOp::Gt,
        ABin::Ge => BinOp::Ge,
        ABin::And | ABin::Or => BinOp::BitAnd,
    }
}

fn const_of(v: Option<&ConstValue>) -> Const {
    match v {
        Some(ConstValue::Int(i)) => Const::Int(*i),
        Some(ConstValue::Float(f)) => Const::Float(*f),
        Some(ConstValue::Bool(b)) => Const::Bool(*b),
        Some(ConstValue::Str(s)) => Const::Str(s.clone()),
        None => Const::Unit,
    }
}

#[allow(dead_code)]
fn is_own_local(kind: LocalKind) -> bool {
    matches!(kind, LocalKind::Param(ParamMode::Own) | LocalKind::SelfParam(ParamMode::Own))
}
