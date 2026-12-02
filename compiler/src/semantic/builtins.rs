// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Built-in functions and methods.
//!
//! Built-ins are ordinary `FnDef`s with `FnKind::Builtin`, so calls to them are type-checked,
//! effect-checked and instantiated exactly like calls to user functions. Their implementation is
//! in the backend and the C runtime.

use crate::frontend::ast::ParamMode;
use crate::semantic::types::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Builtin {
    // free functions
    Print,
    Println,
    Eprint,
    Eprintln,
    ReadLine,
    Panic,
    Assert,
    Args,
    ClockNs,
    Exit,
    // Int
    IntAbs,
    IntPow,
    IntToFloat,
    IntMin,
    IntMax,
    // Float
    FloatAbs,
    FloatSqrt,
    FloatFloor,
    FloatCeil,
    FloatRound,
    FloatTrunc,
    FloatSin,
    FloatCos,
    FloatTan,
    FloatAtan,
    FloatExp,
    FloatLn,
    FloatLog10,
    FloatAtan2,
    FloatPow,
    FloatMin,
    FloatMax,
    FloatToInt,
    FloatIsNan,
    // String
    StrLen,
    StrIsEmpty,
    StrByte,
    StrSlice,
    StrContains,
    StrStartsWith,
    StrEndsWith,
    StrFind,
    StrSplit,
    StrTrim,
    StrToUpper,
    StrToLower,
    StrParseInt,
    StrParseFloat,
    StrRepeat,
    StrPush,
    StrLines,
    StrNew,
    StrFromByte,
    // List
    ListLen,
    ListIsEmpty,
    ListPush,
    ListPop,
    ListInsert,
    ListRemove,
    ListClear,
    ListContains,
    ListIndexOf,
    ListReverse,
    ListSort,
    ListSwap,
    ListJoin,
    ListNew,
    ListFilled,
    ListWithCapacity,
    // Option and Result
    OptUnwrap,
    OptExpect,
    ResUnwrap,
    ResExpect,
    // every type
    Clone,
    ToString,
}

use Builtin as B;
use ParamMode::{Borrow, Mut, Own};

fn g(name: &str, bounds: Bounds) -> GenericDef {
    GenericDef { name: name.into(), bounds }
}

#[allow(clippy::too_many_arguments)]
fn def(
    prog: &mut Program,
    ident: &str,
    owner: Option<Owner>,
    generics: Vec<GenericDef>,
    impl_generics: usize,
    self_mode: Option<ParamMode>,
    params: Vec<(&str, ParamMode, Ty)>,
    ret: Ty,
    effects: &[&str],
    b: Builtin,
) -> FnId {
    let name = match owner {
        None => ident.to_string(),
        Some(Owner::Adt(id)) => format!("{}.{}", prog.adt(id).name, ident),
        Some(Owner::Builtin(t)) => format!(
            "{}.{}",
            match t {
                BuiltinTy::Int => "Int",
                BuiltinTy::Float => "Float",
                BuiltinTy::Bool => "Bool",
                BuiltinTy::Str => "String",
                BuiltinTy::List => "List",
            },
            ident
        ),
    };
    let span = prog.module(prog.prelude).ast.items.first().map(|i| i.span).unwrap_or_default();
    let fd = FnDef {
        ident: ident.into(),
        name,
        module: prog.prelude,
        owner,
        generics,
        impl_generics,
        params: params.into_iter().map(|(n, mode, ty)| ParamDef { name: n.into(), mode, ty, span }).collect(),
        self_mode,
        ret,
        effects: effects.iter().map(|e| e.to_string()).collect(),
        is_pub: true,
        span,
        kind: FnKind::Builtin(b),
        is_test: false,
    };
    prog.fns.push(fd);
    let id = prog.fns.len() as FnId - 1;
    match owner {
        None => {
            prog.builtin_fns.insert(ident.into(), id);
        }
        Some(Owner::Builtin(t)) => {
            prog.builtin_methods.insert((t, ident.into()), id);
        }
        Some(Owner::Adt(a)) => {
            prog.methods.insert((a, ident.into()), id);
        }
    }
    id
}

