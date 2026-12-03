// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The abstract syntax tree produced by the parser.
//!
//! Every expression, pattern and binding carries a `NodeId`. The semantic stages record what they
//! learn (types, name resolutions, binding modes) in side tables keyed by these ids, so the tree
//! itself stays a faithful picture of the source.

use crate::diag::Span;
use crate::frontend::lexer::FSpec;

pub type NodeId = u32;

#[derive(Clone, Debug)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug, Default)]
pub struct Module {
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: ItemKind,
    pub is_pub: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ItemKind {
    Fn(FnDecl),
    /// `test "name" { ... }`: a function without parameters that `sigra test` runs. The
    /// `FnDecl` has a generated name (`test#N`) that cannot clash with any user name, and its
    /// `test` field holds the written name.
    Test(FnDecl),
    Struct(StructDecl),
    Enum(EnumDecl),
    Impl(ImplDecl),
    Import(ImportDecl),
    Const(ConstDecl),
    Extern(ExternBlock),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ParamMode {
    /// Read-only borrow (the default).
    Borrow,
    /// Exclusive mutable borrow: `mut x: T`, passed as `mut place`.
    Mut,
    /// Ownership transfer: `own x: T`.
    Own,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub id: NodeId,
    pub mode: ParamMode,
    pub name: Ident,
    /// `None` for `self`.
    pub ty: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct GenericParam {
    pub name: Ident,
    pub bounds: Vec<Ident>,
}

#[derive(Clone, Debug)]
pub struct EffectRef {
    pub path: Vec<Ident>,
    pub span: Span,
}

impl EffectRef {
    pub fn name(&self) -> String {
        self.path.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(".")
    }
}

#[derive(Clone, Debug)]
pub struct FnDecl {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub effects: Vec<EffectRef>,
    /// `requires` clauses: conditions on the arguments, checked when the function is entered.
    pub requires: Vec<Expr>,
    /// `ensures` clauses: conditions on `result` (and borrowed parameters), checked on return.
    pub ensures: Vec<Expr>,
    /// `None` for foreign functions declared in an `extern` block.
    pub body: Option<Block>,
    pub is_pub: bool,
    /// The signature, from `fn` to the end of the effects clause.
    pub span: Span,
    /// Set for `test` items.
    pub test: Option<TestMeta>,
}

/// What a `test` item says about itself.
#[derive(Clone, Debug)]
pub struct TestMeta {
    /// The name written after `test`.
    pub name: String,
    pub name_span: Span,
    /// `panics "text"`: the test passes only if it panics with a message containing the text.
    pub panics: Option<String>,
}

#[derive(Clone, Debug)]
pub struct StructDecl {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub fields: Vec<FieldDecl>,
    /// Declared inside an `extern "C"` block: laid out as C lays it out, and usable in foreign
    /// function signatures.
    pub c_layout: bool,
    /// `struct Name` with no fields in an `extern "C"` block: a C type known only by name, used
    /// behind a `Ptr`.
    pub opaque: bool,
}

#[derive(Clone, Debug)]
pub struct FieldDecl {
    pub name: Ident,
    pub ty: TypeExpr,
    pub is_pub: bool,
}

#[derive(Clone, Debug)]
pub struct EnumDecl {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub variants: Vec<VariantDecl>,
}

#[derive(Clone, Debug)]
pub struct VariantDecl {
    pub name: Ident,
    pub fields: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct ImplDecl {
    pub generics: Vec<GenericParam>,
    pub target: TypeExpr,
    pub methods: Vec<FnDecl>,
}

#[derive(Clone, Debug)]
pub struct ImportDecl {
    pub path: Vec<Ident>,
    pub alias: Option<Ident>,
}

impl ImportDecl {
    pub fn local_name(&self) -> &Ident {
        self.alias.as_ref().unwrap_or_else(|| self.path.last().unwrap())
    }
}

#[derive(Clone, Debug)]
pub struct ConstDecl {
    pub name: Ident,
    pub ty: Option<TypeExpr>,
    pub value: Expr,
}

/// `extern "C" { fn ...  fn ... }`: functions implemented in another language and called
/// through the C ABI. The declarations are a trust boundary: the compiler checks every call
/// against them but cannot check the foreign code.
#[derive(Clone, Debug)]
pub struct ExternBlock {
    pub abi: String,
    pub abi_span: Span,
    pub fns: Vec<FnDecl>,
}

#[derive(Clone, Debug)]
pub enum TypeExpr {
    Path { path: Vec<Ident>, args: Vec<TypeExpr>, span: Span },
    Unit(Span),
    /// `extern "C" fn(A, B) -> R`: a C function pointer (Sigra Bridge callbacks).
    CFn { params: Vec<TypeExpr>, ret: Option<Box<TypeExpr>>, span: Span },
    /// `fn(A, B) -> R`: a Sigra function value.
    Fn { params: Vec<TypeExpr>, ret: Option<Box<TypeExpr>>, span: Span },
}

impl TypeExpr {
    pub fn span(&self) -> Span {
        match self {
            TypeExpr::Path { span, .. } | TypeExpr::Unit(span) | TypeExpr::CFn { span, .. } | TypeExpr::Fn { span, .. } => *span,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    Let { id: NodeId, name: Ident, mutable: bool, ty: Option<TypeExpr>, init: Expr },
    Assign { target: Expr, op: Option<BinOp>, value: Expr },
    Expr(Expr),
    Return(Option<Expr>),
    Break,
    Continue,
    While { cond: Expr, body: Block },
    WhileLet { pat: Pattern, scrut: Expr, body: Block },
    For { id: NodeId, var: Ident, iter: ForIter, body: Block },
}

#[derive(Clone, Debug)]
pub enum ForIter {
    Range { start: Expr, end: Expr, inclusive: bool },
    Each(Expr),
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub id: NodeId,
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(i128),
    Float(f64),
    Bool(bool),
    Str(String),
    FStr(Vec<FStrPart>),
    Unit,
    Name(Ident),
    SelfValue,
    /// `Self` used in expression position (`Self.new()`, `Self { .. }`).
    SelfType,
    Field { base: Box<Expr>, name: Ident },
    Call { callee: Box<Expr>, args: Vec<Arg> },
    MethodCall { receiver: Box<Expr>, method: Ident, args: Vec<Arg> },
    Index { base: Box<Expr>, index: Box<Expr> },
    Unary { op: UnOp, expr: Box<Expr> },
    Binary { op: BinOp, lhs: Box<Expr>, rhs: Box<Expr> },
    /// `path { field: value, ... }`; `path` is a name or a `module.Name` / `Self` chain.
    StructLit { path: Box<Expr>, fields: Vec<FieldInit> },
    List(Vec<Expr>),
    If { cond: Box<Expr>, then: Block, els: Option<Box<Expr>> },
    IfLet { pat: Pattern, scrut: Box<Expr>, then: Block, els: Option<Box<Expr>> },
    Match { scrut: Box<Expr>, arms: Vec<Arm> },
    Block(Block),
    Try(Box<Expr>),
    /// `unsafe [uses effects] { ... }`: code the compiler cannot check, which states its effects.
    Unsafe { effects: Vec<EffectRef>, block: Block },
}

#[derive(Clone, Debug)]
pub enum FStrPart {
    Lit(String),
    Expr(Box<Expr>, FSpec),
}

#[derive(Clone, Debug)]
pub struct FieldInit {
    pub name: Ident,
    pub value: Expr,
}

#[derive(Clone, Debug)]
pub struct Arg {
    pub is_mut: bool,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Arm {
    pub pat: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "&&",
            BinOp::Or => "||",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
        }
    }
    pub fn is_comparison(self) -> bool {
        matches!(self, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
    }
}

#[derive(Clone, Debug)]
pub struct Pattern {
    pub id: NodeId,
    pub kind: PatKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum PatKind {
    Wild,
    Bind(Ident),
    Int(i128),
    Str(String),
    Bool(bool),
    /// `Some(x)`, `None`, `.Circle(r)` (`dot`), `Shape.Circle(r)`, `geo.Shape.Empty`.
    /// `args` is `None` when no parentheses were written.
    Variant { path: Vec<Ident>, dot: bool, args: Option<Vec<Pattern>> },
}

/// Is `e` a syntactic place: a variable, `self`, a field or an index of a place?
pub fn is_place(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Name(_) | ExprKind::SelfValue => true,
        ExprKind::Field { base, .. } => is_place(base),
        ExprKind::Index { base, .. } => is_place(base),
        _ => false,
    }
}
