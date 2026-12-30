// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Sigra IR: the representation between the language and its backends.
//!
//! The IR is typed and monomorphic (every generic function is instantiated per type argument
//! list), and everything the source leaves implicit is explicit:
//!
//! - every intermediate value lives in a numbered local;
//! - moves and copies are distinct operands;
//! - destruction is explicit (`drop`, and `drop_if` guarded by a per-local drop flag);
//! - control flow is structured (`if`, labelled `loop` and `block` with `break`/`continue`),
//!   so a backend can map it to basic blocks, to WebAssembly's structured control flow, or
//!   interpret it directly;
//! - checks that can fail at run time carry a source location (`Loc`).
//!
//! The IR is independent of LLVM: `backend::llvm` is one consumer of it.

pub mod lower;

use std::fmt::Write as _;

use crate::frontend::lexer::FSpec;
use crate::semantic::builtins::Builtin;
pub use crate::semantic::types::Prim;

pub type TyId = u32;
pub type FuncId = u32;
pub type LocalIx = u32;
pub type Label = u32;

pub const T_INT: TyId = 0;
pub const T_FLOAT: TyId = 1;
pub const T_BOOL: TyId = 2;
pub const T_UNIT: TyId = 3;
pub const T_STR: TyId = 4;

#[derive(Clone, Debug, PartialEq)]
pub enum TyKind {
    Int,
    Float,
    /// A sized number: `Int8` ... `UInt64`, `Float32`.
    Prim(Prim),
    Bool,
    Unit,
    Str,
    List(TyId),
    /// `Map<K, V>`: the runtime's insertion-ordered hash table.
    Map(TyId, TyId),
    /// `Set<T>`: the same table without values.
    Set(TyId),
    /// `Ptr<T>`: a raw C pointer.
    Ptr(TyId),
    /// `extern "C" fn(A, B) -> R`: a C function pointer; its parameter types and its result.
    CFn(Vec<TyId>, TyId),
    /// `fn(A, B) -> R`: a Sigra function value, called with Sigra's own convention (a borrowed
    /// parameter is passed by value when its type is Copy, by pointer otherwise).
    Fn(Vec<TyId>, TyId),
    Struct(Vec<(String, TyId)>),
    Enum(Vec<(String, Vec<TyId>)>),
}

