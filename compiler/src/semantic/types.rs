// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Types and the program-wide tables built by semantic analysis.

use std::collections::HashMap;

use crate::diag::{FileId, SourceMap, Span};
use crate::frontend::ast::{self, NodeId, ParamMode};

pub type AdtId = u32;
pub type FnId = u32;
pub type ConstId = u32;
pub type ModId = u32;
pub type LocalId = u32;

/// The sized numbers besides `Int` (64-bit signed) and `Float` (IEEE 754 binary64).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Prim {
    I8,
    I16,
    I32,
    U8,
    U16,
    U32,
    U64,
    F32,
}

impl Prim {
    pub const ALL: [Prim; 8] = [Prim::I8, Prim::I16, Prim::I32, Prim::U8, Prim::U16, Prim::U32, Prim::U64, Prim::F32];

    /// The type's name in Sigra.
    pub fn name(self) -> &'static str {
        match self {
            Prim::I8 => "Int8",
            Prim::I16 => "Int16",
            Prim::I32 => "Int32",
            Prim::U8 => "UInt8",
            Prim::U16 => "UInt16",
            Prim::U32 => "UInt32",
            Prim::U64 => "UInt64",
            Prim::F32 => "Float32",
        }
    }

    pub fn from_name(name: &str) -> Option<Prim> {
        Prim::ALL.into_iter().find(|p| p.name() == name)
    }

    /// The suffix of the conversion method to this type: `to_int8`, `to_float32`.
    pub fn method(self) -> &'static str {
        match self {
            Prim::I8 => "int8",
            Prim::I16 => "int16",
            Prim::I32 => "int32",
            Prim::U8 => "uint8",
            Prim::U16 => "uint16",
            Prim::U32 => "uint32",
            Prim::U64 => "uint64",
            Prim::F32 => "float32",
        }
    }

    pub fn is_float(self) -> bool {
        self == Prim::F32
    }

    pub fn is_signed(self) -> bool {
        matches!(self, Prim::I8 | Prim::I16 | Prim::I32 | Prim::F32)
    }

    pub fn bits(self) -> u32 {
        match self {
            Prim::I8 | Prim::U8 => 8,
            Prim::I16 | Prim::U16 => 16,
            Prim::I32 | Prim::U32 | Prim::F32 => 32,
            Prim::U64 => 64,
        }
    }

    /// The smallest and largest value of an integer type.
    pub fn range(self) -> (i128, i128) {
        match self {
            Prim::I8 => (i8::MIN as i128, i8::MAX as i128),
            Prim::I16 => (i16::MIN as i128, i16::MAX as i128),
            Prim::I32 => (i32::MIN as i128, i32::MAX as i128),
            Prim::U8 => (0, u8::MAX as i128),
            Prim::U16 => (0, u16::MAX as i128),
            Prim::U32 => (0, u32::MAX as i128),
            Prim::U64 => (0, u64::MAX as i128),
            Prim::F32 => (0, 0),
        }
    }

    /// The code of a conversion target in the runtime: 0 is `Int`, then the sized integers.
    pub fn kind_code(self) -> i32 {
        match self {
            Prim::I8 => 1,
            Prim::I16 => 2,
            Prim::I32 => 3,
            Prim::U8 => 4,
            Prim::U16 => 5,
            Prim::U32 => 6,
            Prim::U64 => 7,
            Prim::F32 => -1,
        }
    }
}

/// The target of a numeric conversion method (`to_int`, `to_float`, `to_uint8`, ...).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumTarget {
    Int,
    Float,
    Prim(Prim),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Int,
    Float,
    /// A sized number: `Int8` ... `UInt64`, `Float32`.
    Prim(Prim),
    Bool,
    /// The `String` type.
    Str,
    Unit,
    /// The type of expressions that never produce a value (`return`, `panic(..)`).
    Never,
    List(Box<Ty>),
    /// `Map<K, V>`: a hash map that keeps insertion order.
    Map(Box<Ty>, Box<Ty>),
    /// `Set<T>`: a hash set that keeps insertion order.
    Set(Box<Ty>),
    /// `Ptr<T>`: a raw C pointer (Sigra Bridge). Reading or writing through it is `unsafe`.
    Ptr(Box<Ty>),
    /// `extern "C" fn(A, B) -> R`: a C function pointer (Sigra Bridge callbacks): its parameter
    /// types and its result (`Unit` when it returns nothing).
    CFn(Vec<Ty>, Box<Ty>),
    /// `fn(A, B) -> R`: a Sigra function as a value, a plain function that performs no effects
    /// (§3.7). Its parameters are borrowed.
    Fn(Vec<Ty>, Box<Ty>),
    Adt(AdtId, Vec<Ty>),
    /// A generic parameter of the item being checked, by index.
    Param(u32),
    /// An inference variable (only during type checking).
    Var(u32),
    /// Produced after an error has been reported; unifies with everything.
    Error,
}

