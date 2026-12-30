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
    UnixTimeNs,
    Exit,
    // files
    ReadFile,
    WriteFile,
    AppendFile,
    DeleteFile,
    FileExists,
    ListDir,
    CreateDir,
    // networking (TCP sockets behind `uses net` / `net.listen` / `net.connect`)
    NetListen,
    NetAccept,
    NetConnect,
    NetRead,
    NetWrite,
    NetClose,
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
    StrSplitWhitespace,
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
    /// Internal (no name in the language): remove and return the last element of a list that is
    /// not empty. Used by a consuming `for` loop.
    ListTakeLast,
    ListSum,
    ListSortBy,
    ListMap,
    StrReplace,
    ListMin,
    ListMax,
    ListFilter,
    ListSort,
    ListSwap,
    ListJoin,
    ListNew,
    ListFilled,
    ListWithCapacity,
    ListExtend,
    // String builder pieces and the environment
    StrWithCapacity,
    StrPushByte,
    EnvVar,
    // Map<K, V>, and Set<T> where it behaves the same (a set is a map without values)
    MapNew,
    MapLen,
    MapIsEmpty,
    MapClear,
    MapContains,
    MapInsert,
    MapGet,
    MapGetOr,
    MapRemove,
    MapKeys,
    MapValues,
    SetInsert,
    SetRemove,
    SetToList,
    /// `m[key] = value` (not a method): insert or replace, dropping a replaced value.
    MapSet,
    // Ptr<T>: raw C pointers. Reading and writing through them is unsafe.
    PtrNull,
    PtrIsNull,
    PtrOffset,
    PtrRead,
    PtrWrite,
    PtrReadAt,
    PtrWriteAt,
    PtrReadString,
    /// `f.is_null()` on a C function pointer (`extern "C" fn(...)`).
    FnIsNull,
    // Option and Result
    OptUnwrap,
    OptExpect,
    ResUnwrap,
    ResExpect,
    // every type
    Clone,
    ToString,
    // numeric conversions (checked) and the methods of sized integers
    NumTo(NumTarget),
    /// `try_to_X`: the conversion, or `None` where `to_X` would stop the program.
    NumTryTo(NumTarget),
    NumWrappingAdd,
    NumWrappingSub,
    NumWrappingMul,
    NumAbs,
    NumMin,
    NumMax,
    NumPow,
}

use Builtin as B;

impl Builtin {
    /// An operation through a raw pointer: allowed only inside an `unsafe` block.
    pub fn is_unsafe(self) -> bool {
        matches!(self, B::PtrRead | B::PtrWrite | B::PtrReadAt | B::PtrWriteAt | B::PtrReadString)
    }