#[derive(Clone, Debug)]
pub struct IrType {
    pub kind: TyKind,
    /// Display name, e.g. `Option<String>`.
    pub name: String,
    /// Does dropping a value of this type free memory? (Equivalently: the type is not `Copy`.)
    pub needs_drop: bool,
    /// For structs: one flag per field; for enums: one list per variant. A boxed field is stored
    /// behind a heap pointer because its type contains the enclosing type (recursive types).
    pub boxed: Vec<Vec<bool>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Loc {
    pub file: u32,
    pub line: u32,
    pub col: u32,
}

#[derive(Clone, Debug)]
pub enum Proj {
    Field(u32),
    VariantField(u32, u32),
    /// List element; the location is where a bounds failure is reported (`None`: unchecked,
    /// used where the compiler has proved the index is in bounds).
    Index(Operand, Option<Loc>),
    /// The value of a map entry, found by the key stored at the place; a missing key panics at
    /// the location.
    Key(Place, Loc),
}

#[derive(Clone, Debug)]
pub struct Place {
    pub local: LocalIx,
    pub projs: Vec<Proj>,
}

impl Place {
    pub fn local(l: LocalIx) -> Place {
        Place { local: l, projs: Vec::new() }
    }
    pub fn field(&self, i: u32) -> Place {
        let mut p = self.clone();
        p.projs.push(Proj::Field(i));
        p
    }
    pub fn variant_field(&self, v: u32, i: u32) -> Place {
        let mut p = self.clone();
        p.projs.push(Proj::VariantField(v, i));
        p
    }
}

#[derive(Clone, Debug)]
pub enum Const {
    Int(i64),
    Float(f64),
    Bool(bool),
    Unit,
    Str(String),
    /// A zero value of the given type (only used where the value is never observed, after a
    /// diverging expression).
    Zero(TyId),
    /// The C entry point of a Sigra function, a callback that C code can call.
    Fn(FuncId),
    /// The address of a foreign function, by its symbol.
    ExternFn(String),
    /// A Sigra function as a value (`fn(...)`), called with Sigra's own convention.
    Func(FuncId),
}

#[derive(Clone, Debug)]
pub enum Operand {
    Copy(Place),
    Move(Place),
    Const(Const),
}

#[derive(Clone, Debug)]
pub enum Arg {
    Val(Operand),
    /// A read-only borrow of a place.
    Ref(Place),
    /// A mutable borrow of a place.
    Mut(Place),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

/// Built-in operations. Most take their operands as `Arg`s in a fixed order (receiver first).
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Deep copy: (Ref value) -> T
    Clone(TyId),
    /// Structural equality: (Ref a, Ref b) -> Bool
    Eq(TyId),
    /// Ordering of `String`s and other non-scalar `Ord` types: (Ref a, Ref b) -> Bool
    Compare(TyId, BinOp),
    /// Append the text form of a value: (Mut buffer, Ref value)
    Show(TyId, FSpec),
    /// Append a literal: (Mut buffer)
    AppendLit(String),
    /// (Ref a, Ref b) -> String
    Concat,
    /// Write a String: (Ref text)
    Print { newline: bool, stderr: bool },
    /// Abort with a message: (Ref text) -> never returns
    Panic,
    /// A built-in function or method; type arguments as instantiated.
    Builtin(Builtin, Vec<TyId>),
}

#[derive(Clone, Debug)]
pub enum Rvalue {
    Use(Operand),
    /// Arithmetic and comparison on Int, Float and Bool; integer overflow and division by zero
    /// are checked and reported at the location.
    Bin(BinOp, TyId, Operand, Operand, Loc),
    /// Proven non-overflowing signed 64-bit integer arithmetic (`add nsw` / `sub nsw` / `mul nsw`),
    /// emitted only by the optimizer when static range analysis proves overflow is impossible.
    UncheckedBin(BinOp, TyId, Operand, Operand),
    Un(UnOp, TyId, Operand, Loc),
    Struct(TyId, Vec<Operand>),
    Variant(TyId, u32, Vec<Operand>),
    List(TyId, Vec<Operand>),
    /// The variant index of an enum value, as an Int.
    Tag(Place),
    /// The address of a place, stored in a by-reference local.
    AddrOf(Place),
    Call(FuncId, Vec<Arg>),
    /// A call through the C ABI: the foreign function, the arguments (strings and lists are
    /// passed by reference), the result type, and where a failure is reported.
    Extern(Callee, Vec<Arg>, TyId, Loc),
    Op(Op, Vec<Arg>, Loc),
}

/// What a call through the C ABI calls.
#[derive(Clone, Debug)]
pub enum Callee {
    /// A foreign function declared in an `extern "C"` block, by its symbol.
    Symbol(String),
    /// A C function pointer: the operand that holds it, and its `extern "C" fn` type.
    Pointer(Operand, TyId),
    /// A Sigra function value: the operand that holds it, and its `fn` type.
    Value(Operand, TyId),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Assign(Place, Rvalue),
    Eval(Rvalue),
    Drop(Place),
    /// The place's last projection is a field: if that field is stored behind a pointer (a boxed
    /// field of a recursive type), free the box, whose contents were moved out or dropped
    /// already. Nothing for a field stored inline.
    FreeBox(Place),
    SetFlag(LocalIx, bool),
    /// If the flag is set, drop the place and clear the flag.
    DropIf(LocalIx, Place),
    If(Operand, Vec<Stmt>, Vec<Stmt>),
    /// `continue` jumps to `latch`, then back to the start of `body`.
    Loop { label: Label, body: Vec<Stmt>, latch: Vec<Stmt> },
    Block { label: Label, body: Vec<Stmt> },
    /// Leave the loop or block with this label.
    Break(Label),
    Continue(Label),
    Return(Operand),
    Panic(String, Loc),
}

#[derive(Clone, Debug)]
pub struct IrLocal {
    pub name: String,
    pub ty: TyId,
    /// Holds the address of a value of `ty` (borrowed parameters and bindings).
    pub by_ref: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassMode {
    /// The value itself (copied or moved into the callee).
    Value,
    /// A read-only pointer to the caller's value (borrowed non-Copy parameters).
    Ref,
    /// An exclusive mutable pointer to the caller's value (`mut` parameters; guaranteed non-aliasing).
    MutRef,
}

impl PassMode {
    pub fn is_ref(self) -> bool {
        matches!(self, PassMode::Ref | PassMode::MutRef)
    }
}

#[derive(Clone, Debug)]
pub struct IrFunc {
    pub name: String,
    pub symbol: String,
    /// The function of the program this one was made from (one source function can have several
    /// instances, one per list of type arguments).
    pub source: u32,
    pub params: Vec<(LocalIx, PassMode)>,
    pub ret: TyId,
    pub locals: Vec<IrLocal>,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub struct IrExtern {
    pub symbol: String,
    pub params: Vec<TyId>,
    /// Which parameters are `mut` (a C struct is then passed as a pointer).
    pub muts: Vec<bool>,
    pub ret: TyId,
}

#[derive(Clone, Debug)]
pub struct IrProgram {
    pub types: Vec<IrType>,
    pub funcs: Vec<IrFunc>,
    pub externs: Vec<IrExtern>,
    pub main: FuncId,
    /// For `sigra test`: the tests, in order. When this is not empty the entry point runs the
    /// test whose index is the program's first argument, and `main` is not used.
    pub tests: Vec<FuncId>,
    /// Source file names, indexed by `Loc::file`.
    pub files: Vec<String>,
}

impl IrProgram {
    pub fn ty(&self, t: TyId) -> &IrType {
        &self.types[t as usize]
    }
    pub fn needs_drop(&self, t: TyId) -> bool {
        self.types[t as usize].needs_drop
    }
}

// ----- printing ----------------------------------------------------------------------------

fn place_str(p: &Place, f: &IrFunc) -> String {
    let mut s = format!("%{}", p.local);
    if f.locals[p.local as usize].by_ref {
        s = format!("(*{})", s);
    }
    for pr in &p.projs {
        match pr {
            Proj::Field(i) => s.push_str(&format!(".{}", i)),
            Proj::VariantField(v, i) => s.push_str(&format!(".<v{}>{}", v, i)),
            Proj::Index(o, l) => s.push_str(&format!("[{}{}]", op_str(o, f), if l.is_some() { "" } else { " unchecked" })),
            Proj::Key(k, _) => s.push_str(&format!("[key {}]", place_str(k, f))),
        }
    }
    s
}

fn op_str(o: &Operand, f: &IrFunc) -> String {
    match o {
        Operand::Copy(p) => format!("copy {}", place_str(p, f)),
        Operand::Move(p) => format!("move {}", place_str(p, f)),
        Operand::Const(c) => match c {
            Const::Int(v) => v.to_string(),
            Const::Float(v) => format!("{:?}", v),
            Const::Bool(b) => b.to_string(),
            Const::Unit => "()".into(),
            Const::Str(s) => format!("{:?}", s),
            Const::Zero(t) => format!("zero<{}>", t),
            Const::Fn(id) => format!("fn {}", id),
            Const::ExternFn(s) => format!("extern fn {}", s),
            Const::Func(id) => format!("func {}", id),
        },
    }
}

fn arg_str(a: &Arg, f: &IrFunc) -> String {
    match a {
        Arg::Val(o) => op_str(o, f),
        Arg::Ref(p) => format!("&{}", place_str(p, f)),
        Arg::Mut(p) => format!("&mut {}", place_str(p, f)),
    }
}

fn rv_str(r: &Rvalue, f: &IrFunc, prog: &IrProgram) -> String {
    let args = |a: &[Arg]| a.iter().map(|x| arg_str(x, f)).collect::<Vec<_>>().join(", ");
    let ops = |a: &[Operand]| a.iter().map(|x| op_str(x, f)).collect::<Vec<_>>().join(", ");
    match r {
        Rvalue::Use(o) => op_str(o, f),
        Rvalue::Bin(op, t, a, b, _) => format!("{:?}<{}>({}, {})", op, prog.ty(*t).name, op_str(a, f), op_str(b, f)),
        Rvalue::UncheckedBin(op, t, a, b) => format!("{:?}_unchecked<{}>({}, {})", op, prog.ty(*t).name, op_str(a, f), op_str(b, f)),
        Rvalue::Un(op, t, a, _) => format!("{:?}<{}>({})", op, prog.ty(*t).name, op_str(a, f)),
        Rvalue::Struct(t, xs) => format!("{} {{ {} }}", prog.ty(*t).name, ops(xs)),
        Rvalue::Variant(t, v, xs) => {
            let vname = match &prog.ty(*t).kind {
                TyKind::Enum(vs) => vs[*v as usize].0.clone(),
                _ => v.to_string(),
            };
            format!("{}.{}({})", prog.ty(*t).name, vname, ops(xs))
        }
        Rvalue::List(t, xs) => format!("{} [{}]", prog.ty(*t).name, ops(xs)),
        Rvalue::Tag(p) => format!("tag {}", place_str(p, f)),
        Rvalue::AddrOf(p) => format!("&{}", place_str(p, f)),
        Rvalue::Call(id, a) => format!("call {}({})", prog.funcs[*id as usize].name, args(a)),
        Rvalue::Extern(Callee::Symbol(s), a, _, _) => format!("extern {}({})", s, args(a)),
        Rvalue::Extern(Callee::Pointer(o, _), a, _, _) => format!("extern ({})({})", op_str(o, f), args(a)),
        Rvalue::Extern(Callee::Value(o, _), a, _, _) => format!("call ({})({})", op_str(o, f), args(a)),
        Rvalue::Op(op, a, _) => format!("{:?}({})", op, args(a)),
    }
}

fn stmts_str(out: &mut String, ss: &[Stmt], f: &IrFunc, prog: &IrProgram, ind: usize) {
    let pad = "    ".repeat(ind);
    for s in ss {
        match s {
            Stmt::Assign(p, r) => {
                let _ = writeln!(out, "{}{} = {}", pad, place_str(p, f), rv_str(r, f, prog));
            }
            Stmt::Eval(r) => {
                let _ = writeln!(out, "{}{}", pad, rv_str(r, f, prog));
            }
            Stmt::Drop(p) => {
                let _ = writeln!(out, "{}drop {}", pad, place_str(p, f));
            }
            Stmt::FreeBox(p) => {
                let _ = writeln!(out, "{}free_box {}", pad, place_str(p, f));
            }
            Stmt::SetFlag(l, b) => {
                let _ = writeln!(out, "{}flag %{} = {}", pad, l, b);
            }
            Stmt::DropIf(l, p) => {
                let _ = writeln!(out, "{}drop_if %{} {}", pad, l, place_str(p, f));
            }
            Stmt::If(c, a, b) => {
                let _ = writeln!(out, "{}if {} {{", pad, op_str(c, f));
                stmts_str(out, a, f, prog, ind + 1);
                if !b.is_empty() {
                    let _ = writeln!(out, "{}}} else {{", pad);
                    stmts_str(out, b, f, prog, ind + 1);
                }
                let _ = writeln!(out, "{}}}", pad);
            }
            Stmt::Loop { label, body, latch } => {
                let _ = writeln!(out, "{}loop 'L{} {{", pad, label);
                stmts_str(out, body, f, prog, ind + 1);
                if !latch.is_empty() {
                    let _ = writeln!(out, "{}}} continue {{", pad);
                    stmts_str(out, latch, f, prog, ind + 1);
                }
                let _ = writeln!(out, "{}}}", pad);
            }
            Stmt::Block { label, body } => {
                let _ = writeln!(out, "{}block 'L{} {{", pad, label);
                stmts_str(out, body, f, prog, ind + 1);
                let _ = writeln!(out, "{}}}", pad);
            }
            Stmt::Break(l) => {
                let _ = writeln!(out, "{}break 'L{}", pad, l);
            }
            Stmt::Continue(l) => {
                let _ = writeln!(out, "{}continue 'L{}", pad, l);
            }
            Stmt::Return(o) => {
                let _ = writeln!(out, "{}return {}", pad, op_str(o, f));
            }
            Stmt::Panic(m, l) => {
                let _ = writeln!(out, "{}panic {:?} at {}:{}", pad, m, l.line, l.col);
            }
        }
    }
}

/// Text form of the IR, printed by `sigra build --emit-ir`.
pub fn print(prog: &IrProgram) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "; Sigra IR");
    for (i, t) in prog.types.iter().enumerate() {
        let body = match &t.kind {
            TyKind::List(e) => format!("list of {}", prog.ty(*e).name),
            TyKind::Map(k, v) => format!("map of {} to {}", prog.ty(*k).name, prog.ty(*v).name),
            TyKind::Set(e) => format!("set of {}", prog.ty(*e).name),
            TyKind::Ptr(e) => format!("pointer to {}", prog.ty(*e).name),
            TyKind::CFn(..) => "C function pointer".to_string(),
            TyKind::Fn(..) => "function".to_string(),
            TyKind::Struct(fs) => format!("struct {{ {} }}", fs.iter().map(|(n, t)| format!("{}: {}", n, prog.ty(*t).name)).collect::<Vec<_>>().join(", ")),
            TyKind::Enum(vs) => format!(
                "enum {{ {} }}",
                vs.iter()
                    .map(|(n, fs)| if fs.is_empty() { n.clone() } else { format!("{}({})", n, fs.iter().map(|t| prog.ty(*t).name.clone()).collect::<Vec<_>>().join(", ")) })
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            _ => continue,
        };
        let _ = writeln!(out, "type #{} {} = {}{}", i, t.name, body, if t.needs_drop { "" } else { "  (copy)" });
    }
    for f in &prog.funcs {
        let params: Vec<String> = f
            .params
            .iter()
            .map(|(l, m)| {
                let prefix = match m {
                    PassMode::Value => "",
                    PassMode::Ref => "&",
                    PassMode::MutRef => "&mut ",
                };
                format!("%{}: {}{}", l, prefix, prog.ty(f.locals[*l as usize].ty).name)
            })
            .collect();
        let _ = writeln!(out, "\nfn {}({}) -> {} {{", f.name, params.join(", "), prog.ty(f.ret).name);
        for (i, l) in f.locals.iter().enumerate() {
            let _ = writeln!(out, "    let %{}: {}{}  // {}", i, if l.by_ref { "&" } else { "" }, prog.ty(l.ty).name, l.name);
        }
        stmts_str(&mut out, &f.body, f, prog, 1);
        let _ = writeln!(out, "}}");
    }
    out
}
