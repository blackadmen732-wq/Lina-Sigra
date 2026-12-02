// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Match exhaustiveness, by the usefulness algorithm (Maranget, "Warnings for pattern matching").
//!
//! A match is exhaustive when no value escapes all arms: the wildcard row `_` is not *useful*
//! after the arms. When it is useful, the algorithm also produces a witness: a pattern that is
//! not covered, shown in the error message.

use crate::frontend::ast::{PatKind, Pattern};
use crate::semantic::types::*;

#[derive(Clone, Debug, PartialEq)]
pub enum Ctor {
    Variant(u32),
    Bool(bool),
    Int(i128),
    Str(String),
}

#[derive(Clone, Debug)]
pub enum Pat {
    Wild,
    Ctor(Ctor, Vec<Pat>),
}

/// Convert a source pattern (already type-checked; `variant_of` gives the variant index that
/// type checking resolved for a variant pattern).
pub fn lower(p: &Pattern, variant_of: &dyn Fn(&Pattern) -> Option<u32>) -> Pat {
    match &p.kind {
        PatKind::Wild | PatKind::Bind(_) => Pat::Wild,
        PatKind::Int(v) => Pat::Ctor(Ctor::Int(*v), vec![]),
        PatKind::Str(s) => Pat::Ctor(Ctor::Str(s.clone()), vec![]),
        PatKind::Bool(b) => Pat::Ctor(Ctor::Bool(*b), vec![]),
        PatKind::Variant { args, .. } => match variant_of(p) {
            Some(v) => Pat::Ctor(Ctor::Variant(v), args.as_ref().map(|a| a.iter().map(|x| lower(x, variant_of)).collect()).unwrap_or_default()),
            None => Pat::Wild,
        },
    }
}

/// All constructors of a type with their field types, or `None` for types with infinitely many
/// values (Int, String, ...).
fn ctors(prog: &Program, ty: &Ty) -> Option<Vec<(Ctor, Vec<Ty>)>> {
    match ty {
        Ty::Bool => Some(vec![(Ctor::Bool(true), vec![]), (Ctor::Bool(false), vec![])]),
        Ty::Adt(id, args) => {
            let adt = prog.adt(*id);
            match &adt.kind {
                AdtKind::Enum(vs) => Some(vs.iter().enumerate().map(|(i, v)| (Ctor::Variant(i as u32), v.fields.iter().map(|f| f.subst(args)).collect())).collect()),
                AdtKind::Struct(_) => None,
            }
        }
        _ => None,
    }
}

fn specialize(rows: &[Vec<Pat>], c: &Ctor, arity: usize) -> Vec<Vec<Pat>> {
    let mut out = Vec::new();
    for row in rows {
        match &row[0] {
            Pat::Ctor(c2, args) if c2 == c => {
                // a pattern with the wrong number of fields was already reported as a type
                // error; read it as if its missing fields were `_`
                let mut r: Vec<Pat> = args.iter().take(arity).cloned().collect();
                r.resize(arity, Pat::Wild);
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            Pat::Ctor(..) => {}
            Pat::Wild => {
                let mut r = vec![Pat::Wild; arity];
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
        }
    }
    out
}

fn default_rows(rows: &[Vec<Pat>]) -> Vec<Vec<Pat>> {
    rows.iter().filter(|r| matches!(r[0], Pat::Wild)).map(|r| r[1..].to_vec()).collect()
}

fn render(prog: &Program, ty: &Ty, c: &Ctor, args: &[String]) -> String {
    match c {
        Ctor::Bool(b) => b.to_string(),
        Ctor::Int(v) => v.to_string(),
        Ctor::Str(s) => format!("{:?}", s),
        Ctor::Variant(i) => {
            let Ty::Adt(id, _) = ty else { return "_".into() };
            let adt = prog.adt(*id);
            let v = &adt.variants()[*i as usize];
            let name = if *id == prog.option || *id == prog.result { v.name.clone() } else { format!("{}.{}", adt.name, v.name) };
            if args.is_empty() {
                name
            } else {
                format!("{}({})", name, args.join(", "))
            }
        }
    }
}

/// A list of patterns (one per column) that no row matches, if any.
pub fn witness(prog: &Program, rows: &[Vec<Pat>], tys: &[Ty], depth: u32) -> Option<Vec<String>> {
    if tys.is_empty() {
        return if rows.is_empty() { Some(vec![]) } else { None };
    }
    if depth > 64 {
        return None;
    }
    let ty0 = &tys[0];
    let mut heads: Vec<Ctor> = Vec::new();
    for r in rows {
        if let Pat::Ctor(c, _) = &r[0] {
            if !heads.contains(c) {
                heads.push(c.clone());
            }
        }
    }
    match ctors(prog, ty0) {
        Some(all) if !heads.is_empty() && all.iter().all(|(c, _)| heads.contains(c)) => {
            // every constructor appears: split on each of them
            for (c, ftys) in all {
                let spec = specialize(rows, &c, ftys.len());
                let mut sub_tys = ftys.clone();
                sub_tys.extend_from_slice(&tys[1..]);
                if let Some(w) = witness(prog, &spec, &sub_tys, depth + 1) {
                    let (args, rest) = w.split_at(ftys.len());
                    let mut out = vec![render(prog, ty0, &c, args)];
                    out.extend_from_slice(rest);
                    return Some(out);
                }
            }
            None
        }
        Some(all) => {
            // some constructor never appears: only the wildcard rows can cover it
            let def = default_rows(rows);
            witness(prog, &def, &tys[1..], depth + 1).map(|w| {
                let first = match all.iter().find(|(c, _)| !heads.contains(c)) {
                    Some((c, ftys)) if !heads.is_empty() => render(prog, ty0, c, &vec!["_".to_string(); ftys.len()]),
                    _ => "_".to_string(),
                };
                let mut out = vec![first];
                out.extend(w);
                out
            })
        }
        None => {
            let def = default_rows(rows);
            witness(prog, &def, &tys[1..], depth + 1).map(|w| {
                let mut out = vec!["_".to_string()];
                out.extend(w);
                out
            })
        }
    }
}

/// `None` if the arms cover every value of `ty`; otherwise a pattern they miss.
pub fn missing(prog: &Program, ty: &Ty, arms: Vec<Pat>) -> Option<String> {
    let rows: Vec<Vec<Pat>> = arms.into_iter().map(|p| vec![p]).collect();
    witness(prog, &rows, std::slice::from_ref(ty), 0).map(|mut w| w.remove(0))
}
