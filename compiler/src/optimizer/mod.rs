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
        Rvalue::Bin(_, _, a, b, _) => {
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
        Rvalue::Bin(op, t, Operand::Const(a), Operand::Const(b), _) => match (&types[*t as usize].kind, a, b) {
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
