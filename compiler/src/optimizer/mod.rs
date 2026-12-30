// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Optimizations on Sigra IR.
//!
//! LLVM does the heavy optimization after this stage. These passes simplify the IR in ways that
//! are specific to Sigra or cheap to do here, and they keep `--emit-ir` readable:
//!
//! - **constant propagation**: a local assigned exactly once, from a constant, and never
//!   borrowed, is replaced by the constant everywhere;
//! - **constant folding**: arithmetic, comparisons and negation on constants. An operation that
//!   would trap at run time (overflow, division by zero, a bad shift) is never folded, so the
//!   program still panics exactly where the source says;
//! - **branch folding**: `if` on a constant keeps only the branch that runs;
//! - **unreachable code**: statements after `return`, `break`, `continue` or a panic are removed.
//!
//! The passes run to a fixed point. They never change observable behaviour.

use std::collections::HashMap;

use crate::ir::*;

pub fn optimize(p: &mut IrProgram) {
    let types = p.types.clone();
    for f in &mut p.funcs {
        for _ in 0..8 {
            let consts = single_constants(f);
            let mut changed = false;
            let mut body = std::mem::take(&mut f.body);
            changed |= rewrite_block(&mut body, &consts, &types);
            f.body = body;
            if !changed {
                break;
            }
        }
        optimize_ranges_and_bounds(f, &types);
    }
}

/// Locals assigned exactly once, from a constant, whose address is never taken.
fn single_constants(f: &IrFunc) -> HashMap<LocalIx, Const> {
    let mut assigns: HashMap<LocalIx, u32> = HashMap::new();
    let mut value: HashMap<LocalIx, Const> = HashMap::new();
    let mut escaped: Vec<bool> = vec![false; f.locals.len()];
    let params: Vec<LocalIx> = f.params.iter().map(|(l, _)| *l).collect();
    visit(&f.body, &mut |s| match s {
        Stmt::Assign(p, rv) => {
            if p.projs.is_empty() {
                *assigns.entry(p.local).or_insert(0) += 1;
                if let Rvalue::Use(Operand::Const(c)) = rv {
                    if !matches!(c, Const::Str(_) | Const::Zero(_)) {
                        value.insert(p.local, c.clone());
                    }
                }
            } else {
                escaped[p.local as usize] = true;
            }
            rv_args(rv, &mut |a| match a {
                Arg::Ref(p) | Arg::Mut(p) => escaped[p.local as usize] = true,
                Arg::Val(_) => {}
            });
            if let Rvalue::AddrOf(q) = rv {
                escaped[q.local as usize] = true;
            }
        }
        Stmt::Eval(rv) => rv_args(rv, &mut |a| match a {
            Arg::Ref(p) | Arg::Mut(p) => escaped[p.local as usize] = true,
            Arg::Val(_) => {}
        }),
        _ => {}
    });
    value
        .into_iter()
        .filter(|(l, _)| assigns.get(l) == Some(&1) && !escaped[*l as usize] && !f.locals[*l as usize].by_ref && !params.contains(l))
        .collect()
}

fn visit(ss: &[Stmt], f: &mut dyn FnMut(&Stmt)) {
    for s in ss {
        f(s);
        match s {
            Stmt::If(_, a, b) => {
                visit(a, f);
                visit(b, f);
            }
            Stmt::Loop { body, latch, .. } => {
                visit(body, f);
                visit(latch, f);
            }
            Stmt::Block { body, .. } => visit(body, f),
            _ => {}
        }
    }
}

fn rv_args(rv: &Rvalue, f: &mut dyn FnMut(&Arg)) {
    match rv {
        Rvalue::Call(_, args) | Rvalue::Op(_, args, _) | Rvalue::Extern(_, args, _, _) => args.iter().for_each(f),
        _ => {}
    }
}

fn subst_op(o: &mut Operand, consts: &HashMap<LocalIx, Const>) -> bool {
    if let Operand::Copy(p) = o {
        if p.projs.is_empty() {
            if let Some(c) = consts.get(&p.local) {
                *o = Operand::Const(c.clone());
                return true;
            }
        }
    }
    match o {
        Operand::Copy(p) | Operand::Move(p) => subst_place(p, consts),
        Operand::Const(_) => false,
    }
}

/// Substitute constants into the index operands inside a place (a map key stays a place).
fn subst_place(p: &mut Place, consts: &HashMap<LocalIx, Const>) -> bool {
    let mut changed = false;
    for pr in &mut p.projs {
        match pr {
            Proj::Index(i, _) => changed |= subst_op(i, consts),
            Proj::Key(k, _) => changed |= subst_place(k, consts),
            _ => {}
        }
    }
    changed
}