    /// A method that several number types share; its first type argument in the IR is the type
    /// of the receiver.
    pub fn on_numbers(self) -> bool {
        matches!(
            self,
            B::NumTo(_) | B::NumTryTo(_) | B::NumWrappingAdd | B::NumWrappingSub | B::NumWrappingMul | B::NumAbs | B::NumMin | B::NumMax | B::NumPow | B::FloatAbs | B::FloatSqrt | B::FloatFloor | B::FloatCeil | B::FloatRound | B::FloatTrunc | B::FloatMin | B::FloatMax | B::FloatIsNan
        )
    }
}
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
                BuiltinTy::Prim(p) => p.name(),
                BuiltinTy::Bool => "Bool",
                BuiltinTy::Str => "String",
                BuiltinTy::List => "List",
                BuiltinTy::Map => "Map",
                BuiltinTy::Set => "Set",
                BuiltinTy::Ptr => "Ptr",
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
    let o = opt(prog, Ty::Str);
    def(prog, "env_var", None, vec![], 0, None, vec![("name", Borrow, Ty::Str)], o, &["env"], B::EnvVar);
    def(prog, "clock_ns", None, vec![], 0, None, vec![], Ty::Int, &["clock"], B::ClockNs);
    def(prog, "unix_time_ns", None, vec![], 0, None, vec![], Ty::Int, &["clock"], B::UnixTimeNs);
    def(prog, "exit", None, vec![], 0, None, vec![("code", Borrow, Ty::Int)], Ty::Never, &["process"], B::Exit);

    // files: each behind the narrowest effect, failing with a message that names the path
    let res = |p: &Program, x: Ty| Ty::Adt(p.result, vec![x, Ty::Str]);
    let path = ("path", Borrow, Ty::Str);
    let r = res(prog, Ty::Str);
    def(prog, "read_file", None, vec![], 0, None, vec![path.clone()], r, &["fs.read"], B::ReadFile);
    let r = res(prog, Ty::Unit);
    def(prog, "write_file", None, vec![], 0, None, vec![path.clone(), ("text", Borrow, Ty::Str)], r.clone(), &["fs.write"], B::WriteFile);
    def(prog, "append_file", None, vec![], 0, None, vec![path.clone(), ("text", Borrow, Ty::Str)], r.clone(), &["fs.write"], B::AppendFile);
    def(prog, "create_dir", None, vec![], 0, None, vec![path.clone()], r.clone(), &["fs.write"], B::CreateDir);
    def(prog, "delete_file", None, vec![], 0, None, vec![path.clone()], r, &["fs.delete"], B::DeleteFile);
    def(prog, "file_exists", None, vec![], 0, None, vec![path.clone()], Ty::Bool, &["fs.read"], B::FileExists);
    let r = res(prog, Ty::list(Ty::Str));
    def(prog, "list_dir", None, vec![], 0, None, vec![path], r, &["fs.read"], B::ListDir);

    // networking: TCP sockets behind explicit `net`, `net.listen`, and `net.connect` effects
    let r_int = res(prog, Ty::Int);
    let r_str = res(prog, Ty::Str);
    let r_unit = res(prog, Ty::Unit);
    def(prog, "net_listen", None, vec![], 0, None, vec![("host", Borrow, Ty::Str), ("port", Borrow, Ty::Int)], r_int.clone(), &["net.listen"], B::NetListen);
    def(prog, "net_accept", None, vec![], 0, None, vec![("fd", Borrow, Ty::Int)], r_int.clone(), &["net.listen"], B::NetAccept);
    def(prog, "net_connect", None, vec![], 0, None, vec![("host", Borrow, Ty::Str), ("port", Borrow, Ty::Int)], r_int, &["net.connect"], B::NetConnect);
    def(prog, "net_read", None, vec![], 0, None, vec![("fd", Borrow, Ty::Int), ("max_bytes", Borrow, Ty::Int)], r_str, &["net"], B::NetRead);
    def(prog, "net_write", None, vec![], 0, None, vec![("fd", Borrow, Ty::Int), ("data", Borrow, Ty::Str)], r_unit, &["net"], B::NetWrite);
    def(prog, "net_close", None, vec![], 0, None, vec![("fd", Borrow, Ty::Int)], Ty::Unit, &[], B::NetClose);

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

    // conversions between numeric types: `to_int`, `to_float`, `to_int8`, ... `to_float32`.
    // They are checked: a value that does not fit in the target type stops the program.
    let mut targets: Vec<(String, NumTarget, Ty)> = vec![("to_int".into(), NumTarget::Int, Ty::Int), ("to_float".into(), NumTarget::Float, Ty::Float)];
    targets.extend(Prim::ALL.iter().map(|p| (format!("to_{}", p.method()), NumTarget::Prim(*p), Ty::Prim(*p))));
    let mut owners: Vec<(BuiltinTy, Ty)> = vec![(BuiltinTy::Int, Ty::Int), (BuiltinTy::Float, Ty::Float)];
    owners.extend(Prim::ALL.iter().map(|p| (BuiltinTy::Prim(*p), Ty::Prim(*p))));
    for (owner, oty) in &owners {
        for (name, target, tty) in &targets {
            // no conversion to the same type; Int.to_float and Float.to_int exist above
            if tty == oty || (*owner == BuiltinTy::Int && name == "to_float") || (*owner == BuiltinTy::Float && name == "to_int") {
                continue;
            }
            def(prog, name, Some(Owner::Builtin(*owner)), vec![], 0, Some(Borrow), vec![], tty.clone(), &[], B::NumTo(*target));
            let ot = Ty::Adt(prog.option, vec![tty.clone()]);
            def(prog, &format!("try_{}", name), Some(Owner::Builtin(*owner)), vec![], 0, Some(Borrow), vec![], ot, &[], B::NumTryTo(*target));
        }
    }
    // wrapping arithmetic on every integer type: the result modulo 2^bits, never an overflow
    let mut ints: Vec<(BuiltinTy, Ty)> = vec![(BuiltinTy::Int, Ty::Int)];
    ints.extend(Prim::ALL.iter().filter(|p| !p.is_float()).map(|p| (BuiltinTy::Prim(*p), Ty::Prim(*p))));
    for (owner, t) in &ints {
        for (name, b) in [("wrapping_add", B::NumWrappingAdd), ("wrapping_sub", B::NumWrappingSub), ("wrapping_mul", B::NumWrappingMul)] {
            def(prog, name, Some(Owner::Builtin(*owner)), vec![], 0, Some(Borrow), vec![("other", Borrow, t.clone())], t.clone(), &[], b);
        }
    }
    // sized integers
    for p in Prim::ALL.into_iter().filter(|p| !p.is_float()) {
        let o = Some(Owner::Builtin(BuiltinTy::Prim(p)));
        let t = Ty::Prim(p);
        if p.is_signed() {
            def(prog, "abs", o, vec![], 0, Some(Borrow), vec![], t.clone(), &[], B::NumAbs);
        }
        def(prog, "min", o, vec![], 0, Some(Borrow), vec![("other", Borrow, t.clone())], t.clone(), &[], B::NumMin);
        def(prog, "max", o, vec![], 0, Some(Borrow), vec![("other", Borrow, t.clone())], t.clone(), &[], B::NumMax);
        def(prog, "pow", o, vec![], 0, Some(Borrow), vec![("exponent", Borrow, Ty::Int)], t, &[], B::NumPow);
    }
    // Float32: the rounding and comparison methods of Float
    let f32o = Some(Owner::Builtin(BuiltinTy::Prim(Prim::F32)));
    let f32t = Ty::Prim(Prim::F32);
    for (name, b) in [("abs", B::FloatAbs), ("sqrt", B::FloatSqrt), ("floor", B::FloatFloor), ("ceil", B::FloatCeil), ("round", B::FloatRound), ("trunc", B::FloatTrunc)] {
        def(prog, name, f32o, vec![], 0, Some(Borrow), vec![], f32t.clone(), &[], b);
    }
    for (name, b) in [("min", B::FloatMin), ("max", B::FloatMax)] {
        def(prog, name, f32o, vec![], 0, Some(Borrow), vec![("other", Borrow, f32t.clone())], f32t.clone(), &[], b);
    }
    def(prog, "is_nan", f32o, vec![], 0, Some(Borrow), vec![], Ty::Bool, &[], B::FloatIsNan);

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
    def(prog, "split_whitespace", s, vec![], 0, Some(Borrow), vec![], Ty::list(Ty::Str), &[], B::StrSplitWhitespace);
    for (name, b) in [("trim", B::StrTrim), ("to_upper", B::StrToUpper), ("to_lower", B::StrToLower)] {
        def(prog, name, s, vec![], 0, Some(Borrow), vec![], Ty::Str, &[], b);
    }
    def(prog, "parse_int", s, vec![], 0, Some(Borrow), vec![], oi, &[], B::StrParseInt);
    let of = opt(prog, Ty::Float);
    def(prog, "parse_float", s, vec![], 0, Some(Borrow), vec![], of, &[], B::StrParseFloat);
    def(prog, "repeat", s, vec![], 0, Some(Borrow), vec![("times", Borrow, Ty::Int)], Ty::Str, &[], B::StrRepeat);
    // replace(from, to): a copy with every non-overlapping `from`, left to right, replaced by `to`
    def(prog, "replace", s, vec![], 0, Some(Borrow), vec![("from", Borrow, Ty::Str), ("to", Borrow, Ty::Str)], Ty::Str, &[], B::StrReplace);
    def(prog, "push", s, vec![], 0, Some(Mut), vec![("text", Borrow, Ty::Str)], Ty::Unit, &[], B::StrPush);
    def(prog, "new", s, vec![], 0, None, vec![], Ty::Str, &[], B::StrNew);
    def(prog, "from_byte", s, vec![], 0, None, vec![("byte", Borrow, Ty::Int)], Ty::Str, &[], B::StrFromByte);
    def(prog, "with_capacity", s, vec![], 0, None, vec![("capacity", Borrow, Ty::Int)], Ty::Str, &[], B::StrWithCapacity);
    def(prog, "push_byte", s, vec![], 0, Some(Mut), vec![("byte", Borrow, Ty::Int)], Ty::Unit, &[], B::StrPushByte);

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
    // min() / max(): a copy of the first smallest / largest element by the order `sort` uses;
    // None for an empty list
    let oc = opt(prog, t());
    def(prog, "min", l, vec![g("T", Bounds::ORD.union(Bounds::CLONE))], 1, Some(Borrow), vec![], oc.clone(), &[], B::ListMin);
    def(prog, "max", l, vec![g("T", Bounds::ORD.union(Bounds::CLONE))], 1, Some(Borrow), vec![], oc, &[], B::ListMax);
    def(prog, "swap", l, lt(), 1, Some(Mut), vec![("i", Borrow, Ty::Int), ("j", Borrow, Ty::Int)], Ty::Unit, &[], B::ListSwap);
    def(prog, "join", l, lt(), 1, Some(Borrow), vec![("separator", Borrow, Ty::Str)], Ty::Str, &[], B::ListJoin);
    def(prog, "sum", l, lt(), 1, Some(Borrow), vec![], t(), &[], B::ListSum);
    // map(f) -> List<U>: f applied to each element, in order; filter(keep) -> List<T>: copies of
    // the elements for which keep is true, in order. The list itself is only read.
    def(prog, "map", l, vec![g("T", Bounds::default()), g("U", Bounds::default())], 1, Some(Borrow), vec![("f", Borrow, Ty::Fn(vec![Ty::Param(0)], Box::new(Ty::Param(1))))], Ty::list(Ty::Param(1)), &[], B::ListMap);
    def(prog, "filter", l, vec![g("T", Bounds::CLONE)], 1, Some(Borrow), vec![("keep", Borrow, Ty::Fn(vec![t()], Box::new(Ty::Bool)))], Ty::list(t()), &[], B::ListFilter);
    def(prog, "sort_by", l, lt(), 1, Some(Mut), vec![("before", Borrow, Ty::Fn(vec![t(), t()], Box::new(Ty::Bool)))], Ty::Unit, &[], B::ListSortBy);
    def(prog, "new", l, lt(), 1, None, vec![], Ty::list(t()), &[], B::ListNew);
    def(prog, "filled", l, vec![g("T", Bounds::CLONE)], 1, None, vec![("count", Borrow, Ty::Int), ("value", Borrow, t())], Ty::list(t()), &[], B::ListFilled);
    def(prog, "with_capacity", l, lt(), 1, None, vec![("capacity", Borrow, Ty::Int)], Ty::list(t()), &[], B::ListWithCapacity);
    def(prog, "extend", l, lt(), 1, Some(Mut), vec![("other", Own, Ty::list(t()))], Ty::Unit, &[], B::ListExtend);

    // Map<K, V>: keys are found by hashing and equality; iteration follows insertion order
    let m = Some(Owner::Builtin(BuiltinTy::Map));
    let mg = || vec![g("K", none), g("V", none)];
    let (k, v) = (|| Ty::Param(0), || Ty::Param(1));
    def(prog, "new", m, mg(), 2, None, vec![], Ty::map(k(), v()), &[], B::MapNew);
    def(prog, "len", m, mg(), 2, Some(Borrow), vec![], Ty::Int, &[], B::MapLen);
    def(prog, "is_empty", m, mg(), 2, Some(Borrow), vec![], Ty::Bool, &[], B::MapIsEmpty);
    def(prog, "clear", m, mg(), 2, Some(Mut), vec![], Ty::Unit, &[], B::MapClear);
    def(prog, "contains", m, mg(), 2, Some(Borrow), vec![("key", Borrow, k())], Ty::Bool, &[], B::MapContains);
    let ov = opt(prog, v());
    def(prog, "insert", m, mg(), 2, Some(Mut), vec![("key", Own, k()), ("value", Own, v())], ov.clone(), &[], B::MapInsert);
    def(prog, "get", m, mg(), 2, Some(Borrow), vec![("key", Borrow, k())], ov.clone(), &[], B::MapGet);
    def(prog, "get_or", m, mg(), 2, Some(Borrow), vec![("key", Borrow, k()), ("default", Own, v())], v(), &[], B::MapGetOr);
    def(prog, "remove", m, mg(), 2, Some(Mut), vec![("key", Borrow, k())], ov, &[], B::MapRemove);
    def(prog, "keys", m, mg(), 2, Some(Borrow), vec![], Ty::list(k()), &[], B::MapKeys);
    def(prog, "values", m, mg(), 2, Some(Borrow), vec![], Ty::list(v()), &[], B::MapValues);

    // Set<T>
    let st = Some(Owner::Builtin(BuiltinTy::Set));
    def(prog, "new", st, lt(), 1, None, vec![], Ty::set(t()), &[], B::MapNew);
    def(prog, "len", st, lt(), 1, Some(Borrow), vec![], Ty::Int, &[], B::MapLen);
    def(prog, "is_empty", st, lt(), 1, Some(Borrow), vec![], Ty::Bool, &[], B::MapIsEmpty);
    def(prog, "clear", st, lt(), 1, Some(Mut), vec![], Ty::Unit, &[], B::MapClear);
    def(prog, "contains", st, lt(), 1, Some(Borrow), vec![("value", Borrow, t())], Ty::Bool, &[], B::MapContains);
    def(prog, "insert", st, lt(), 1, Some(Mut), vec![("value", Own, t())], Ty::Bool, &[], B::SetInsert);
    def(prog, "remove", st, lt(), 1, Some(Mut), vec![("value", Borrow, t())], Ty::Bool, &[], B::SetRemove);
    def(prog, "to_list", st, lt(), 1, Some(Borrow), vec![], Ty::list(t()), &[], B::SetToList);

    // Ptr<T>: raw C pointers (Sigra Bridge). Getting, comparing and moving them is safe; reading
    // and writing through them is `unsafe`.
    let pt = Some(Owner::Builtin(BuiltinTy::Ptr));
    def(prog, "null", pt, lt(), 1, None, vec![], Ty::ptr(t()), &[], B::PtrNull);
    def(prog, "is_null", pt, lt(), 1, Some(Borrow), vec![], Ty::Bool, &[], B::PtrIsNull);
    def(prog, "offset", pt, lt(), 1, Some(Borrow), vec![("count", Borrow, Ty::Int)], Ty::ptr(t()), &[], B::PtrOffset);
    def(prog, "read", pt, lt(), 1, Some(Borrow), vec![], t(), &[], B::PtrRead);
    def(prog, "write", pt, lt(), 1, Some(Borrow), vec![("value", Borrow, t())], Ty::Unit, &[], B::PtrWrite);
    def(prog, "read_at", pt, lt(), 1, Some(Borrow), vec![("index", Borrow, Ty::Int)], t(), &[], B::PtrReadAt);
    def(prog, "write_at", pt, lt(), 1, Some(Borrow), vec![("index", Borrow, Ty::Int), ("value", Borrow, t())], Ty::Unit, &[], B::PtrWriteAt);
    def(prog, "read_string", pt, lt(), 1, Some(Borrow), vec![], Ty::Str, &[], B::PtrReadString);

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
    // a C function pointer may be null when it comes from C (a struct field, for example)
    def(prog, "is_null", None, vec![g("T", none)], 1, Some(Borrow), vec![], Ty::Bool, &[], B::FnIsNull);
    // `clone`, `to_string` and `is_null` were registered as free functions above by `def`; they
    // are only reachable as methods.
    prog.builtin_fns.remove("clone");
    prog.builtin_fns.remove("to_string");
    prog.builtin_fns.remove("is_null");
}

/// `is_null` on a C function pointer.
pub fn fn_is_null(prog: &Program) -> Option<FnId> {
    prog.fns.iter().position(|f| f.kind == FnKind::Builtin(Builtin::FnIsNull)).map(|i| i as FnId)
}

/// The universal methods (`x.clone()`, `x.to_string()`), registered without an owner.
pub fn universal_method(prog: &Program, name: &str) -> Option<FnId> {
    if name != "clone" && name != "to_string" {
        return None;
    }
    prog.fns.iter().position(|f| f.owner.is_none() && f.self_mode.is_some() && f.ident == name).map(|i| i as FnId)
}