/// Register all built-ins. Must run after the prelude (Option, Result) has been collected.
pub fn register(prog: &mut Program) {
    let t = || Ty::Param(0);
    let opt = |p: &Program, x: Ty| Ty::Adt(p.option, vec![x]);
    let none = Bounds::default();

    // free functions
    for (name, b, eff) in [("print", B::Print, "console"), ("println", B::Println, "console"), ("eprint", B::Eprint, "console"), ("eprintln", B::Eprintln, "console")] {
        def(prog, name, None, vec![g("T", Bounds::SHOW)], 0, None, vec![("value", Borrow, t())], Ty::Unit, &[eff], b);
    }
    let o = opt(prog, Ty::Str);
    def(prog, "read_line", None, vec![], 0, None, vec![], o, &["console"], B::ReadLine);
    def(prog, "panic", None, vec![], 0, None, vec![("message", Borrow, Ty::Str)], Ty::Never, &[], B::Panic);
    def(prog, "assert", None, vec![], 0, None, vec![("condition", Borrow, Ty::Bool)], Ty::Unit, &[], B::Assert);
    def(prog, "args", None, vec![], 0, None, vec![], Ty::list(Ty::Str), &["env"], B::Args);
    def(prog, "clock_ns", None, vec![], 0, None, vec![], Ty::Int, &["clock"], B::ClockNs);
    def(prog, "exit", None, vec![], 0, None, vec![("code", Borrow, Ty::Int)], Ty::Never, &["process"], B::Exit);

    // Int
    let int = Some(Owner::Builtin(BuiltinTy::Int));
    def(prog, "abs", int, vec![], 0, Some(Borrow), vec![], Ty::Int, &[], B::IntAbs);
    def(prog, "pow", int, vec![], 0, Some(Borrow), vec![("exponent", Borrow, Ty::Int)], Ty::Int, &[], B::IntPow);
    def(prog, "to_float", int, vec![], 0, Some(Borrow), vec![], Ty::Float, &[], B::IntToFloat);
    def(prog, "min", int, vec![], 0, Some(Borrow), vec![("other", Borrow, Ty::Int)], Ty::Int, &[], B::IntMin);
    def(prog, "max", int, vec![], 0, Some(Borrow), vec![("other", Borrow, Ty::Int)], Ty::Int, &[], B::IntMax);

    // Float
    let fl = Some(Owner::Builtin(BuiltinTy::Float));
    for (name, b) in [
        ("abs", B::FloatAbs),
        ("sqrt", B::FloatSqrt),
        ("floor", B::FloatFloor),
        ("ceil", B::FloatCeil),
        ("round", B::FloatRound),
        ("trunc", B::FloatTrunc),
        ("sin", B::FloatSin),
        ("cos", B::FloatCos),
        ("tan", B::FloatTan),
        ("atan", B::FloatAtan),
        ("exp", B::FloatExp),
        ("ln", B::FloatLn),
        ("log10", B::FloatLog10),
    ] {
        def(prog, name, fl, vec![], 0, Some(Borrow), vec![], Ty::Float, &[], b);
    }
    for (name, b) in [("atan2", B::FloatAtan2), ("pow", B::FloatPow), ("min", B::FloatMin), ("max", B::FloatMax)] {
        def(prog, name, fl, vec![], 0, Some(Borrow), vec![("other", Borrow, Ty::Float)], Ty::Float, &[], b);
    }
    def(prog, "to_int", fl, vec![], 0, Some(Borrow), vec![], Ty::Int, &[], B::FloatToInt);
    def(prog, "is_nan", fl, vec![], 0, Some(Borrow), vec![], Ty::Bool, &[], B::FloatIsNan);

    // String
    let s = Some(Owner::Builtin(BuiltinTy::Str));
    def(prog, "len", s, vec![], 0, Some(Borrow), vec![], Ty::Int, &[], B::StrLen);
    def(prog, "is_empty", s, vec![], 0, Some(Borrow), vec![], Ty::Bool, &[], B::StrIsEmpty);
    def(prog, "byte", s, vec![], 0, Some(Borrow), vec![("index", Borrow, Ty::Int)], Ty::Int, &[], B::StrByte);
    def(prog, "slice", s, vec![], 0, Some(Borrow), vec![("start", Borrow, Ty::Int), ("end", Borrow, Ty::Int)], Ty::Str, &[], B::StrSlice);
    for (name, b) in [("contains", B::StrContains), ("starts_with", B::StrStartsWith), ("ends_with", B::StrEndsWith)] {
        def(prog, name, s, vec![], 0, Some(Borrow), vec![("text", Borrow, Ty::Str)], Ty::Bool, &[], b);
    }
    let oi = opt(prog, Ty::Int);
    def(prog, "find", s, vec![], 0, Some(Borrow), vec![("text", Borrow, Ty::Str)], oi.clone(), &[], B::StrFind);
    def(prog, "split", s, vec![], 0, Some(Borrow), vec![("separator", Borrow, Ty::Str)], Ty::list(Ty::Str), &[], B::StrSplit);
    def(prog, "lines", s, vec![], 0, Some(Borrow), vec![], Ty::list(Ty::Str), &[], B::StrLines);
    for (name, b) in [("trim", B::StrTrim), ("to_upper", B::StrToUpper), ("to_lower", B::StrToLower)] {
        def(prog, name, s, vec![], 0, Some(Borrow), vec![], Ty::Str, &[], b);
    }
    def(prog, "parse_int", s, vec![], 0, Some(Borrow), vec![], oi, &[], B::StrParseInt);
    let of = opt(prog, Ty::Float);
    def(prog, "parse_float", s, vec![], 0, Some(Borrow), vec![], of, &[], B::StrParseFloat);
    def(prog, "repeat", s, vec![], 0, Some(Borrow), vec![("times", Borrow, Ty::Int)], Ty::Str, &[], B::StrRepeat);
    def(prog, "push", s, vec![], 0, Some(Mut), vec![("text", Borrow, Ty::Str)], Ty::Unit, &[], B::StrPush);
    def(prog, "new", s, vec![], 0, None, vec![], Ty::Str, &[], B::StrNew);
    def(prog, "from_byte", s, vec![], 0, None, vec![("byte", Borrow, Ty::Int)], Ty::Str, &[], B::StrFromByte);

    // List<T>
    let l = Some(Owner::Builtin(BuiltinTy::List));
    let lt = || vec![g("T", Bounds::default())];
    def(prog, "len", l, lt(), 1, Some(Borrow), vec![], Ty::Int, &[], B::ListLen);
    def(prog, "is_empty", l, lt(), 1, Some(Borrow), vec![], Ty::Bool, &[], B::ListIsEmpty);
    def(prog, "push", l, lt(), 1, Some(Mut), vec![("value", Own, t())], Ty::Unit, &[], B::ListPush);
    let ot = opt(prog, t());
    def(prog, "pop", l, lt(), 1, Some(Mut), vec![], ot, &[], B::ListPop);
    def(prog, "insert", l, lt(), 1, Some(Mut), vec![("index", Borrow, Ty::Int), ("value", Own, t())], Ty::Unit, &[], B::ListInsert);
    def(prog, "remove", l, lt(), 1, Some(Mut), vec![("index", Borrow, Ty::Int)], t(), &[], B::ListRemove);
    def(prog, "clear", l, lt(), 1, Some(Mut), vec![], Ty::Unit, &[], B::ListClear);
    def(prog, "contains", l, vec![g("T", Bounds::EQ)], 1, Some(Borrow), vec![("value", Borrow, t())], Ty::Bool, &[], B::ListContains);
    let oi = opt(prog, Ty::Int);
    def(prog, "index_of", l, vec![g("T", Bounds::EQ)], 1, Some(Borrow), vec![("value", Borrow, t())], oi, &[], B::ListIndexOf);
    def(prog, "reverse", l, lt(), 1, Some(Mut), vec![], Ty::Unit, &[], B::ListReverse);
    def(prog, "sort", l, vec![g("T", Bounds::ORD)], 1, Some(Mut), vec![], Ty::Unit, &[], B::ListSort);
    def(prog, "swap", l, lt(), 1, Some(Mut), vec![("i", Borrow, Ty::Int), ("j", Borrow, Ty::Int)], Ty::Unit, &[], B::ListSwap);
    def(prog, "join", l, lt(), 1, Some(Borrow), vec![("separator", Borrow, Ty::Str)], Ty::Str, &[], B::ListJoin);
    def(prog, "new", l, lt(), 1, None, vec![], Ty::list(t()), &[], B::ListNew);
    def(prog, "filled", l, vec![g("T", Bounds::CLONE)], 1, None, vec![("count", Borrow, Ty::Int), ("value", Borrow, t())], Ty::list(t()), &[], B::ListFilled);
    def(prog, "with_capacity", l, lt(), 1, None, vec![("capacity", Borrow, Ty::Int)], Ty::list(t()), &[], B::ListWithCapacity);

    // Option<T> and Result<T, E>
    let (option, result) = (prog.option, prog.result);
    def(prog, "unwrap", Some(Owner::Adt(option)), lt(), 1, Some(Own), vec![], t(), &[], B::OptUnwrap);
    def(prog, "expect", Some(Owner::Adt(option)), lt(), 1, Some(Own), vec![("message", Borrow, Ty::Str)], t(), &[], B::OptExpect);
    let rt = || vec![g("T", none), g("E", Bounds::SHOW)];
    def(prog, "unwrap", Some(Owner::Adt(result)), rt(), 2, Some(Own), vec![], t(), &[], B::ResUnwrap);
    def(prog, "expect", Some(Owner::Adt(result)), rt(), 2, Some(Own), vec![("message", Borrow, Ty::Str)], t(), &[], B::ResExpect);

    // methods every type has; looked up by name when nothing more specific exists
    def(prog, "clone", None, vec![g("T", Bounds::CLONE)], 1, Some(Borrow), vec![], t(), &[], B::Clone);
    def(prog, "to_string", None, vec![g("T", Bounds::SHOW)], 1, Some(Borrow), vec![], Ty::Str, &[], B::ToString);
    // `clone` and `to_string` were registered as free functions above by `def`; they are only
    // reachable as methods.
    prog.builtin_fns.remove("clone");
    prog.builtin_fns.remove("to_string");
}

/// The universal methods (`x.clone()`, `x.to_string()`), registered without an owner.
pub fn universal_method(prog: &Program, name: &str) -> Option<FnId> {
    if name != "clone" && name != "to_string" {
        return None;
    }
    prog.fns.iter().position(|f| f.owner.is_none() && f.self_mode.is_some() && f.ident == name).map(|i| i as FnId)
}