fn subst_rv(rv: &mut Rvalue, consts: &HashMap<LocalIx, Const>) -> bool {
    let mut c = false;
    match rv {
        Rvalue::Use(o) | Rvalue::Un(_, _, o, _) => c |= subst_op(o, consts),
        Rvalue::Bin(_, _, a, b, _) | Rvalue::UncheckedBin(_, _, a, b) => {
            c |= subst_op(a, consts);
            c |= subst_op(b, consts);
        }
        Rvalue::Struct(_, os) | Rvalue::Variant(_, _, os) | Rvalue::List(_, os) => {
            for o in os {
                c |= subst_op(o, consts);
            }
        }
        Rvalue::Call(_, args) | Rvalue::Op(_, args, _) | Rvalue::Extern(Callee::Symbol(_), args, _, _) => c |= subst_args(args, consts),
        Rvalue::Extern(Callee::Pointer(o, _), args, _, _) | Rvalue::Extern(Callee::Value(o, _), args, _, _) => {
            c |= subst_op(o, consts);
            c |= subst_args(args, consts);
        }
        Rvalue::Tag(p) | Rvalue::AddrOf(p) => c |= subst_place(p, consts),
    }
    c
}

fn subst_args(args: &mut [Arg], consts: &HashMap<LocalIx, Const>) -> bool {
    let mut c = false;
    for a in args {
        c |= match a {
            Arg::Val(o) => subst_op(o, consts),
            Arg::Ref(p) | Arg::Mut(p) => subst_place(p, consts),
        };
    }
    c
}

/// Fold an operation on constants, unless it would trap at run time.
fn fold(rv: &Rvalue, types: &[IrType]) -> Option<Const> {
    match rv {
        Rvalue::Bin(op, t, Operand::Const(a), Operand::Const(b), _) | Rvalue::UncheckedBin(op, t, Operand::Const(a), Operand::Const(b)) => match (&types[*t as usize].kind, a, b) {
            (TyKind::Int, Const::Int(x), Const::Int(y)) => {
                let (x, y) = (*x, *y);
                Some(match op {
                    BinOp::Add => Const::Int(x.checked_add(y)?),
                    BinOp::Sub => Const::Int(x.checked_sub(y)?),
                    BinOp::Mul => Const::Int(x.checked_mul(y)?),
                    BinOp::Div => Const::Int(x.checked_div(y)?),
                    BinOp::Rem => Const::Int(x.checked_rem(y)?),
                    BinOp::BitAnd => Const::Int(x & y),
                    BinOp::BitOr => Const::Int(x | y),
                    BinOp::BitXor => Const::Int(x ^ y),
                    BinOp::Shl if (0..64).contains(&y) => Const::Int(x << y),
                    BinOp::Shr if (0..64).contains(&y) => Const::Int(x >> y),
                    BinOp::Shl | BinOp::Shr => return None,
                    BinOp::Eq => Const::Bool(x == y),
                    BinOp::Ne => Const::Bool(x != y),
                    BinOp::Lt => Const::Bool(x < y),
                    BinOp::Le => Const::Bool(x <= y),
                    BinOp::Gt => Const::Bool(x > y),
                    BinOp::Ge => Const::Bool(x >= y),
                })
            }
            (TyKind::Float, Const::Float(x), Const::Float(y)) => {
                let (x, y) = (*x, *y);
                Some(match op {
                    BinOp::Add => Const::Float(x + y),
                    BinOp::Sub => Const::Float(x - y),
                    BinOp::Mul => Const::Float(x * y),
                    BinOp::Div => Const::Float(x / y),
                    BinOp::Rem => Const::Float(x % y),
                    BinOp::Eq => Const::Bool(x == y),
                    BinOp::Ne => Const::Bool(x != y),
                    BinOp::Lt => Const::Bool(x < y),
                    BinOp::Le => Const::Bool(x <= y),
                    BinOp::Gt => Const::Bool(x > y),
                    BinOp::Ge => Const::Bool(x >= y),
                    _ => return None,
                })
            }
            (TyKind::Bool, Const::Bool(x), Const::Bool(y)) => Some(Const::Bool(match op {
                BinOp::Eq => x == y,
                BinOp::Ne => x != y,
                BinOp::BitAnd => *x && *y,
                BinOp::BitOr => *x || *y,
                _ => return None,
            })),
            _ => None,
        },
        Rvalue::Un(UnOp::Not, _, Operand::Const(Const::Bool(b)), _) => Some(Const::Bool(!b)),
        // only `Int` folds: a sized integer's range is narrower than the constant's
        Rvalue::Un(UnOp::Neg, t, Operand::Const(Const::Int(x)), _) if types[*t as usize].kind == TyKind::Int => x.checked_neg().map(Const::Int),
        Rvalue::Un(UnOp::Neg, _, Operand::Const(Const::Float(x)), _) => Some(Const::Float(-x)),
        _ => None,
    }
}