impl Ty {
    pub fn list(t: Ty) -> Ty {
        Ty::List(Box::new(t))
    }
    pub fn map(k: Ty, v: Ty) -> Ty {
        Ty::Map(Box::new(k), Box::new(v))
    }
    pub fn set(t: Ty) -> Ty {
        Ty::Set(Box::new(t))
    }
    pub fn ptr(t: Ty) -> Ty {
        Ty::Ptr(Box::new(t))
    }
    pub fn is_error(&self) -> bool {
        matches!(self, Ty::Error)
    }
    pub fn has_vars(&self) -> bool {
        match self {
            Ty::Var(_) => true,
            Ty::List(t) | Ty::Set(t) | Ty::Ptr(t) => t.has_vars(),
            Ty::Map(k, v) => k.has_vars() || v.has_vars(),
            Ty::CFn(ps, r) | Ty::Fn(ps, r) => ps.iter().any(|p| p.has_vars()) || r.has_vars(),
            Ty::Adt(_, args) => args.iter().any(|a| a.has_vars()),
            _ => false,
        }
    }
    pub fn has_params(&self) -> bool {
        match self {
            Ty::Param(_) => true,
            Ty::List(t) | Ty::Set(t) | Ty::Ptr(t) => t.has_params(),
            Ty::Map(k, v) => k.has_params() || v.has_params(),
            Ty::CFn(ps, r) | Ty::Fn(ps, r) => ps.iter().any(|p| p.has_params()) || r.has_params(),
            Ty::Adt(_, args) => args.iter().any(|a| a.has_params()),
            _ => false,
        }
    }
    /// Replace `Param(i)` with `args[i]`.
    pub fn subst(&self, args: &[Ty]) -> Ty {
        match self {
            Ty::Param(i) => args.get(*i as usize).cloned().unwrap_or(Ty::Error),
            Ty::List(t) => Ty::List(Box::new(t.subst(args))),
            Ty::Map(k, v) => Ty::map(k.subst(args), v.subst(args)),
            Ty::Set(t) => Ty::set(t.subst(args)),
            Ty::Ptr(t) => Ty::ptr(t.subst(args)),
            Ty::CFn(ps, r) => Ty::CFn(ps.iter().map(|p| p.subst(args)).collect(), Box::new(r.subst(args))),
            Ty::Fn(ps, r) => Ty::Fn(ps.iter().map(|p| p.subst(args)).collect(), Box::new(r.subst(args))),
            Ty::Adt(id, a) => Ty::Adt(*id, a.iter().map(|t| t.subst(args)).collect()),
            other => other.clone(),
        }
    }
}

/// Capabilities a generic parameter can require of its type argument.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Bounds(pub u8);

impl Bounds {
    pub const COPY: Bounds = Bounds(1);
    pub const CLONE: Bounds = Bounds(2);
    pub const EQ: Bounds = Bounds(4);
    pub const ORD: Bounds = Bounds(8);
    pub const SHOW: Bounds = Bounds(16);
    pub fn contains(self, other: Bounds) -> bool {
        self.0 & other.0 == other.0
    }
    pub fn union(self, other: Bounds) -> Bounds {
        Bounds(self.0 | other.0)
    }
    pub fn from_name(name: &str) -> Option<Bounds> {
        Some(match name {
            "Copy" => Bounds::COPY,
            "Clone" => Bounds::CLONE,
            "Eq" => Bounds::EQ,
            "Ord" => Bounds::ORD,
            "Show" => Bounds::SHOW,
            _ => return None,
        })
    }
    pub fn names(self) -> Vec<&'static str> {
        let mut v = Vec::new();
        for (b, n) in [(Bounds::COPY, "Copy"), (Bounds::CLONE, "Clone"), (Bounds::EQ, "Eq"), (Bounds::ORD, "Ord"), (Bounds::SHOW, "Show")] {
            if self.contains(b) {
                v.push(n);
            }
        }
        v
    }
}