fn diverges(s: &Stmt) -> bool {
    matches!(s, Stmt::Return(_) | Stmt::Break(_) | Stmt::Continue(_) | Stmt::Panic(..)) || matches!(s, Stmt::Eval(Rvalue::Op(Op::Panic, ..)))
}

fn rewrite_block(ss: &mut Vec<Stmt>, consts: &HashMap<LocalIx, Const>, types: &[IrType]) -> bool {
    let mut changed = false;
    let mut out = Vec::with_capacity(ss.len());
    for mut s in std::mem::take(ss) {
        match &mut s {
            Stmt::Assign(p, rv) => {
                changed |= subst_place(p, consts);
                changed |= subst_rv(rv, consts);
                if let Some(c) = fold(rv, types) {
                    *rv = Rvalue::Use(Operand::Const(c));
                    changed = true;
                }
            }
            Stmt::Eval(rv) => changed |= subst_rv(rv, consts),
            Stmt::Drop(p) | Stmt::DropIf(_, p) | Stmt::FreeBox(p) => changed |= subst_place(p, consts),
            Stmt::Return(o) => changed |= subst_op(o, consts),
            Stmt::If(c, a, b) => {
                changed |= subst_op(c, consts);
                changed |= rewrite_block(a, consts, types);
                changed |= rewrite_block(b, consts, types);
                if let Operand::Const(Const::Bool(v)) = c {
                    // keep only the branch that runs
                    let taken = if *v { std::mem::take(a) } else { std::mem::take(b) };
                    let stop = taken.iter().any(diverges);
                    out.extend(taken);
                    changed = true;
                    if stop {
                        break;
                    }
                    continue;
                }
            }
            Stmt::Loop { body, latch, .. } => {
                changed |= rewrite_block(body, consts, types);
                changed |= rewrite_block(latch, consts, types);
            }
            Stmt::Block { body, .. } => changed |= rewrite_block(body, consts, types),
            _ => {}
        }
        let stop = diverges(&s);
        out.push(s);
        if stop {
            break;
        }
    }
    *ss = out;
    changed
}

// ----- VELOCITY-2: sound static range, loop induction, non-overflow & bounds elimination ---

use crate::semantic::builtins::Builtin;
use std::collections::HashSet;

#[derive(Clone, Default)]
struct RangeFacts {
    /// Sound inclusive [min, max] bounds for unmodified or currently-valid Int locals.
    bounds: HashMap<LocalIx, (i64, i64)>,
    /// `local` equals `list_local.len()` (as long as `list_local` is not resized).
    len_of: HashMap<LocalIx, LocalIx>,
    /// `list_local` was created with a known constant length (as long as not resized).
    known_list_len: HashMap<LocalIx, i64>,
    /// Set of `(list_local, idx_local)` proven `0 <= idx_local < list_local.len()` in this scope.
    in_bounds: HashSet<(LocalIx, LocalIx)>,
    /// `bool_local` was assigned `(lhs_local < const_k)` or `(lhs_local <= const_k)`.
    cmp_facts: HashMap<LocalIx, (BinOp, LocalIx, i64)>,
}

fn plain_local(o: &Operand) -> Option<LocalIx> {
    match o {
        Operand::Copy(p) | Operand::Move(p) if p.projs.is_empty() => Some(p.local),
        _ => None,
    }
}

fn is_written_in(ss: &[Stmt], target: LocalIx) -> bool {
    let mut written = false;
    visit(ss, &mut |s| match s {
        Stmt::Assign(p, rv) => {
            if p.local == target && p.projs.is_empty() {
                written = true;
            }
            if let Rvalue::AddrOf(q) = rv {
                if q.local == target {
                    written = true;
                }
            }
            rv_args(rv, &mut |a| {
                if let Arg::Mut(q) = a {
                    if q.local == target && q.projs.is_empty() {
                        written = true;
                    }
                }
            });
        }
        Stmt::Eval(rv) => rv_args(rv, &mut |a| {
            if let Arg::Mut(q) = a {
                if q.local == target && q.projs.is_empty() {
                    written = true;
                }
            }
        }),
        _ => {}
    });
    written
}

/// True if `list_local` could change length anywhere inside `ss`. Element mutations (`xs[i] = v`,
/// `xs[i].f = v`) have non-empty projections and never change length.
fn list_resized_in(ss: &[Stmt], list_local: LocalIx) -> bool {
    let mut resized = false;
    visit(ss, &mut |s| match s {
        Stmt::Assign(p, rv) => {
            if p.local == list_local && p.projs.is_empty() {
                resized = true;
            }
            if let Rvalue::AddrOf(q) = rv {
                if q.local == list_local && q.projs.is_empty() {
                    resized = true;
                }
            }
            rv_args(rv, &mut |a| {
                if let Arg::Mut(q) = a {
                    if q.local == list_local && q.projs.is_empty() {
                        // ListSwap does not change length; everything else might.
                        if !matches!(rv, Rvalue::Op(Op::Builtin(Builtin::ListSwap, _), _, _)) {
                            resized = true;
                        }
                    }
                }
            });
        }
        Stmt::Eval(rv) => rv_args(rv, &mut |a| {
            if let Arg::Mut(q) = a {
                if q.local == list_local && q.projs.is_empty() {
                    if !matches!(rv, Rvalue::Op(Op::Builtin(Builtin::ListSwap, _), _, _)) {
                        resized = true;
                    }
                }
            }
        }),
        Stmt::Drop(p) | Stmt::DropIf(_, p) if p.local == list_local && p.projs.is_empty() => {
            resized = true;
        }
        _ => {}
    });
    resized
}

fn operand_bounds(o: &Operand, facts: &RangeFacts) -> Option<(i64, i64)> {
    match o {
        Operand::Const(Const::Int(v)) => Some((*v, *v)),
        Operand::Copy(p) | Operand::Move(p) if p.projs.is_empty() => facts.bounds.get(&p.local).copied(),
        _ => None,
    }
}

fn strip_proven_bounds_place(p: &mut Place, facts: &RangeFacts, types: &[IrType], f: &IrFunc) {
    let mut cur_ty = f.locals[p.local as usize].ty;
    for (idx_i, pr) in p.projs.iter_mut().enumerate() {
        match pr {
            Proj::Field(i) => {
                if let TyKind::Struct(fs) = &types[cur_ty as usize].kind {
                    cur_ty = fs[*i as usize].1;
                }
            }
            Proj::VariantField(v, i) => {
                if let TyKind::Enum(vs) = &types[cur_ty as usize].kind {
                    cur_ty = vs[*v as usize].1[*i as usize];
                }
            }
            Proj::Index(op, loc) => {
                if idx_i == 0 && loc.is_some() {
                    if let Some(ix_local) = plain_local(op) {
                        if facts.in_bounds.contains(&(p.local, ix_local)) {
                            *loc = None;
                        }
                    } else if let Operand::Const(Const::Int(k)) = op {
                        if let Some(&llen) = facts.known_list_len.get(&p.local) {
                            if *k >= 0 && *k < llen {
                                *loc = None;
                            }
                        }
                    }
                }
                if let TyKind::List(el) = types[cur_ty as usize].kind {
                    cur_ty = el;
                }
            }
            Proj::Key(kp, _) => {
                strip_proven_bounds_place(kp, facts, types, f);
                if let TyKind::Map(_, vt) = types[cur_ty as usize].kind {
                    cur_ty = vt;
                }
            }
        }
    }
}

fn strip_proven_bounds_op(o: &mut Operand, facts: &RangeFacts, types: &[IrType], f: &IrFunc) {
    match o {
        Operand::Copy(p) | Operand::Move(p) => strip_proven_bounds_place(p, facts, types, f),
        Operand::Const(_) => {}
    }
}

fn strip_proven_bounds_rv(rv: &mut Rvalue, facts: &RangeFacts, types: &[IrType], f: &IrFunc) {
    match rv {
        Rvalue::Use(o) | Rvalue::Un(_, _, o, _) => strip_proven_bounds_op(o, facts, types, f),
        Rvalue::Bin(_, _, a, b, _) | Rvalue::UncheckedBin(_, _, a, b) => {
            strip_proven_bounds_op(a, facts, types, f);
            strip_proven_bounds_op(b, facts, types, f);
        }
        Rvalue::Struct(_, os) | Rvalue::Variant(_, _, os) | Rvalue::List(_, os) => {
            for o in os {
                strip_proven_bounds_op(o, facts, types, f);
            }
        }
        Rvalue::Call(_, args) | Rvalue::Op(_, args, _) | Rvalue::Extern(Callee::Symbol(_), args, _, _) => {
            for a in args {
                match a {
                    Arg::Val(o) => strip_proven_bounds_op(o, facts, types, f),
                    Arg::Ref(p) | Arg::Mut(p) => strip_proven_bounds_place(p, facts, types, f),
                }
            }
        }
        Rvalue::Extern(Callee::Pointer(o, _), args, _, _) | Rvalue::Extern(Callee::Value(o, _), args, _, _) => {
            strip_proven_bounds_op(o, facts, types, f);
            for a in args {
                match a {
                    Arg::Val(o) => strip_proven_bounds_op(o, facts, types, f),
                    Arg::Ref(p) | Arg::Mut(p) => strip_proven_bounds_place(p, facts, types, f),
                }
            }
        }
        Rvalue::Tag(p) | Rvalue::AddrOf(p) => strip_proven_bounds_place(p, facts, types, f),
    }
}