#[derive(Clone, Debug)]
pub struct GenericDef {
    pub name: String,
    pub bounds: Bounds,
}

#[derive(Clone, Debug)]
pub struct FieldDef {
    pub name: String,
    pub ty: Ty,
    pub is_pub: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct VariantDef {
    pub name: String,
    pub fields: Vec<Ty>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum AdtKind {
    Struct(Vec<FieldDef>),
    Enum(Vec<VariantDef>),
}

#[derive(Clone, Debug)]
pub struct AdtDef {
    pub name: String,
    pub module: ModId,
    pub generics: Vec<GenericDef>,
    pub kind: AdtKind,
    pub is_pub: bool,
    pub span: Span,
    /// A struct declared in an `extern "C"` block: C's layout, usable by foreign functions.
    pub c_layout: bool,
    /// A C struct declared without fields: known only by name, used behind a `Ptr`.
    pub opaque: bool,
}

impl AdtDef {
    pub fn is_enum(&self) -> bool {
        matches!(self.kind, AdtKind::Enum(_))
    }
    pub fn fields(&self) -> &[FieldDef] {
        match &self.kind {
            AdtKind::Struct(f) => f,
            AdtKind::Enum(_) => &[],
        }
    }
    pub fn variants(&self) -> &[VariantDef] {
        match &self.kind {
            AdtKind::Enum(v) => v,
            AdtKind::Struct(_) => &[],
        }
    }
}

#[derive(Clone, Debug)]
pub struct ParamDef {
    pub name: String,
    pub mode: ParamMode,
    pub ty: Ty,
    pub span: Span,
}

/// Where a function's body lives in the AST.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeclRef {
    pub module: ModId,
    pub item: usize,
    /// For methods: the index in the impl block; for extern functions: the index in the block.
    pub sub: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuiltinTy {
    Int,
    Float,
    Prim(Prim),
    Bool,
    Str,
    List,
    Map,
    Set,
    Ptr,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FnKind {
    User(DeclRef),
    Builtin(super::builtins::Builtin),
    /// A foreign function called through the C ABI; the string is its C symbol.
    Extern(DeclRef, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Adt(AdtId),
    Builtin(BuiltinTy),
}

#[derive(Clone, Debug)]
pub struct FnDef {
    /// Bare name (`norm`).
    pub ident: String,
    /// Qualified display name (`Point.norm`, `geometry.area`).
    pub name: String,
    pub module: ModId,
    pub owner: Option<Owner>,
    /// Generic parameters: those of the impl block first, then the function's own.
    pub generics: Vec<GenericDef>,
    pub impl_generics: usize,
    pub params: Vec<ParamDef>,
    pub self_mode: Option<ParamMode>,
    pub ret: Ty,
    /// Declared effects, e.g. `["console", "fs.read"]`.
    pub effects: Vec<String>,
    pub is_pub: bool,
    pub span: Span,
    pub kind: FnKind,
    /// A `test` item: run by `sigra test`, never called by name.
    pub is_test: bool,
}

impl FnDef {
    pub fn is_user(&self) -> bool {
        matches!(self.kind, FnKind::User(_))
    }
    pub fn self_ty(&self) -> Option<Ty> {
        match (self.self_mode, self.owner) {
            (Some(_), Some(Owner::Adt(id))) => Some(Ty::Adt(id, (0..self.impl_generics as u32).map(Ty::Param).collect())),
            (Some(_), Some(Owner::Builtin(b))) => Some(match b {
                BuiltinTy::Int => Ty::Int,
                BuiltinTy::Float => Ty::Float,
                BuiltinTy::Prim(p) => Ty::Prim(p),
                BuiltinTy::Bool => Ty::Bool,
                BuiltinTy::Str => Ty::Str,
                BuiltinTy::List => Ty::list(Ty::Param(0)),
                BuiltinTy::Map => Ty::map(Ty::Param(0), Ty::Param(1)),
                BuiltinTy::Set => Ty::set(Ty::Param(0)),
                BuiltinTy::Ptr => Ty::ptr(Ty::Param(0)),
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConstValue {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
}

#[derive(Clone, Debug)]
pub struct ConstDef {
    pub name: String,
    pub module: ModId,
    pub ty: Ty,
    pub value: Option<ConstValue>,
    pub is_pub: bool,
    pub span: Span,
    pub item: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemRef {
    Fn(FnId),
    Adt(AdtId),
    Const(ConstId),
    Module(ModId),
}

pub struct ModuleInfo {
    pub name: String,
    pub path: String,
    pub file: FileId,
    pub ast: ast::Module,
    pub items: HashMap<String, ItemRef>,
    pub is_prelude: bool,
    /// A module of the standard library (`import std.time`), compiled into the compiler.
    pub is_std: bool,
}

impl ModuleInfo {
    /// Library code (the prelude and the standard library) rather than the user's program: the
    /// tools do not report on it.
    pub fn is_library(&self) -> bool {
        self.is_prelude || self.is_std
    }
}

/// A local binding inside a function body.
#[derive(Clone, Debug)]
pub struct LocalDef {
    pub name: String,
    pub ty: Ty,
    pub kind: LocalKind,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalKind {
    Let,
    Var,
    Param(ParamMode),
    SelfParam(ParamMode),
    /// Bound by a pattern in `match`, `if let` or `while let`.
    Pattern,
    /// The variable of a `for` loop.
    ForVar,
    /// `result` inside an `ensures` clause.
    Result,
}

/// What a name, path, call or pattern refers to.
#[derive(Clone, Debug, PartialEq)]
pub enum Res {
    Local(LocalId),
    Const(ConstId),
    /// A call of a free function or an associated function (`Point.new`).
    Fn { id: FnId, targs: Vec<Ty> },
    /// A method call on a value; the receiver is `self`.
    Method { id: FnId, targs: Vec<Ty> },
    /// An enum variant (constructor call, unit value or pattern).
    Variant { adt: AdtId, variant: u32, targs: Vec<Ty> },
    /// A struct literal.
    Struct { adt: AdtId, targs: Vec<Ty> },
    /// A field access on a struct value.
    Field(u32),
    /// A function named as a value where C expects a function pointer: a callback.
    FnRef(FnId),
    /// A call through a C function pointer (`extern "C" fn(...)`); the callee is an expression.
    PtrCall,
    /// A call through a Sigra function value (`fn(...)`); the callee is an expression.
    ValueCall,
    /// A path prefix that names a module or a type (no value).
    Path,
}

/// Everything type checking learned about one function body.
#[derive(Default, Clone)]
pub struct Body {
    pub locals: Vec<LocalDef>,
    pub expr_ty: HashMap<NodeId, Ty>,
    pub res: HashMap<NodeId, Res>,
    /// Binding sites (parameters, `let`, `for`, pattern bindings) to their local.
    pub binding: HashMap<NodeId, LocalId>,
    /// Parameters in order (`self` first when present).
    pub params: Vec<LocalId>,
    /// The local bound to `result` in `ensures` clauses, if any.
    pub result_local: Option<LocalId>,
    /// Effects this body actually uses directly (calls to effectful functions).
    pub used_effects: Vec<String>,
    /// Functions called directly from this body.
    pub calls: Vec<FnId>,
    /// Every call in this body with its location, in source order (for code intelligence).
    pub call_sites: Vec<(FnId, Span)>,
    /// Set by the ownership checker: match/if-let/while-let nodes (keyed by the scrutinee
    /// expression id) that take their scrutinee apart.
    pub consuming: std::collections::HashSet<NodeId>,
    /// Set by the ownership checker: locals that have fields moved out of them (they need one
    /// drop flag per field).
    pub partial: std::collections::HashSet<LocalId>,
}

impl Body {
    pub fn ty(&self, id: NodeId) -> &Ty {
        self.expr_ty.get(&id).unwrap_or(&Ty::Error)
    }
}

pub struct Program {
    pub sources: SourceMap,
    pub modules: Vec<ModuleInfo>,
    pub adts: Vec<AdtDef>,
    pub fns: Vec<FnDef>,
    pub consts: Vec<ConstDef>,
    pub methods: HashMap<(AdtId, String), FnId>,
    pub builtin_methods: HashMap<(BuiltinTy, String), FnId>,
    pub builtin_fns: HashMap<String, FnId>,
    pub prelude: ModId,
    pub entry: ModId,
    pub option: AdtId,
    pub result: AdtId,
    pub main: Option<FnId>,
    pub bodies: HashMap<FnId, Body>,
}

impl Program {
    pub fn adt(&self, id: AdtId) -> &AdtDef {
        &self.adts[id as usize]
    }
    pub fn func(&self, id: FnId) -> &FnDef {
        &self.fns[id as usize]
    }
    pub fn module(&self, id: ModId) -> &ModuleInfo {
        &self.modules[id as usize]
    }

    /// Find the AST of a user or extern function.
    pub fn fn_decl(&self, id: FnId) -> Option<&ast::FnDecl> {
        let r = match &self.func(id).kind {
            FnKind::User(r) | FnKind::Extern(r, _) => *r,
            FnKind::Builtin(_) => return None,
        };
        let item = &self.module(r.module).ast.items[r.item];
        match (&item.kind, r.sub) {
            (ast::ItemKind::Fn(f), None) | (ast::ItemKind::Test(f), None) => Some(f),
            (ast::ItemKind::Impl(im), Some(i)) => im.methods.get(i),
            (ast::ItemKind::Extern(ex), Some(i)) => ex.fns.get(i),
            _ => None,
        }
    }

    /// Is a value of this type copied (rather than moved) when used by value?
    /// `generics` gives the bounds of `Param` types in the current context.
    pub fn is_copy(&self, ty: &Ty, generics: &[GenericDef]) -> bool {
        self.is_copy_rec(ty, generics, &mut Vec::new())
    }

    fn is_copy_rec(&self, ty: &Ty, generics: &[GenericDef], seen: &mut Vec<(AdtId, Vec<Ty>)>) -> bool {
        match ty {
            Ty::Int | Ty::Float | Ty::Prim(_) | Ty::Bool | Ty::Unit | Ty::Never | Ty::Error | Ty::Ptr(_) | Ty::CFn(..) | Ty::Fn(..) => true,
            Ty::Str | Ty::List(_) | Ty::Map(..) | Ty::Set(_) | Ty::Var(_) => false,
            Ty::Param(i) => generics.get(*i as usize).map_or(false, |g| g.bounds.contains(Bounds::COPY)),
            Ty::Adt(id, args) => {
                let key = (*id, args.clone());
                if seen.contains(&key) {
                    // A recursive type is stored behind pointers, so it is never Copy.
                    return false;
                }
                seen.push(key);
                let adt = self.adt(*id);
                let ok = match &adt.kind {
                    AdtKind::Struct(fields) => fields.iter().all(|f| self.is_copy_rec(&f.ty.subst(args), generics, seen)),
                    AdtKind::Enum(vs) => vs.iter().all(|v| v.fields.iter().all(|f| self.is_copy_rec(&f.subst(args), generics, seen))),
                };
                seen.pop();
                ok
            }
        }
    }

    /// Does a type satisfy a bound? (`Param` types consult `generics`.)
    pub fn satisfies(&self, ty: &Ty, bound: Bounds, generics: &[GenericDef]) -> bool {
        if let Ty::Param(i) = ty {
            return generics.get(*i as usize).map_or(false, |g| g.bounds.contains(bound));
        }
        if matches!(ty, Ty::Error | Ty::Never) {
            return true;
        }
        if bound.contains(Bounds::COPY) && !self.is_copy(ty, generics) {
            return false;
        }
        if bound.contains(Bounds::ORD) && !matches!(ty, Ty::Int | Ty::Float | Ty::Prim(_) | Ty::Str | Ty::Bool) {
            return false;
        }
        // Clone, Eq and Show hold for every type in Sigra 0.3, provided type arguments do.
        let needs_args = Bounds(bound.0 & (Bounds::CLONE.0 | Bounds::EQ.0 | Bounds::SHOW.0));
        if needs_args.0 != 0 {
            match ty {
                Ty::List(t) | Ty::Set(t) => return self.satisfies(t, needs_args, generics),
                Ty::Map(k, v) => return self.satisfies(k, needs_args, generics) && self.satisfies(v, needs_args, generics),
                Ty::Adt(_, args) => return args.iter().all(|a| self.satisfies(a, needs_args, generics)),
                _ => {}
            }
        }
        true
    }

    pub fn display(&self, ty: &Ty, generics: &[GenericDef]) -> String {
        match ty {
            Ty::Int => "Int".into(),
            Ty::Float => "Float".into(),
            Ty::Prim(p) => p.name().into(),
            Ty::Bool => "Bool".into(),
            Ty::Str => "String".into(),
            Ty::Unit => "()".into(),
            Ty::Never => "Never".into(),
            Ty::List(t) => format!("List<{}>", self.display(t, generics)),
            Ty::Map(k, v) => format!("Map<{}, {}>", self.display(k, generics), self.display(v, generics)),
            Ty::Set(t) => format!("Set<{}>", self.display(t, generics)),
            Ty::Ptr(t) => format!("Ptr<{}>", self.display(t, generics)),
            Ty::CFn(ps, r) => {
                let ps: Vec<String> = ps.iter().map(|p| self.display(p, generics)).collect();
                match **r {
                    Ty::Unit => format!("extern \"C\" fn({})", ps.join(", ")),
                    _ => format!("extern \"C\" fn({}) -> {}", ps.join(", "), self.display(r, generics)),
                }
            }
            Ty::Fn(ps, r) => {
                let ps: Vec<String> = ps.iter().map(|p| self.display(p, generics)).collect();
                match **r {
                    Ty::Unit => format!("fn({})", ps.join(", ")),
                    _ => format!("fn({}) -> {}", ps.join(", "), self.display(r, generics)),
                }
            }
            Ty::Adt(id, args) => {
                let adt = self.adt(*id);
                if args.is_empty() {
                    adt.name.clone()
                } else {
                    format!("{}<{}>", adt.name, args.iter().map(|a| self.display(a, generics)).collect::<Vec<_>>().join(", "))
                }
            }
            Ty::Param(i) => generics.get(*i as usize).map(|g| g.name.clone()).unwrap_or_else(|| format!("T{}", i)),
            Ty::Var(_) => "_".into(),
            Ty::Error => "{error}".into(),
        }
    }

    /// Rendered signature, e.g. `fn area(s: Shape) -> Float uses console`.
    pub fn signature(&self, id: FnId) -> String {
        let f = self.func(id);
        let g = &f.generics;
        let mut s = format!("fn {}", f.ident);
        let own: Vec<&GenericDef> = g[f.impl_generics..].iter().collect();
        if !own.is_empty() {
            let parts: Vec<String> = own
                .iter()
                .map(|gd| {
                    let b = gd.bounds.names();
                    if b.is_empty() {
                        gd.name.clone()
                    } else {
                        format!("{}: {}", gd.name, b.join(" + "))
                    }
                })
                .collect();
            s.push_str(&format!("<{}>", parts.join(", ")));
        }
        let mut ps = Vec::new();
        if let Some(m) = f.self_mode {
            ps.push(format!("{}self", mode_prefix(m)));
        }
        for p in &f.params {
            ps.push(format!("{}{}: {}", mode_prefix(p.mode), p.name, self.display(&p.ty, g)));
        }
        s.push_str(&format!("({})", ps.join(", ")));
        if f.ret != Ty::Unit {
            s.push_str(&format!(" -> {}", self.display(&f.ret, g)));
        }
        if !f.effects.is_empty() {
            s.push_str(&format!(" uses {}", f.effects.join(", ")));
        }
        s
    }
}

pub fn mode_prefix(m: ParamMode) -> &'static str {
    match m {
        ParamMode::Borrow => "",
        ParamMode::Mut => "mut ",
        ParamMode::Own => "own ",
    }
}

/// Effect names known to Sigra 0.3. Names form a hierarchy: `fs` covers `fs.read`.
pub const KNOWN_EFFECTS: &[&str] = &[
    "console", "clock", "env", "random", "process", "fs", "fs.read", "fs.write", "fs.delete", "net", "net.connect", "net.listen",
    "model",
];

/// Does the declared effect `declared` cover the required effect `required`?
pub fn effect_covers(declared: &str, required: &str) -> bool {
    required == declared || (required.len() > declared.len() && required.starts_with(declared) && required.as_bytes()[declared.len()] == b'.')
}

pub fn effects_cover(declared: &[String], required: &str) -> bool {
    declared.iter().any(|d| effect_covers(d, required))
}