fn try_uncheck_bin(rv: &mut Rvalue, facts: &RangeFacts) {
    let Rvalue::Bin(op, t, a, b, _) = rv else { return };
    if *t != T_INT {
        return;
    }
    let (Some((alo, ahi)), Some((blo, bhi))) = (operand_bounds(a, facts), operand_bounds(b, facts)) else {
        return;
    };
    let safe = match op {
        BinOp::Add => (alo as i128 + blo as i128) >= i64::MIN as i128 && (ahi as i128 + bhi as i128) <= i64::MAX as i128,
        BinOp::Sub => (alo as i128 - bhi as i128) >= i64::MIN as i128 && (ahi as i128 - blo as i128) <= i64::MAX as i128,
        BinOp::Mul => {
            let prods = [
                alo as i128 * blo as i128,
                alo as i128 * bhi as i128,
                ahi as i128 * blo as i128,
                ahi as i128 * bhi as i128,
            ];
            prods.iter().all(|&v| v >= i64::MIN as i128 && v <= i64::MAX as i128)
        }
        _ => false,
    };
    if safe {
        *rv = Rvalue::UncheckedBin(*op, *t, a.clone(), b.clone());
    }
}

fn invalidate_local(facts: &mut RangeFacts, l: LocalIx) {
    facts.bounds.remove(&l);
    facts.len_of.remove(&l);
    facts.known_list_len.remove(&l);
    facts.cmp_facts.remove(&l);
    facts.in_bounds.retain(|&(list_l, idx_l)| list_l != l && idx_l != l);
    facts.len_of.retain(|_, &mut list_l| list_l != l);
}

fn opt_block(ss: &mut [Stmt], facts: &mut RangeFacts, types: &[IrType], f: &IrFunc) {
    for s in ss.iter_mut() {
        match s {
            Stmt::Assign(p, rv) => {
                strip_proven_bounds_place(p, facts, types, f);
                strip_proven_bounds_rv(rv, facts, types, f);
                try_uncheck_bin(rv, facts);
                if p.projs.is_empty() {
                    let dst = p.local;
                    // Compute new sound facts before invalidating `dst`
                    let mut new_bound: Option<(i64, i64)> = None;
                    let mut new_len_of: Option<LocalIx> = None;
                    let mut new_list_len: Option<i64> = None;
                    let mut new_cmp: Option<(BinOp, LocalIx, i64)> = None;
                    let mut copy_in_bounds: Vec<LocalIx> = Vec::new();
                    match rv {
                        Rvalue::Use(o) => {
                            new_bound = operand_bounds(o, facts);
                            if let Some(src) = plain_local(o) {
                                if let Some(&ll) = facts.len_of.get(&src) {
                                    new_len_of = Some(ll);
                                }
                                for &(list_l, idx_l) in &facts.in_bounds {
                                    if idx_l == src {
                                        copy_in_bounds.push(list_l);
                                    }
                                }
                            }
                        }
                        Rvalue::UncheckedBin(op, T_INT, a, b) | Rvalue::Bin(op, T_INT, a, b, _) => {
                            if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) {
                                if let (Some(lx), Operand::Const(Const::Int(k))) = (plain_local(a), b) {
                                    new_cmp = Some((*op, lx, *k));
                                }
                            } else if let (Some((alo, ahi)), Some((blo, bhi))) = (operand_bounds(a, facts), operand_bounds(b, facts)) {
                                match op {
                                    BinOp::Add => {
                                        let lo = alo as i128 + blo as i128;
                                        let hi = ahi as i128 + bhi as i128;
                                        if lo >= i64::MIN as i128 && hi <= i64::MAX as i128 {
                                            new_bound = Some((lo as i64, hi as i64));
                                        }
                                    }
                                    BinOp::Sub => {
                                        let lo = alo as i128 - bhi as i128;
                                        let hi = ahi as i128 - blo as i128;
                                        if lo >= i64::MIN as i128 && hi <= i64::MAX as i128 {
                                            new_bound = Some((lo as i64, hi as i64));
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Rvalue::List(_, ops) => {
                            new_list_len = Some(ops.len() as i64);
                        }
                        Rvalue::Op(Op::Builtin(Builtin::ListLen, _), args, _) => {
                            if let Some(Arg::Ref(lp)) = args.first() {
                                if lp.projs.is_empty() {
                                    new_len_of = Some(lp.local);
                                    if let Some(&llen) = facts.known_list_len.get(&lp.local) {
                                        new_bound = Some((llen, llen));
                                    } else {
                                        new_bound = Some((0, i64::MAX));
                                    }
                                }
                            }
                        }
                        Rvalue::Op(Op::Builtin(Builtin::ListFilled, _), args, _) => {
                            if let Some(Arg::Val(Operand::Const(Const::Int(n)))) = args.first() {
                                if *n >= 0 {
                                    new_list_len = Some(*n);
                                }
                            }
                        }
                        _ => {}
                    }
                    // If a mutable arg could resize a list, invalidate that list's length facts.
                    let mut maybe_mut_lists = Vec::new();
                    rv_args(rv, &mut |a| {
                        if let Arg::Mut(q) = a {
                            if q.projs.is_empty() && !matches!(rv, Rvalue::Op(Op::Builtin(Builtin::ListSwap, _), _, _)) {
                                maybe_mut_lists.push(q.local);
                            }
                        }
                    });
                    for ml in maybe_mut_lists {
                        invalidate_local(facts, ml);
                    }
                    invalidate_local(facts, dst);
                    if let Some(b) = new_bound {
                        facts.bounds.insert(dst, b);
                    }
                    if let Some(ll) = new_len_of {
                        facts.len_of.insert(dst, ll);
                    }
                    if let Some(k) = new_list_len {
                        facts.known_list_len.insert(dst, k);
                    }
                    if let Some(cf) = new_cmp {
                        facts.cmp_facts.insert(dst, cf);
                    }
                    for list_l in copy_in_bounds {
                        facts.in_bounds.insert((list_l, dst));
                    }
                } else {
                    // Mutating a field or element does not resize the list itself.
                    let mut maybe_mut = Vec::new();
                    rv_args(rv, &mut |a| {
                        if let Arg::Mut(q) = a {
                            if q.projs.is_empty() && !matches!(rv, Rvalue::Op(Op::Builtin(Builtin::ListSwap, _), _, _)) {
                                maybe_mut.push(q.local);
                            }
                        }
                    });
                    for ml in maybe_mut {
                        invalidate_local(facts, ml);
                    }
                }
            }
            Stmt::Eval(rv) => {
                strip_proven_bounds_rv(rv, facts, types, f);
                try_uncheck_bin(rv, facts);
                let mut maybe_mut = Vec::new();
                rv_args(rv, &mut |a| {
                    if let Arg::Mut(q) = a {
                        if q.projs.is_empty() && !matches!(rv, Rvalue::Op(Op::Builtin(Builtin::ListSwap, _), _, _)) {
                            maybe_mut.push(q.local);
                        }
                    }
                });
                for ml in maybe_mut {
                    invalidate_local(facts, ml);
                }
            }
            Stmt::Return(o) => strip_proven_bounds_op(o, facts, types, f),
            Stmt::Drop(p) | Stmt::DropIf(_, p) | Stmt::FreeBox(p) => {
                strip_proven_bounds_place(p, facts, types, f);
                if p.projs.is_empty() {
                    invalidate_local(facts, p.local);
                }
            }
            Stmt::If(cond, a, b) => {
                strip_proven_bounds_op(cond, facts, types, f);
                let cmp = plain_local(cond).and_then(|cl| facts.cmp_facts.get(&cl).copied());
                let mut fa = facts.clone();
                let mut fb = facts.clone();
                if let Some((op, lx, k)) = cmp {
                    // True branch gets `lx op k`, false branch gets negated `lx !op k`.
                    let cur = facts.bounds.get(&lx).copied().unwrap_or((i64::MIN, i64::MAX));
                    match op {
                        BinOp::Lt => {
                            if k > i64::MIN {
                                fa.bounds.insert(lx, (cur.0, cur.1.min(k - 1)));
                            }
                            fb.bounds.insert(lx, (cur.0.max(k), cur.1));
                        }
                        BinOp::Le => {
                            fa.bounds.insert(lx, (cur.0, cur.1.min(k)));
                            if k < i64::MAX {
                                fb.bounds.insert(lx, (cur.0.max(k + 1), cur.1));
                            }
                        }
                        BinOp::Gt => {
                            if k < i64::MAX {
                                fa.bounds.insert(lx, (cur.0.max(k + 1), cur.1));
                            }
                            fb.bounds.insert(lx, (cur.0, cur.1.min(k)));
                        }
                        BinOp::Ge => {
                            fa.bounds.insert(lx, (cur.0.max(k), cur.1));
                            if k > i64::MIN {
                                fb.bounds.insert(lx, (cur.0, cur.1.min(k - 1)));
                            }
                        }
                        _ => {}
                    }
                }
                opt_block(a, &mut fa, types, f);
                opt_block(b, &mut fb, types, f);
                let a_div = a.last().map_or(false, diverges);
                let b_div = b.last().map_or(false, diverges);
                if a_div && !b_div {
                    *facts = fb;
                } else if b_div && !a_div {
                    *facts = fa;
                } else {
                    // Conservative join: invalidate any local written in either branch.
                    let mut written = Vec::new();
                    for l in 0..f.locals.len() as LocalIx {
                        if is_written_in(a, l) || is_written_in(b, l) {
                            written.push(l);
                        }
                    }
                    for l in written {
                        invalidate_local(facts, l);
                    }
                }
            }
            Stmt::Block { body, .. } => {
                let mut inner = facts.clone();
                opt_block(body, &mut inner, types, f);
                for l in 0..f.locals.len() as LocalIx {
                    if is_written_in(body, l) {
                        invalidate_local(facts, l);
                    }
                }
            }
            Stmt::Loop { label, body, latch } => {
                // Save pre-loop facts for induction detection, then invalidate loop-written locals.
                let pre = facts.clone();
                for l in 0..f.locals.len() as LocalIx {
                    if is_written_in(body, l) || is_written_in(latch, l) || list_resized_in(body, l) || list_resized_in(latch, l) {
                        invalidate_local(facts, l);
                    }
                }
                let mut lf = facts.clone();
                // Restore known_list_len and len_of for lists NOT resized in this loop.
                for (&ll, &k) in &pre.known_list_len {
                    if !list_resized_in(body, ll) && !list_resized_in(latch, ll) {
                        lf.known_list_len.insert(ll, k);
                    }
                }
                for (&n_l, &ll) in &pre.len_of {
                    if !is_written_in(body, n_l) && !is_written_in(latch, n_l) && !list_resized_in(body, ll) && !list_resized_in(latch, ll) {
                        lf.len_of.insert(n_l, ll);
                    }
                }
                for (&idx_l, &b) in &pre.bounds {
                    if !is_written_in(body, idx_l) && !is_written_in(latch, idx_l) {
                        lf.bounds.insert(idx_l, b);
                    }
                }
                for &(list_l, idx_l) in &pre.in_bounds {
                    if !is_written_in(body, idx_l) && !is_written_in(latch, idx_l) && !list_resized_in(body, list_l) && !list_resized_in(latch, list_l) {
                        lf.in_bounds.insert((list_l, idx_l));
                    }
                }

                // Detect counted `for cur in start..end` / `start..=end` loop shape emitted by lower.rs:
                // body[0]: Assign(c, Bin(Lt|Le, T_INT, Copy(cur), end_op, _))
                // body[1]: If(Copy(c), [], [Break(*label)])
                // latch:   contains Assign(cur, Bin(Add, T_INT, Copy(cur), Const(Int(1)), _))
                let counted = if body.len() >= 2 {
                    match (&body[0], &body[1]) {
                        (
                            Stmt::Assign(cp, Rvalue::Bin(cmp_op @ (BinOp::Lt | BinOp::Le), T_INT, lhs, end_op, _)),
                            Stmt::If(if_c, then_b, else_b),
                        ) if cp.projs.is_empty()
                            && plain_local(if_c) == Some(cp.local)
                            && then_b.is_empty()
                            && else_b.len() == 1
                            && matches!(else_b[0], Stmt::Break(bl) if bl == *label) =>
                        {
                            if let Some(cur) = plain_local(lhs) {
                                let cur_in_body = is_written_in(body, cur);
                                let latch_inc_one = latch.iter().any(|ls| {
                                    matches!(
                                        ls,
                                        Stmt::Assign(lp, Rvalue::Bin(BinOp::Add, T_INT, a, Operand::Const(Const::Int(1)), _))
                                            if lp.local == cur && lp.projs.is_empty() && plain_local(a) == Some(cur)
                                    )
                                });
                                let end_inv = match end_op {
                                    Operand::Const(Const::Int(_)) => true,
                                    _ => plain_local(end_op).map_or(false, |el| !is_written_in(body, el) && !is_written_in(latch, el)),
                                };
                                if !cur_in_body && latch_inc_one && end_inv {
                                    Some((cur, *cmp_op, end_op.clone()))
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                } else {
                    None
                };

                if let Some((cur, cmp_op, end_op)) = counted {
                    let init_lo = pre.bounds.get(&cur).map(|&(lo, _)| lo).unwrap_or(i64::MIN);
                    let end_hi = match &end_op {
                        Operand::Const(Const::Int(k)) => *k,
                        _ => plain_local(&end_op).and_then(|el| pre.bounds.get(&el).map(|&(_, hi)| hi)).unwrap_or(i64::MAX),
                    };
                    let max_cur = if cmp_op == BinOp::Lt {
                        if end_hi > i64::MIN { end_hi - 1 } else { i64::MIN }
                    } else {
                        end_hi
                    };
                    if init_lo <= max_cur {
                        lf.bounds.insert(cur, (init_lo, max_cur));
                    } else if cmp_op == BinOp::Lt {
                        lf.bounds.insert(cur, (i64::MIN, i64::MAX - 1));
                    }
                    // Prove in-bounds indexing when init_lo >= 0 and upper bound is bounded by list len.
                    if init_lo >= 0 {
                        if cmp_op == BinOp::Lt {
                            if let Some(el) = plain_local(&end_op) {
                                if let Some(&ll) = lf.len_of.get(&el) {
                                    lf.in_bounds.insert((ll, cur));
                                }
                            }
                        }
                        // Also check against any known constant list length (e.g. List.filled(n + 1, ...)).
                        if max_cur < i64::MAX {
                            let matching_lists: Vec<LocalIx> = lf
                                .known_list_len
                                .iter()
                                .filter(|&(_, &llen)| max_cur < llen)
                                .map(|(&ll, _)| ll)
                                .collect();
                            for ll in matching_lists {
                                lf.in_bounds.insert((ll, cur));
                            }
                        }
                    }
                    // Optimize body[2..] with the proven induction bounds, and uncheck the safe latch increment.
                    opt_block(&mut body[2..], &mut lf, types, f);
                    for ls in latch.iter_mut() {
                        if let Stmt::Assign(lp, rv) = ls {
                            if lp.local == cur && lp.projs.is_empty() {
                                try_uncheck_bin(rv, &lf);
                            }
                        }
                    }
                } else {
                    opt_block(body, &mut lf, types, f);
                    opt_block(latch, &mut lf, types, f);
                }
            }
            _ => {}
        }
    }
}

fn optimize_ranges_and_bounds(f: &mut IrFunc, types: &[IrType]) {
    let mut facts = RangeFacts::default();
    let mut body = std::mem::take(&mut f.body);
    opt_block(&mut body, &mut facts, types, f);
    f.body = body;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::Diags;
    use crate::semantic::collect::MemLoader;
    use std::path::PathBuf;

    fn ir_for(src: &str) -> IrProgram {
        let path = PathBuf::from("/t/main.sg");
        let mut loader = MemLoader(std::iter::once((path.clone(), src.to_string())).collect());
        let mut diags = Diags::default();
        let prog = crate::semantic::analyze(&path, &mut loader, &mut diags).unwrap();
        assert!(!diags.has_errors());
        let mut ir = crate::ir::lower::lower_program(&prog);
        optimize(&mut ir);
        ir
    }

    fn func<'a>(ir: &'a IrProgram, name: &str) -> &'a IrFunc {
        ir.funcs.iter().find(|f| f.name == name).expect("function")
    }

    fn has_bin(ss: &[Stmt]) -> bool {
        let mut found = false;
        visit(ss, &mut |s| {
            if let Stmt::Assign(_, Rvalue::Bin(..)) = s {
                found = true;
            }
        });
        found
    }

    #[test]
    fn constants_are_propagated_and_folded() {
        let ir = ir_for("fn calculate() -> Int {\n let a = 100\n let b = 200\n let result = a + b\n result\n}\nfn main() uses console { println(calculate()) }");
        let f = func(&ir, "calculate");
        assert!(!has_bin(&f.body), "the addition is folded away:\n{}", crate::ir::print(&ir));
        assert!(crate::ir::print(&ir).contains("= 300"));
    }

    #[test]
    fn operations_that_trap_are_not_folded() {
        let ir = ir_for("fn f() -> Int {\n let big = 9223372036854775807\n big + 1\n}\nfn main() uses console { println(f()) }");
        assert!(has_bin(&func(&ir, "f").body), "overflowing addition must stay so it panics at run time");
        let ir = ir_for("fn g() -> Int {\n let z = 0\n 10 / z\n}\nfn main() uses console { println(g()) }");
        assert!(has_bin(&func(&ir, "g").body), "division by zero must stay so it panics at run time");
    }

    #[test]
    fn constant_branches_are_removed() {
        let ir = ir_for("const DEBUG: Bool = false\nfn main() uses console {\n if DEBUG {\n println(\"debug\")\n }\n println(\"run\")\n}");
        let text = crate::ir::print(&ir);
        assert!(!text.contains("\"debug\""), "{}", text);
    }
}
