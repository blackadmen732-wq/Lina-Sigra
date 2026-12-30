// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! LLVM backend: Sigra IR to textual LLVM IR.
//!
//! Layout: `Int` is i64, `Float` double, `Bool` i1, `()` i8; the sized numbers are i8, i16, i32
//! and i64 (signedness lives in the operations, not the type) and `Float32` is float. `String` and `List<T>` are
//! `{ ptr, i64 len, i64 cap }` (a `cap` of 0 marks static string data that is never freed).
//! Structs are LLVM structs; enums are `{ i32 tag, [N x i64] payload }` with one payload
//! struct type per variant. Fields of recursive types are stored behind heap pointers.
//!
//! Every local lives in an `alloca` in the entry block; LLVM's mem2reg/SROA turn them into
//! registers. Calls into the C runtime pass only pointers and scalars, so no C ABI lowering of
//! aggregates is needed. Integer overflow, division by zero, out-of-range shifts and list bounds
//! are checked inline and branch to a no-return panic call.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use crate::frontend::lexer::FSpec;
use crate::ir::*;
use crate::semantic::builtins::Builtin;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Glue {
    Drop,
    Clone,
    Eq,
    Cmp,
    Show,
    /// A 64-bit hash, consistent with `Eq` (for map keys).
    Hash,
}

pub struct Emitter<'a> {
    p: &'a IrProgram,
    globals: String,
    funcs: String,
    strings: HashMap<String, String>,
    glue_todo: Vec<(Glue, TyId)>,
    glue_done: HashSet<(Glue, TyId)>,
    /// Declarations of intrinsics and runtime functions used by this program beyond the fixed set.
    decls: BTreeSet<String>,
    /// Sigra functions handed to C as callbacks: each gets a C entry point.
    thunks: BTreeSet<FuncId>,
    /// element types whose `sort_by` adapter has been emitted
    sort_thunks: HashSet<TyId>,
    /// (element, result) pairs whose `map` adapter, or `filter` adapter (result `TyId::MAX`), has been emitted
    map_thunks: HashSet<(TyId, TyId)>,
    /// Constant arrays made so far (list literals).
    arrays: usize,
    /// Record which functions run (`emit_coverage`).
    coverage: bool,
}

/// How one parameter of a foreign function crosses the C ABI.
#[derive(Clone)]
enum CParam {
    /// A number or `Bool`, by value (its LLVM type with ABI attributes).
    Scalar(String),
    /// A `String`, as a NUL-terminated copy.
    Text,
    /// A `List` of numbers: its elements and their number.
    Slice,
    /// A C struct by value in registers: one value per eightbyte.
    Regs(Vec<String>),
    /// A C struct by value in memory.
    Byval(TyId),
    /// A C struct of at most 8 bytes on the stack because no general register is left, passed
    /// as an integer of its size (as clang does; the bytes land in the same stack slot).
    Stacked(String),
    /// A `mut` C struct: a pointer to it.
    Pointer,
    /// An `Option<extern "C" fn(...)>`: the function pointer, or null for `None`.
    OptFn,
}

/// How a foreign function's result comes back.
#[derive(Clone)]
enum CRet {
    Void,
    Scalar(String),
    /// A C string, copied into a `String` (null panics).
    Text,
    /// A C string as an `Option<String>` (null is `None`).
    OptText,
    /// A function pointer as an `Option<extern "C" fn(...)>` (null is `None`).
    OptFn,
    /// A C struct in registers.
    Regs(Vec<String>),
    /// A C struct written through a hidden pointer.
    Sret(TyId),
}

impl CRet {
    fn lty(&self) -> String {
        match self {
            CRet::Void | CRet::Sret(_) => "void".into(),
            CRet::Scalar(t) => t.clone(),
            CRet::Text | CRet::OptText | CRet::OptFn => "ptr".into(),
            CRet::Regs(tys) if tys.len() == 1 => tys[0].clone(),
            CRet::Regs(tys) => format!("{{ {} }}", tys.join(", ")),
        }
    }
}

struct CSig {
    ret: CRet,
    params: Vec<CParam>,
}

/// An integer type as the backend sees it.
#[derive(Clone, Copy)]
struct IntInfo {
    bits: u32,
    signed: bool,
    /// The runtime's number for the type: 0 for `Int`, otherwise `Prim::kind_code`.
    code: i32,
    name: &'static str,
}

impl IntInfo {
    fn lty(self) -> String {
        format!("i{}", self.bits)
    }
    fn range(self) -> (i128, i128) {
        if self.signed {
            (-(1i128 << (self.bits - 1)), (1i128 << (self.bits - 1)) - 1)
        } else {
            (0, (1i128 << self.bits) - 1)
        }
    }
    /// A value of this type written as an LLVM constant (the two's-complement bit pattern of
    /// `v`, read as a signed number, which is how LLVM prints constants).
    fn constant(self, v: i64) -> String {
        if self.bits >= 64 {
            return v.to_string();
        }
        let m = (v as i128) & ((1i128 << self.bits) - 1);
        let s = if m >= 1i128 << (self.bits - 1) { m - (1i128 << self.bits) } else { m };
        s.to_string()
    }
    /// The overflow message for an operator: `Int` keeps its historic wording.
    fn overflow(self, what: &str) -> String {
        if self.code == 0 {
            format!("integer overflow in {}", what)
        } else {
            format!("integer overflow in {} ({})", what, self.name)
        }
    }
}

fn float_lty(bits: u32) -> &'static str {
    if bits == 32 {
        "float"
    } else {
        "double"
    }
}

/// An LLVM float constant. A `float` constant must be written as the double with the same value,
/// so the value is first rounded to single precision.
fn float_const(v: f64, bits: u32) -> String {
    let v = if bits == 32 { v as f32 as f64 } else { v };
    format!("0x{:016X}", v.to_bits())
}

fn llvm_str_bytes(s: &[u8]) -> String {
    let mut out = String::new();
    for &b in s {
        if (0x20..0x7f).contains(&b) && b != b'"' && b != b'\\' {
            out.push(b as char);
        } else {
            let _ = write!(out, "\\{:02X}", b);
        }
    }
    out
}

/// Emit a complete LLVM module for the program.
pub fn emit(p: &IrProgram) -> String {
    emit_with(p, false)
}

/// The LLVM IR of a program whose functions record that they ran: each marks its byte in a map
/// at entry, and the runtime writes the map, one byte per function of `p.funcs`, to the file
/// named by `SIGRA_COVERAGE` when the program exits (also after a panic). For fault localization
/// (`sigra repair`).
pub fn emit_coverage(p: &IrProgram) -> String {
    emit_with(p, true)
}

fn emit_with(p: &IrProgram, coverage: bool) -> String {
    let mut e = Emitter { p, globals: String::new(), funcs: String::new(), strings: HashMap::new(), glue_todo: Vec::new(), glue_done: HashSet::new(), decls: BTreeSet::new(), thunks: BTreeSet::new(), sort_thunks: HashSet::new(), map_thunks: HashSet::new(), arrays: 0, coverage };
    if coverage {
        let _ = writeln!(e.globals, "@sg_cov = internal global [{} x i8] zeroinitializer", p.funcs.len().max(1));
        e.decls.insert("declare void @sg_cov_init(ptr, i64)".into());
    }
    for i in 0..p.funcs.len() {
        e.function(i as FuncId);
    }
    for id in e.thunks.clone() {
        e.callback_thunk(id);
    }
    if p.tests.is_empty() {
        e.main_wrapper();
    } else {
        e.test_dispatcher();
    }
    while let Some((g, t)) = e.glue_todo.pop() {
        e.glue(g, t);
    }
    let mut out = String::new();
    let _ = writeln!(out, "; generated by the Lina Sigra compiler {}", env!("CARGO_PKG_VERSION"));
    out.push_str("%Str = type { ptr, i64, i64 }\n%List = type { ptr, i64, i64 }\n%Map = type { ptr, i64, i64, i64, ptr, i64 }\n");
    for (i, t) in p.types.iter().enumerate() {
        match &t.kind {
            TyKind::Struct(fs) => {
                let parts: Vec<String> = fs.iter().enumerate().map(|(j, (_, ft))| if t.boxed.first().map_or(false, |b| b[j]) { "ptr".to_string() } else { e.lty(*ft) }).collect();
                let _ = writeln!(out, "%T{} = type {{ {} }}", i, parts.join(", "));
            }
            TyKind::Enum(vs) => {
                let words = e.payload_words(i as TyId);
                let _ = writeln!(out, "%T{} = type {{ i32, [{} x i64] }}", i, words);
                for (v, (_, fs)) in vs.iter().enumerate() {
                    let parts: Vec<String> = fs.iter().enumerate().map(|(j, ft)| if t.boxed[v][j] { "ptr".to_string() } else { e.lty(*ft) }).collect();
                    let _ = writeln!(out, "%T{}.v{} = type {{ {} }}", i, v, parts.join(", "));
                }
            }
            _ => {}
        }
    }
    out.push_str(RUNTIME_DECLS);
    for d in &e.decls {
        let _ = writeln!(out, "{}", d);
    }
    for x in &p.externs {
        // the C library functions the runtime already declares (`pow`, `sin`, ...) keep that
        // declaration: LLVM allows a function to be declared once
        let decl = e.c_declaration(x);
        if !RUNTIME_DECLS.contains(&format!("@{}(", x.symbol)) && !e.decls.iter().any(|d| d.contains(&format!("@{}(", x.symbol))) {
            let _ = writeln!(out, "{}", decl);
        }
    }
    out.push_str(&e.globals);
    out.push_str(&e.funcs);
    out
}

impl<'a> Emitter<'a> {
    fn ty(&self, t: TyId) -> &IrType {
        &self.p.types[t as usize]
    }

    fn lty(&self, t: TyId) -> String {
        match &self.ty(t).kind {
            TyKind::Int => "i64".into(),
            TyKind::Float => "double".into(),
            TyKind::Prim(p) if p.is_float() => "float".into(),
            TyKind::Prim(p) => format!("i{}", p.bits()),
            TyKind::Bool => "i1".into(),
            TyKind::Unit => "i8".into(),
            TyKind::Str => "%Str".into(),
            TyKind::List(_) => "%List".into(),
            TyKind::Map(..) | TyKind::Set(_) => "%Map".into(),
            TyKind::Ptr(_) | TyKind::CFn(..) | TyKind::Fn(..) => "ptr".into(),
            TyKind::Struct(_) | TyKind::Enum(_) => format!("%T{}", t),
        }
    }

    /// Parameter type as seen by C code: booleans and integers narrower than 32 bits are
    /// extended by the caller, as the C ABI expects.
    fn abi_ty(&self, t: TyId) -> String {
        match self.abi_ext(t) {
            Some(ext) => format!("{} {}", self.lty(t), ext),
            None => self.lty(t),
        }
    }

    /// The offsets of a struct's fields, as LLVM lays out `%T` (C's layout).
    fn field_offsets(&self, t: TyId) -> Vec<u64> {
        let TyKind::Struct(fs) = &self.ty(t).kind else { return Vec::new() };
        let mut off = 0u64;
        let mut out = Vec::new();
        for (_, ft) in fs {
            let (s, a) = self.size_align(*ft);
            off = off.div_ceil(a) * a;
            out.push(off);
            off += s;
        }
        out
    }

    /// The scalars of a C struct: (offset, size, is a float), nested structs flattened.
    fn c_scalars(&self, t: TyId, base: u64, out: &mut Vec<(u64, u64, bool)>) {
        match &self.ty(t).kind {
            TyKind::Struct(fs) => {
                for ((_, ft), off) in fs.iter().zip(self.field_offsets(t)) {
                    self.c_scalars(*ft, base + off, out);
                }
            }
            _ => out.push((base, self.size(t), self.float_bits(t).is_some())),
        }
    }

    /// How a C struct travels by value under the x86-64 System V ABI: the LLVM types of its one
    /// or two eightbytes in registers, or `None` when it goes through memory (more than 16 bytes).
    /// An eightbyte holding only floats goes in an SSE register, otherwise in a general one; the
    /// LLVM types are the ones clang picks, so that both sides agree on every byte.
    fn c_classify(&self, t: TyId) -> Option<Vec<String>> {
        let size = self.size(t);
        if size == 0 || size > 16 {
            return None;
        }
        let mut scalars = Vec::new();
        self.c_scalars(t, 0, &mut scalars);
        let mut out = Vec::new();
        for i in 0..size.div_ceil(8) {
            let (lo, hi) = (i * 8, i * 8 + 8);
            let inside: Vec<&(u64, u64, bool)> = scalars.iter().filter(|(o, _, _)| *o >= lo && *o < hi).collect();
            let bytes = (size - lo).min(8);
            if !inside.is_empty() && inside.iter().all(|(_, _, f)| *f) {
                out.push(
                    match (inside.len(), inside[0].1) {
                        (1, 8) => "double",
                        (1, _) => "float",
                        _ => "<2 x float>",
                    }
                    .to_string(),
                );
            } else {
                // an 8-, 16- or 32-bit integer at the start followed only by padding is passed
                // as that integer; otherwise as an integer as wide as the rest of the struct
                let first = scalars.iter().find(|(o, _, f)| *o == lo && !*f);
                let narrow = first.filter(|(_, sz, _)| *sz < 8 && !scalars.iter().any(|(o, _, _)| *o > lo && *o < hi));
                match narrow {
                    Some((_, sz, _)) => out.push(format!("i{}", sz * 8)),
                    None => out.push(format!("i{}", bytes * 8)),
                }
            }
        }
        Some(out)
    }

    /// How a foreign function's parameters and result cross the C ABI.
    fn c_sig(&self, x: &IrExtern) -> CSig {
        let (mut gpr, mut sse) = (0u32, 0u32);
        let ret = if x.ret == T_UNIT {
            CRet::Void
        } else {
            match &self.ty(x.ret).kind {
                TyKind::Str => CRet::Text,
                TyKind::Enum(vs) if matches!(self.ty(vs[0].1[0]).kind, TyKind::CFn(..)) => CRet::OptFn,
                TyKind::Enum(_) => CRet::OptText,
                TyKind::Struct(_) => match self.c_classify(x.ret) {
                    Some(regs) => CRet::Regs(regs),
                    None => {
                        // the caller passes the result's address in a general register
                        gpr += 1;
                        CRet::Sret(x.ret)
                    }
                },
                _ => CRet::Scalar(self.abi_ret(x.ret)),
            }
        };
        let mut params = Vec::new();
        for (t, m) in x.params.iter().zip(x.muts.iter()) {
            let p = match &self.ty(*t).kind {
                TyKind::Str => {
                    gpr += 1;
                    CParam::Text
                }
                TyKind::List(_) => {
                    gpr += 2;
                    CParam::Slice
                }
                // the only enum a foreign function takes: `Option<extern "C" fn(...)>`
                TyKind::Enum(_) => {
                    gpr += 1;
                    CParam::OptFn
                }
                // a `mut` struct, number or pointer: the address of the variable
                _ if *m => {
                    gpr += 1;
                    CParam::Pointer
                }
                TyKind::Struct(_) => {
                    let regs = self.c_classify(*t).filter(|regs| {
                        // the whole struct goes in registers, or all of it in memory
                        let f = regs.iter().filter(|r| r.contains("float") || r.contains("double")).count() as u32;
                        let g = regs.len() as u32 - f;
                        let fits = gpr + g <= 6 && sse + f <= 8;
                        if fits {
                            gpr += g;
                            sse += f;
                        }
                        fits
                    });
                    match regs {
                        Some(regs) => CParam::Regs(regs),
                        None if gpr >= 6 && self.size(*t) <= 8 => CParam::Stacked(format!("i{}", self.size(*t) * 8)),
                        None => CParam::Byval(*t),
                    }
                }
                _ => {
                    if self.float_bits(*t).is_some() {
                        sse += 1;
                    } else {
                        gpr += 1;
                    }
                    CParam::Scalar(self.abi_ty(*t))
                }
            };
            params.push(p);
        }
        CSig { ret, params }
    }

    /// The LLVM declaration of a foreign function.
    fn c_declaration(&self, x: &IrExtern) -> String {
        let sig = self.c_sig(x);
        let mut ps: Vec<String> = Vec::new();
        if let CRet::Sret(t) = &sig.ret {
            ps.push(format!("ptr sret(%T{}) align {}", t, self.size_align(*t).1));
        }
        for p in &sig.params {
            match p {
                CParam::Scalar(t) => ps.push(t.clone()),
                CParam::Text | CParam::Pointer | CParam::OptFn => ps.push("ptr".into()),
                CParam::Slice => ps.extend(["ptr".to_string(), "i64".to_string()]),
                CParam::Regs(tys) => ps.extend(tys.iter().cloned()),
                CParam::Byval(t) => ps.push(format!("ptr byval(%T{}) align 8", t)),
                CParam::Stacked(t) => ps.push(t.clone()),
            }
        }
        format!("declare {} @{}({})", sig.ret.lty(), x.symbol, ps.join(", "))
    }

    /// Return type as seen by C code.
    fn abi_ret(&self, t: TyId) -> String {
        match self.abi_ext(t) {
            Some(ext) => format!("{} {}", ext, self.lty(t)),
            None => self.lty(t),
        }
    }

    fn abi_ext(&self, t: TyId) -> Option<&'static str> {
        match &self.ty(t).kind {
            TyKind::Bool => Some("zeroext"),
            TyKind::Prim(p) if !p.is_float() && p.bits() < 32 => Some(if p.is_signed() { "signext" } else { "zeroext" }),
            _ => None,
        }
    }

    /// The integer view of a type: `Int` and the sized integers.
    fn int_info(&self, t: TyId) -> Option<IntInfo> {
        match &self.ty(t).kind {
            TyKind::Int => Some(IntInfo { bits: 64, signed: true, code: 0, name: "Int" }),
            TyKind::Prim(p) if !p.is_float() => Some(IntInfo { bits: p.bits(), signed: p.is_signed(), code: p.kind_code(), name: p.name() }),
            _ => None,
        }
    }

    /// The width of a float type: 64 for `Float`, 32 for `Float32`.
    fn float_bits(&self, t: TyId) -> Option<u32> {
        match &self.ty(t).kind {
            TyKind::Float => Some(64),
            TyKind::Prim(p) if p.is_float() => Some(32),
            _ => None,
        }
    }

    /// Declare an intrinsic or runtime function outside the fixed set (once).
    fn declare(&mut self, d: String) {
        if !RUNTIME_DECLS.contains(d.as_str()) {
            self.decls.insert(d);
        }
    }

    fn size_align(&self, t: TyId) -> (u64, u64) {
        match &self.ty(t).kind {
            TyKind::Int | TyKind::Float => (8, 8),
            TyKind::Prim(p) => ((p.bits() / 8) as u64, (p.bits() / 8) as u64),
            TyKind::Bool | TyKind::Unit => (1, 1),
            TyKind::Str | TyKind::List(_) => (24, 8),
            TyKind::Map(..) | TyKind::Set(_) => (48, 8),
            TyKind::Ptr(_) | TyKind::CFn(..) | TyKind::Fn(..) => (8, 8),
            TyKind::Struct(fs) => {
                let boxed = self.ty(t).boxed.first().cloned().unwrap_or_default();
                self.struct_layout(fs.iter().enumerate().map(|(i, (_, ft))| if boxed.get(i).copied().unwrap_or(false) { (8, 8) } else { self.size_align(*ft) }))
            }
            TyKind::Enum(_) => (8 + 8 * self.payload_words(t), 8),
        }
    }

    fn struct_layout(&self, fields: impl Iterator<Item = (u64, u64)>) -> (u64, u64) {
        let mut off = 0u64;
        let mut align = 1u64;
        for (s, a) in fields {
            off = off.div_ceil(a) * a;
            off += s;
            align = align.max(a);
        }
        (off.div_ceil(align) * align, align)
    }

    fn payload_words(&self, t: TyId) -> u64 {
        let TyKind::Enum(vs) = &self.ty(t).kind else { return 0 };
        let boxed = &self.ty(t).boxed;
        let mut words = 0;
        for (v, (_, fs)) in vs.iter().enumerate() {
            let (s, _) = self.struct_layout(fs.iter().enumerate().map(|(j, ft)| if boxed.get(v).map_or(false, |b| b[j]) { (8, 8) } else { self.size_align(*ft) }));
            words = words.max(s.div_ceil(8));
        }
        words
    }

    fn size(&self, t: TyId) -> u64 {
        self.size_align(t).0
    }

    /// A private constant array of type `ty` (`[N x T]`) holding `values`, for list literals.
    fn const_array(&mut self, ty: &str, values: &str) -> String {
        self.decls.insert("declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)".into());
        let name = format!("@.a{}", self.arrays);
        self.arrays += 1;
        let _ = writeln!(self.globals, "{} = private unnamed_addr constant {} [{}]", name, ty, values);
        name
    }

    fn string_global(&mut self, s: &str) -> (String, usize) {
        if let Some(g) = self.strings.get(s) {
            return (g.clone(), s.len());
        }
        let name = format!("@.s{}", self.strings.len());
        let bytes = s.as_bytes();
        let _ = writeln!(self.globals, "{} = private unnamed_addr constant [{} x i8] c\"{}\\00\"", name, bytes.len() + 1, llvm_str_bytes(bytes));
        self.strings.insert(s.to_string(), name.clone());
        (name, s.len())
    }

    fn need(&mut self, g: Glue, t: TyId) -> String {
        if self.glue_done.insert((g, t)) {
            self.glue_todo.push((g, t));
        }
        let n = match g {
            Glue::Drop => "drop",
            Glue::Clone => "clone",
            Glue::Eq => "eq",
            Glue::Cmp => "cmp",
            Glue::Show => "show",
            Glue::Hash => "hash",
        };
        format!("@sg_{}_{}", n, t)
    }

    /// The key and value types of a map, or the element type of a set (no value).
    fn map_parts(&self, t: TyId) -> (TyId, Option<TyId>) {
        match &self.ty(t).kind {
            TyKind::Map(k, v) => (*k, Some(*v)),
            TyKind::Set(k) => (*k, None),
            _ => unreachable!("a map or set type"),
        }
    }

    /// Keys of these types are hashed and compared byte by byte by the runtime.
    fn plain_key(&self, t: TyId) -> bool {
        matches!(&self.ty(t).kind, TyKind::Int | TyKind::Bool | TyKind::Unit) || self.int_info(t).is_some()
    }

    /// The hash and equality functions for keys of type `k` (`null` for plain keys).
    fn key_fns(&mut self, k: TyId) -> (String, String) {
        if self.plain_key(k) {
            ("null".into(), "null".into())
        } else {
            (self.need(Glue::Hash, k), self.need(Glue::Eq, k))
        }
    }

    /// Drop glue for a type that needs it, otherwise `null`.
    fn drop_fn(&mut self, t: TyId) -> String {
        if self.ty(t).needs_drop {
            self.need(Glue::Drop, t)
        } else {
            "null".into()
        }
    }

    /// Clone glue for a type that needs it, otherwise `null` (a byte copy).
    fn clone_fn(&mut self, t: TyId) -> String {
        if self.ty(t).needs_drop {
            self.need(Glue::Clone, t)
        } else {
            "null".into()
        }
    }

    /// The size of a map's values (0 for a set).
    fn value_size(&self, v: Option<TyId>) -> u64 {
        v.map_or(0, |v| self.size(v).max(1))
    }

    fn function(&mut self, id: FuncId) {
        let f = &self.p.funcs[id as usize];
        let coverage = self.coverage;
        let n = self.p.funcs.len().max(1);
        let mut c = FnCx::new(self, f);
        c.prologue();
        if coverage {
            // this function ran
            c.entry.push(format!("  store i8 1, ptr getelementptr inbounds ([{} x i8], ptr @sg_cov, i64 0, i64 {})", n, id));
        }
        c.stmts(&f.body);
        if !c.terminated {
            let z = c.e.zero(f.ret);
            let rt = c.e.lty(f.ret);
            c.line(format!("ret {} {}", rt, z));
        }
        let text = c.finish();
        self.funcs.push_str(&text);
    }

    /// The `fn(T, T) -> Bool` type, for an element type `T` (`sort_by`'s argument).
    fn fn_type_of(&self, el: TyId) -> TyId {
        self.find_fn_type(&[el, el], |k| matches!(k, TyKind::Bool))
    }

    /// The interned function type with these parameters and a result of this kind (the lowering
    /// interned it for the argument of `sort_by`, `map` or `filter`).
    fn find_fn_type(&self, params: &[TyId], ret: impl Fn(&TyKind) -> bool) -> TyId {
        self.p.types.iter().position(|t| matches!(&t.kind, TyKind::Fn(ps, r) if ps.as_slice() == params && ret(&self.ty(*r).kind))).expect("the function type is interned") as TyId
    }

    /// How a Sigra function takes an element stored at `%name`: the value (Copy types) or the
    /// pointer. Returns the argument text.
    fn elem_arg(c: &mut FnCx, el: TyId, name: &str) -> String {
        if c.e.ty(el).needs_drop {
            format!("ptr {}", name)
        } else {
            let lt = c.e.lty(el);
            let x = c.tmp();
            c.line(format!("{} = load {}, ptr {}", x, lt, name));
            format!("{} {}", lt, x)
        }
    }

    /// `void adapter(ptr f, ptr a, ptr out)` for `map`: stores `f(*a)` at `out`.
    fn map_thunk(&mut self, el: TyId, out: TyId) -> String {
        let name = format!("@sg_mapfn_{}_{}", el, out);
        if !self.map_thunks.insert((el, out)) {
            return name;
        }
        let mut c = FnCx::bare(self);
        c.header = format!("define internal void {}(ptr %f, ptr %a, ptr %out) {{", name);
        let arg = Self::elem_arg(&mut c, el, "%a");
        let lt = c.e.lty(out);
        let r = c.tmp();
        c.line(format!("{} = call {} %f({})", r, lt, arg));
        c.line(format!("store {} {}, ptr %out", lt, r));
        c.line("ret void".to_string());
        let text = c.finish();
        self.funcs.push_str(&text);
        name
    }

    /// `i32 adapter(ptr f, ptr a)` for `filter`: 1 if `f(*a)` is true.
    fn keep_thunk(&mut self, el: TyId) -> String {
        let name = format!("@sg_keepfn_{}", el);
        if !self.map_thunks.insert((el, TyId::MAX)) {
            return name;
        }
        let mut c = FnCx::bare(self);
        c.header = format!("define internal i32 {}(ptr %f, ptr %a) {{", name);
        let arg = Self::elem_arg(&mut c, el, "%a");
        let (r, z) = (c.tmp(), c.tmp());
        c.line(format!("{} = call i1 %f({})", r, arg));
        c.line(format!("{} = zext i1 {} to i32", z, r));
        c.line(format!("ret i32 {}", z));
        let text = c.finish();
        self.funcs.push_str(&text);
        name
    }

    /// `i32 adapter(ptr f, ptr a, ptr b)`: calls the Sigra function `f` on two elements stored at
    /// `a` and `b`, passing them as a Sigra function takes them, and returns 1 if `f` said true.
    /// The runtime's merge sort calls it.
    fn sort_by_thunk(&mut self, el: TyId) -> String {
        let name = format!("@sg_sortby_{}", el);
        if !self.sort_thunks.insert(el) {
            return name;
        }
        let mut c = FnCx::bare(self);
        c.header = format!("define internal i32 {}(ptr %f, ptr %a, ptr %b) {{", name);
        let args = if c.e.ty(el).needs_drop {
            "ptr %a, ptr %b".to_string()
        } else {
            let lt = c.e.lty(el);
            let (x, y) = (c.tmp(), c.tmp());
            c.line(format!("{} = load {}, ptr %a", x, lt));
            c.line(format!("{} = load {}, ptr %b", y, lt));
            format!("{0} {1}, {0} {2}", lt, x, y)
        };
        let (r, z) = (c.tmp(), c.tmp());
        c.line(format!("{} = call i1 %f({})", r, args));
        c.line(format!("{} = zext i1 {} to i32", z, r));
        c.line(format!("ret i32 {}", z));
        let text = c.finish();
        self.funcs.push_str(&text);
        name
    }

    /// The C entry point of a Sigra function handed to C as a callback: a function with the
    /// C signature of its type that calls the Sigra function. Numbers, `Bool` and pointers pass
    /// straight through; C structs arrive and leave as clang passes them for the same prototype
    /// (in registers, in memory, or through a hidden result pointer) and are put back together.
    fn callback_thunk(&mut self, id: FuncId) {
        let f = &self.p.funcs[id as usize];
        let params: Vec<TyId> = f.params.iter().map(|(ix, _)| f.locals[*ix as usize].ty).collect();
        let x = IrExtern { symbol: String::new(), muts: vec![false; params.len()], params: params.clone(), ret: f.ret };
        let sig = self.c_sig(&x);
        let mut c = FnCx::bare(self);
        let mut ps: Vec<String> = Vec::new();
        if let CRet::Sret(t) = &sig.ret {
            ps.push(format!("ptr sret(%T{}) align {} %out", t, c.e.size_align(*t).1));
        }
        let mut args: Vec<String> = Vec::new();
        for (i, (p, t)) in sig.params.iter().zip(params.iter()).enumerate() {
            let lt = c.e.lty(*t);
            let v = match p {
                CParam::Scalar(at) => {
                    ps.push(format!("{} %p{}", at, i));
                    format!("%p{}", i)
                }
                CParam::Regs(tys) => {
                    // one value per eightbyte: write them into memory, read the struct back
                    let buf = c.alloca("[2 x i64]");
                    for (j, ty) in tys.iter().enumerate() {
                        ps.push(format!("{} %p{}.{}", ty, i, j));
                        let gp = c.tmp();
                        c.line(format!("{} = getelementptr i8, ptr {}, i64 {}", gp, buf, j * 8));
                        c.line(format!("store {} %p{}.{}, ptr {}", ty, i, j, gp));
                    }
                    let v = c.tmp();
                    c.line(format!("{} = load {}, ptr {}", v, lt, buf));
                    v
                }
                CParam::Byval(bt) => {
                    ps.push(format!("ptr byval(%T{}) align 8 %p{}", bt, i));
                    let v = c.tmp();
                    c.line(format!("{} = load {}, ptr %p{}", v, lt, i));
                    v
                }
                CParam::Stacked(ty) => {
                    ps.push(format!("{} %p{}", ty, i));
                    let buf = c.alloca("[2 x i64]");
                    c.line(format!("store {} %p{}, ptr {}", ty, i, buf));
                    let v = c.tmp();
                    c.line(format!("{} = load {}, ptr {}", v, lt, buf));
                    v
                }
                CParam::Text | CParam::Slice | CParam::Pointer | CParam::OptFn => unreachable!("a callback takes C data"),
            };
            if f.params[i].1.is_ref() {
                let slot = c.alloca(&lt);
                c.line(format!("store {} {}, ptr {}", lt, v, slot));
                args.push(format!("ptr {}", slot));
            } else {
                args.push(format!("{} {}", lt, v));
            }
        }
        let rt = c.e.lty(f.ret);
        let r = c.tmp();
        c.line(format!("{} = call {} @{}({})", r, rt, f.symbol, args.join(", ")));
        match &sig.ret {
            CRet::Void => c.line("ret void".into()),
            CRet::Scalar(_) => c.line(format!("ret {} {}", rt, r)),
            CRet::Regs(_) => {
                let buf = c.alloca("[2 x i64]");
                c.line(format!("store {} {}, ptr {}", rt, r, buf));
                let rl = sig.ret.lty();
                let v = c.tmp();
                c.line(format!("{} = load {}, ptr {}", v, rl, buf));
                c.line(format!("ret {} {}", rl, v));
            }
            CRet::Sret(_) => {
                c.line(format!("store {} {}, ptr %out", rt, r));
                c.line("ret void".into());
            }
            CRet::Text | CRet::OptText | CRet::OptFn => unreachable!("a callback returns C data"),
        }
        c.header = format!("define internal {} @{}.c({}) {{", sig.ret.lty(), f.symbol, ps.join(", "));
        let text = c.finish();
        self.funcs.push_str(&text);
    }

    fn zero(&self, t: TyId) -> String {
        match &self.ty(t).kind {
            TyKind::Int | TyKind::Unit => "0".into(),
            TyKind::Float => "0.0".into(),
            TyKind::Prim(p) if p.is_float() => "0.0".into(),
            TyKind::Prim(_) => "0".into(),
            TyKind::Bool => "false".into(),
            _ => "zeroinitializer".into(),
        }
    }

    /// The entry point of a test executable: run the test whose index is the first argument
    /// (exit status 0 when it returns; a panic exits with 101 as usual; 2 for a bad index).
    fn test_dispatcher(&mut self) {
        let mut s = String::new();
        let _ = writeln!(s, "\ndefine i32 @sigra_main() {{\nentry:");
        if self.coverage {
            let _ = writeln!(s, "  call void @sg_cov_init(ptr @sg_cov, i64 {})", self.p.funcs.len().max(1));
        }
        let _ = writeln!(s, "  %i = call i64 @sg_test_index()");
        let cases: Vec<String> = (0..self.p.tests.len()).map(|k| format!("i64 {}, label %t{}", k, k)).collect();
        let _ = writeln!(s, "  switch i64 %i, label %bad [ {} ]", cases.join(" "));
        for (k, f) in self.p.tests.iter().enumerate() {
            let f = &self.p.funcs[*f as usize];
            let rt = self.lty(f.ret);
            let _ = writeln!(s, "t{k}:\n  %r{k} = call {rt} @{sym}()\n  ret i32 0", k = k, rt = rt, sym = f.symbol);
        }
        let _ = writeln!(s, "bad:\n  ret i32 2\n}}");
        self.funcs.push_str(&s);
    }

    fn main_wrapper(&mut self) {
        let f = &self.p.funcs[self.p.main as usize];
        let rt = self.lty(f.ret);
        let mut s = String::new();
        let _ = writeln!(s, "\ndefine i32 @sigra_main() {{\nentry:");
        let _ = writeln!(s, "  %r = call {} @{}()", rt, f.symbol);
        let is_result = matches!(&self.ty(f.ret).kind, TyKind::Enum(vs) if vs.len() == 2 && vs[0].0 == "Ok" && vs[1].0 == "Err");
        if is_result {
            let TyKind::Enum(vs) = self.ty(f.ret).kind.clone() else { unreachable!() };
            let et = vs[1].1[0];
            let show = self.need(Glue::Show, et);
            let drop = self.need(Glue::Drop, f.ret);
            let (prefix, plen) = self.string_global("error: ");
            let _ = writeln!(
                s,
                "  %slot = alloca {rt}\n  store {rt} %r, ptr %slot\n  %tagp = getelementptr {rt}, ptr %slot, i32 0, i32 0\n  %tag = load i32, ptr %tagp\n  %isErr = icmp eq i32 %tag, 1\n  br i1 %isErr, label %err, label %ok\nok:\n  call void {drop}(ptr %slot)\n  ret i32 0\nerr:\n  %buf = alloca %Str\n  store %Str zeroinitializer, ptr %buf\n  call void @sg_str_append_raw(ptr %buf, ptr {prefix}, i64 {plen})\n  %pl = getelementptr {rt}, ptr %slot, i32 0, i32 1\n  %ep = getelementptr %T{t}.v1, ptr %pl, i32 0, i32 0\n  call void {show}(ptr %buf, ptr %ep, i32 0)\n  call void @sg_print(ptr %buf, i32 1, i32 1)\n  ret i32 1\n}}",
                rt = rt,
                drop = drop,
                prefix = prefix,
                plen = plen,
                t = f.ret,
                show = show
            );
        } else {
            let _ = writeln!(s, "  ret i32 0\n}}");
        }
        self.funcs.push_str(&s);
    }

    // ----- glue ----------------------------------------------------------------------------

    fn glue(&mut self, g: Glue, t: TyId) {
        let mut c = FnCx::bare(self);
        let lt = c.e.lty(t);
        let kind = c.e.ty(t).kind.clone();
        let name = c.e.need(g, t);
        match g {
            Glue::Drop => {
                c.header = format!("define internal void {}(ptr %v) {{", name);
                match kind {
                    TyKind::Str => c.line("call void @sg_str_drop(ptr %v)".into()),
                    TyKind::Map(..) | TyKind::Set(_) => {
                        let (k, v) = c.e.map_parts(t);
                        let kd = c.e.drop_fn(k);
                        let vd = v.map_or("null".to_string(), |v| c.e.drop_fn(v));
                        let (ks, vs) = (c.e.size(k).max(1), c.e.value_size(v));
                        c.e.declare("declare void @sg_map_free(ptr, ptr, ptr, i64, i64)".into());
                        c.line(format!("call void @sg_map_free(ptr %v, ptr {}, ptr {}, i64 {}, i64 {})", kd, vd, ks, vs));
                    }
                    TyKind::List(el) => {
                        if c.e.ty(el).needs_drop {
                            let d = c.e.need(Glue::Drop, el);
                            let sz = c.e.size(el);
                            c.line(format!("call void @sg_list_clear(ptr %v, i64 {}, ptr {})", sz, d));
                        }
                        c.line("call void @sg_list_free(ptr %v)".into());
                    }
                    TyKind::Struct(fs) => {
                        let boxed = c.e.ty(t).boxed[0].clone();
                        for (i, (_, ft)) in fs.iter().enumerate() {
                            c.drop_field(&lt, "%v", i, *ft, boxed[i]);
                        }
                    }
                    TyKind::Enum(vs) => {
                        c.switch_variants(t, "%v", &vs, |c, v, payload| {
                            let boxed = c.e.ty(t).boxed[v].clone();
                            for (i, ft) in vs[v].1.iter().enumerate() {
                                c.drop_field(&format!("%T{}.v{}", t, v), payload, i, *ft, boxed[i]);
                            }
                        });
                    }
                    _ => {}
                }
                c.line("ret void".into());
            }
            Glue::Clone => {
                c.header = format!("define internal void {}(ptr %d, ptr %s) {{", name);
                match kind {
                    TyKind::Str => c.line("call void @sg_str_clone(ptr %d, ptr %s)".into()),
                    TyKind::Map(..) | TyKind::Set(_) => {
                        let (k, v) = c.e.map_parts(t);
                        let kc = c.e.clone_fn(k);
                        let vc = v.map_or("null".to_string(), |v| c.e.clone_fn(v));
                        let (ks, vs) = (c.e.size(k).max(1), c.e.value_size(v));
                        c.e.declare("declare void @sg_map_clone(ptr, ptr, ptr, ptr, i64, i64)".into());
                        c.line(format!("call void @sg_map_clone(ptr %d, ptr %s, ptr {}, ptr {}, i64 {}, i64 {})", kc, vc, ks, vs));
                    }
                    TyKind::List(el) => {
                        let f = if c.e.ty(el).needs_drop { c.e.need(Glue::Clone, el) } else { "null".into() };
                        let sz = c.e.size(el);
                        c.line(format!("call void @sg_list_clone(ptr %d, ptr %s, i64 {}, ptr {})", sz, f));
                    }
                    TyKind::Struct(fs) => {
                        let boxed = c.e.ty(t).boxed[0].clone();
                        for (i, (_, ft)) in fs.iter().enumerate() {
                            c.clone_field(&lt, "%d", "%s", i, *ft, boxed[i]);
                        }
                    }
                    TyKind::Enum(vs) => {
                        let tp = c.tmp();
                        c.line(format!("{} = getelementptr {}, ptr %s, i32 0, i32 0", tp, lt));
                        let tag = c.tmp();
                        c.line(format!("{} = load i32, ptr {}", tag, tp));
                        let dp = c.tmp();
                        c.line(format!("{} = getelementptr {}, ptr %d, i32 0, i32 0", dp, lt));
                        c.line(format!("store i32 {}, ptr {}", tag, dp));
                        let dpl = c.tmp();
                        c.line(format!("{} = getelementptr {}, ptr %d, i32 0, i32 1", dpl, lt));
                        c.switch_variants(t, "%s", &vs, |c, v, payload| {
                            let boxed = c.e.ty(t).boxed[v].clone();
                            for (i, ft) in vs[v].1.iter().enumerate() {
                                c.clone_field(&format!("%T{}.v{}", t, v), &dpl, payload, i, *ft, boxed[i]);
                            }
                        });
                    }
                    _ => {
                        let v = c.tmp();
                        c.line(format!("{} = load {}, ptr %s", v, lt));
                        c.line(format!("store {} {}, ptr %d", lt, v));
                    }
                }
                c.line("ret void".into());
            }
            Glue::Eq => {
                c.header = format!("define internal i8 {}(ptr %a, ptr %b) {{", name);
                let res = c.eq_value(t, "%a", "%b");
                let r8 = c.tmp();
                c.line(format!("{} = zext i1 {} to i8", r8, res));
                c.line(format!("ret i8 {}", r8));
            }
            Glue::Cmp => {
                c.header = format!("define internal i32 {}(ptr %a, ptr %b) {{", name);
                match kind {
                    TyKind::Str => {
                        let r = c.tmp();
                        c.line(format!("{} = call i32 @sg_str_cmp(ptr %a, ptr %b)", r));
                        c.line(format!("ret i32 {}", r));
                    }
                    _ => {
                        let (x, y) = (c.tmp(), c.tmp());
                        c.line(format!("{} = load {}, ptr %a", x, lt));
                        c.line(format!("{} = load {}, ptr %b", y, lt));
                        let (lt_op, gt_op) = match kind {
                            TyKind::Float => ("fcmp olt", "fcmp ogt"),
                            TyKind::Prim(p) if p.is_float() => ("fcmp olt", "fcmp ogt"),
                            TyKind::Prim(p) if !p.is_signed() => ("icmp ult", "icmp ugt"),
                            TyKind::Bool => ("icmp ult", "icmp ugt"),
                            _ => ("icmp slt", "icmp sgt"),
                        };
                        let (l, g2) = (c.tmp(), c.tmp());
                        c.line(format!("{} = {} {} {}, {}", l, lt_op, lt, x, y));
                        c.line(format!("{} = {} {} {}, {}", g2, gt_op, lt, x, y));
                        let (li, gi, r) = (c.tmp(), c.tmp(), c.tmp());
                        c.line(format!("{} = zext i1 {} to i32", li, l));
                        c.line(format!("{} = zext i1 {} to i32", gi, g2));
                        c.line(format!("{} = sub i32 {}, {}", r, gi, li));
                        c.line(format!("ret i32 {}", r));
                    }
                }
            }
            Glue::Show => {
                c.header = format!("define internal void {}(ptr %buf, ptr %v, i32 %mode) {{", name);
                c.show_value(t, "%v");
                c.line("ret void".into());
            }
            Glue::Hash => {
                c.header = format!("define internal i64 {}(ptr %v) {{", name);
                let h = c.hash_value(t, "%v");
                c.line(format!("ret i64 {}", h));
            }
        }
        let text = c.finish();
        self.funcs.push_str(&text);
    }
}

struct FnCx<'e, 'a> {
    e: &'e mut Emitter<'a>,
    f: Option<&'a IrFunc>,
    header: String,
    entry: Vec<String>,
    body: Vec<String>,
    n: u32,
    terminated: bool,
    targets: HashMap<Label, (String, Option<String>)>,
}

impl<'e, 'a> FnCx<'e, 'a> {
    fn new(e: &'e mut Emitter<'a>, f: &'a IrFunc) -> Self {
        FnCx { e, f: Some(f), header: String::new(), entry: Vec::new(), body: Vec::new(), n: 0, terminated: false, targets: HashMap::new() }
    }
    fn bare(e: &'e mut Emitter<'a>) -> Self {
        FnCx { e, f: None, header: String::new(), entry: Vec::new(), body: vec![], n: 0, terminated: false, targets: HashMap::new() }
    }
    fn f(&self) -> &'a IrFunc {
        self.f.expect("function")
    }
    fn tmp(&mut self) -> String {
        self.n += 1;
        format!("%t{}", self.n)
    }
    fn bb(&mut self) -> String {
        self.n += 1;
        format!("bb{}", self.n)
    }
    fn line(&mut self, s: String) {
        if self.terminated {
            let b = self.bb();
            self.body.push(format!("{}:", b));
            self.terminated = false;
        }
        let is_term = s.starts_with("br ") || s.starts_with("ret ") || s == "ret void" || s.starts_with("unreachable") || s.starts_with("switch ");
        self.body.push(format!("  {}", s));
        if is_term {
            self.terminated = true;
        }
    }
    fn start(&mut self, label: &str) {
        if !self.terminated {
            self.body.push(format!("  br label %{}", label));
        }
        self.body.push(format!("{}:", label));
        self.terminated = false;
    }
    fn alloca(&mut self, ty: &str) -> String {
        self.n += 1;
        let name = format!("%a{}", self.n);
        self.entry.push(format!("  {} = alloca {}", name, ty));
        name
    }
    fn finish(self) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "\n{}", self.header);
        let _ = writeln!(s, "entry:");
        for l in &self.entry {
            let _ = writeln!(s, "{}", l);
        }
        let _ = writeln!(s, "  br label %start\nstart:");
        for l in &self.body {
            let _ = writeln!(s, "{}", l);
        }
        if !self.terminated {
            let _ = writeln!(s, "  unreachable");
        }
        let _ = writeln!(s, "}}");
        s
    }

    fn loc_args(&mut self, loc: Loc) -> String {
        let file = self.e.p.files.get(loc.file as usize).cloned().unwrap_or_default();
        let (g, _) = self.e.string_global(&file);
        format!("ptr {}, i32 {}, i32 {}", g, loc.line, loc.col)
    }

    fn panic_call(&mut self, msg: &str, loc: Loc) {
        let (g, n) = self.e.string_global(msg);
        let la = self.loc_args(loc);
        self.line(format!("call void @sg_panic(ptr {}, i64 {}, {})", g, n, la));
        self.line("unreachable".into());
    }

    fn slab_class(sz: u64) -> Option<u32> {
        if sz <= 16 { Some(0) }
        else if sz <= 24 { Some(1) }
        else if sz <= 32 { Some(2) }
        else if sz <= 48 { Some(3) }
        else if sz <= 64 { Some(4) }
        else if sz <= 96 { Some(5) }
        else if sz <= 128 { Some(6) }
        else if sz <= 256 { Some(7) }
        else { None }
    }

    /// Inline O(1) slab allocation for small recursive boxes (<= 256 bytes); falls back to @sg_alloc.
    fn slab_box_alloc(&mut self, sz: u64) -> String {
        let Some(cls) = Self::slab_class(sz) else {
            let b = self.tmp();
            self.line(format!("{} = call ptr @sg_alloc(i64 {})", b, sz));
            return b;
        };
        self.e.declare("@sg_slab_heads = external global [8 x ptr]".into());
        self.e.declare("@sg_slab_live = external global [8 x i64]".into());
        self.e.declare("declare ptr @sg_slab_refill(i32) cold".into());
        let slot = self.alloca("ptr");
        let (hp, head, has, likely) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
        self.line(format!("{} = getelementptr inbounds [8 x ptr], ptr @sg_slab_heads, i64 0, i64 {}", hp, cls));
        self.line(format!("{} = load ptr, ptr {}", head, hp));
        self.line(format!("{} = icmp ne ptr {}, null", has, head));
        self.line(format!("{} = call i1 @llvm.expect.i1(i1 {}, i1 true)", likely, has));
        let (fast, slow, done) = (self.bb(), self.bb(), self.bb());
        self.line(format!("br i1 {}, label %{}, label %{}", likely, fast, slow));
        self.start(&fast);
        let (next, lp, live, live1) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
        self.line(format!("{} = load ptr, ptr {}", next, head));
        self.line(format!("store ptr {}, ptr {}", next, hp));
        self.line(format!("{} = getelementptr inbounds [8 x i64], ptr @sg_slab_live, i64 0, i64 {}", lp, cls));
        self.line(format!("{} = load i64, ptr {}", live, lp));
        self.line(format!("{} = add nsw i64 {}, 1", live1, live));
        self.line(format!("store i64 {}, ptr {}", live1, lp));
        self.line(format!("store ptr {}, ptr {}", head, slot));
        self.line(format!("br label %{}", done));
        self.start(&slow);
        let refilled = self.tmp();
        self.line(format!("{} = call ptr @sg_slab_refill(i32 {})", refilled, cls));
        self.line(format!("store ptr {}, ptr {}", refilled, slot));
        self.line(format!("br label %{}", done));
        self.start(&done);
        let res = self.tmp();
        self.line(format!("{} = load ptr, ptr {}", res, slot));
        res
    }

    /// Inline O(1) slab deallocation for small recursive boxes (<= 256 bytes); falls back to @sg_free.
    fn slab_box_free(&mut self, p: &str, sz: u64) {
        let Some(cls) = Self::slab_class(sz) else {
            self.line(format!("call void @sg_free(ptr {})", p));
            return;
        };
        self.e.declare("@sg_slab_heads = external global [8 x ptr]".into());
        self.e.declare("@sg_slab_live = external global [8 x i64]".into());
        let (hp, head, lp, live, live1) = (self.tmp(), self.tmp(), self.tmp(), self.tmp(), self.tmp());
        self.line(format!("{} = getelementptr inbounds [8 x ptr], ptr @sg_slab_heads, i64 0, i64 {}", hp, cls));
        self.line(format!("{} = load ptr, ptr {}", head, hp));
        self.line(format!("store ptr {}, ptr {}", head, p));
        self.line(format!("store ptr {}, ptr {}", p, hp));
        self.line(format!("{} = getelementptr inbounds [8 x i64], ptr @sg_slab_live, i64 0, i64 {}", lp, cls));
        self.line(format!("{} = load i64, ptr {}", live, lp));
        self.line(format!("{} = sub nsw i64 {}, 1", live1, live));
        self.line(format!("store i64 {}, ptr {}", live1, lp));
    }

    /// Branch to a panic when `cond` (an i1) is true, marked unlikely via llvm.expect.
    fn check(&mut self, cond: &str, msg: &str, loc: Loc) {
        let exp = self.tmp();
        self.line(format!("{} = call i1 @llvm.expect.i1(i1 {}, i1 false)", exp, cond));
        let (bad, ok) = (self.bb(), self.bb());
        self.line(format!("br i1 {}, label %{}, label %{}", exp, bad, ok));
        self.start(&bad);
        self.panic_call(msg, loc);
        self.start(&ok);
    }

    // ----- prologue ------------------------------------------------------------------------

    fn prologue(&mut self) {
        let f = self.f();
        let mut ps = Vec::new();
        for (i, l) in f.locals.iter().enumerate() {
            let ty = if l.by_ref { "ptr".to_string() } else { self.e.lty(l.ty) };
            self.entry.push(format!("  %l{} = alloca {}", i, ty));
        }
        for (k, (ix, mode)) in f.params.iter().enumerate() {
            let l = &f.locals[*ix as usize];
            let (param_sig, store_ty) = match *mode {
                PassMode::MutRef => (format!("ptr noalias nonnull %p{}", k), "ptr".to_string()),
                PassMode::Ref => (format!("ptr nonnull %p{}", k), "ptr".to_string()),
                PassMode::Value => {
                    let t = self.e.lty(l.ty);
                    (format!("{} %p{}", t, k), t)
                }
            };
            ps.push(param_sig);
            self.entry.push(format!("  store {} %p{}, ptr %l{}", store_ty, k, ix));
        }

        let rt = self.e.lty(f.ret);
        self.header = format!("define internal {} @{}({}) nounwind {{", rt, f.symbol, ps.join(", "));
    }

    // ----- statements ----------------------------------------------------------------------

    fn stmts(&mut self, ss: &'a [Stmt]) {
        for s in ss {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::Assign(p, Rvalue::AddrOf(src)) if p.projs.is_empty() && self.f().locals[p.local as usize].by_ref => {
                // binding a reference: store the address into the reference local itself
                let a = self.place_addr(src);
                self.line(format!("store ptr {}, ptr %l{}", a, p.local));
            }
            Stmt::Assign(p, rv) => {
                let t = self.place_ty(p);
                let v = self.rvalue(rv, t);
                let addr = self.place_addr(p);
                let lt = self.e.lty(t);
                self.line(format!("store {} {}, ptr {}", lt, v, addr));
            }
            Stmt::Eval(rv) => {
                let t = rvalue_ty(rv);
                let _ = self.rvalue(rv, t);
            }
            Stmt::Drop(p) => {
                let t = self.place_ty(p);
                if self.e.ty(t).needs_drop {
                    let a = self.place_addr(p);
                    let d = self.e.need(Glue::Drop, t);
                    self.line(format!("call void {}(ptr {})", d, a));
                }
            }
            Stmt::FreeBox(p) => {
                let Some((last, base)) = p.projs.split_last() else { return };
                let base = Place { local: p.local, projs: base.to_vec() };
                let bt = self.place_ty(&base);
                let (boxed_ty, slot) = match (last, self.e.ty(bt).kind.clone()) {
                    (Proj::Field(i), TyKind::Struct(fs)) if self.e.ty(bt).boxed[0][*i as usize] => {
                        let a = self.place_addr(&base);
                        let lt = self.e.lty(bt);
                        let f = self.tmp();
                        self.line(format!("{} = getelementptr inbounds {}, ptr {}, i32 0, i32 {}", f, lt, a, i));
                        (Some(fs[*i as usize].1), f)
                    }
                    (Proj::VariantField(v, i), TyKind::Enum(vs)) if self.e.ty(bt).boxed[*v as usize][*i as usize] => {
                        let a = self.place_addr(&base);
                        let lt = self.e.lty(bt);
                        let (pl, f) = (self.tmp(), self.tmp());
                        self.line(format!("{} = getelementptr inbounds {}, ptr {}, i32 0, i32 1", pl, lt, a));
                        self.line(format!("{} = getelementptr inbounds %T{}.v{}, ptr {}, i32 0, i32 {}", f, bt, v, pl, i));
                        (Some(vs[*v as usize].1[*i as usize]), f)
                    }
                    _ => (None, String::new()),
                };
                if let Some(ft) = boxed_ty {
                    let b = self.tmp();
                    self.line(format!("{} = load ptr, ptr {}", b, slot));
                    let sz = self.e.size(ft).max(1);
                    self.slab_box_free(&b, sz);
                }
            }
            Stmt::SetFlag(l, b) => self.line(format!("store i1 {}, ptr %l{}", b, l)),
            Stmt::DropIf(fl, p) => {
                let t = self.place_ty(p);
                if !self.e.ty(t).needs_drop {
                    return;
                }
                let v = self.tmp();
                self.line(format!("{} = load i1, ptr %l{}", v, fl));
                let (yes, done) = (self.bb(), self.bb());
                self.line(format!("br i1 {}, label %{}, label %{}", v, yes, done));
                self.start(&yes);
                let a = self.place_addr(p);
                let d = self.e.need(Glue::Drop, t);
                self.line(format!("call void {}(ptr {})", d, a));
                self.line(format!("store i1 false, ptr %l{}", fl));
                self.start(&done);
            }
            Stmt::If(c, a, b) => {
                let cv = self.operand(c, T_BOOL);
                let (tb, eb, done) = (self.bb(), self.bb(), self.bb());
                self.line(format!("br i1 {}, label %{}, label %{}", cv, tb, eb));
                self.start(&tb);
                self.stmts(a);
                if !self.terminated {
                    self.line(format!("br label %{}", done));
                }
                self.start(&eb);
                self.stmts(b);
                self.start(&done);
            }
            Stmt::Loop { label, body, latch } => {
                let (head, lat, exit) = (self.bb(), self.bb(), self.bb());
                self.targets.insert(*label, (exit.clone(), Some(lat.clone())));
                self.start(&head);
                self.stmts(body);
                self.start(&lat);
                self.stmts(latch);
                self.line(format!("br label %{}", head));
                self.start(&exit);
            }
            Stmt::Block { label, body } => {
                let exit = self.bb();
                self.targets.insert(*label, (exit.clone(), None));
                self.stmts(body);
                self.start(&exit);
            }
            Stmt::Break(l) => {
                let t = self.targets[l].0.clone();
                self.line(format!("br label %{}", t));
            }
            Stmt::Continue(l) => {
                let t = self.targets[l].1.clone().expect("continue target");
                self.line(format!("br label %{}", t));
            }
            Stmt::Return(o) => {
                let rt = self.f().ret;
                let v = self.operand(o, rt);
                let lt = self.e.lty(rt);
                self.line(format!("ret {} {}", lt, v));
            }
            Stmt::Panic(m, loc) => self.panic_call(m, *loc),
        }
    }

    // ----- places and operands -------------------------------------------------------------

    fn place_ty(&self, p: &Place) -> TyId {
        let f = self.f();
        let mut t = f.locals[p.local as usize].ty;
        for pr in &p.projs {
            t = match (&self.e.ty(t).kind, pr) {
                (TyKind::Struct(fs), Proj::Field(i)) => fs[*i as usize].1,
                (TyKind::Enum(vs), Proj::VariantField(v, i)) => vs[*v as usize].1[*i as usize],
                (TyKind::List(e), Proj::Index(..)) => *e,
                (TyKind::Map(_, v), Proj::Key(..)) => *v,
                _ => T_UNIT,
            };
        }
        t
    }

    fn place_addr(&mut self, p: &Place) -> String {
        let f = self.f();
        let l = &f.locals[p.local as usize];
        let mut addr = format!("%l{}", p.local);
        if l.by_ref {
            let a = self.tmp();
            self.line(format!("{} = load ptr, ptr {}", a, addr));
            addr = a;
        }
        let mut t = l.ty;
        for pr in &p.projs {
            let lt = self.e.lty(t);
            match pr {
                Proj::Field(i) => {
                    let TyKind::Struct(fs) = self.e.ty(t).kind.clone() else { break };
                    let a = self.tmp();
                    self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 {}", a, lt, addr, i));
                    addr = a;
                    if self.e.ty(t).boxed[0][*i as usize] {
                        let b = self.tmp();
                        self.line(format!("{} = load ptr, ptr {}", b, addr));
                        addr = b;
                    }
                    t = fs[*i as usize].1;
                }
                Proj::VariantField(v, i) => {
                    let TyKind::Enum(vs) = self.e.ty(t).kind.clone() else { break };
                    let pl = self.tmp();
                    self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 1", pl, lt, addr));
                    let a = self.tmp();
                    self.line(format!("{} = getelementptr %T{}.v{}, ptr {}, i32 0, i32 {}", a, t, v, pl, i));
                    addr = a;
                    if self.e.ty(t).boxed[*v as usize][*i as usize] {
                        let b = self.tmp();
                        self.line(format!("{} = load ptr, ptr {}", b, addr));
                        addr = b;
                    }
                    t = vs[*v as usize].1[*i as usize];
                }
                Proj::Key(kp, loc) => {
                    let TyKind::Map(kt, vt) = self.e.ty(t).kind.clone() else { break };
                    let ka = self.place_addr(kp);
                    let (hash, eq) = self.e.key_fns(kt);
                    let show = self.e.need(Glue::Show, kt);
                    let (ks, vs) = (self.e.size(kt).max(1), self.e.value_size(Some(vt)));
                    let la = self.loc_args(*loc);
                    self.e.declare("declare ptr @sg_map_at(ptr, ptr, ptr, ptr, i64, i64, ptr, ptr, i32, i32)".into());
                    let a = self.tmp();
                    self.line(format!("{} = call ptr @sg_map_at(ptr {}, ptr {}, ptr {}, ptr {}, i64 {}, i64 {}, ptr {}, {})", a, addr, ka, hash, eq, ks, vs, show, la));
                    addr = a;
                    t = vt;
                }
                Proj::Index(op, loc) => {
                    let TyKind::List(el) = self.e.ty(t).kind.clone() else { break };
                    let idx = self.operand(op, T_INT);
                    let (dp, data) = (self.tmp(), self.tmp());
                    self.line(format!("{} = getelementptr inbounds %List, ptr {}, i32 0, i32 0", dp, addr));
                    self.line(format!("{} = load ptr, ptr {}", data, dp));
                    if let Some(loc) = loc {
                        let (lp, len, bad, exp) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
                        self.line(format!("{} = getelementptr inbounds %List, ptr {}, i32 0, i32 1", lp, addr));
                        self.line(format!("{} = load i64, ptr {}", len, lp));
                        self.line(format!("{} = icmp uge i64 {}, {}", bad, idx, len));
                        self.line(format!("{} = call i1 @llvm.expect.i1(i1 {}, i1 false)", exp, bad));
                        let (no, ok) = (self.bb(), self.bb());
                        self.line(format!("br i1 {}, label %{}, label %{}", exp, no, ok));
                        self.start(&no);
                        let la = self.loc_args(*loc);
                        self.line(format!("call void @sg_panic_index(i64 {}, i64 {}, {})", idx, len, la));
                        self.line("unreachable".into());
                        self.start(&ok);
                    }
                    let a = self.tmp();
                    let elt = self.e.lty(el);
                    self.line(format!("{} = getelementptr inbounds {}, ptr {}, i64 {}", a, elt, data, idx));
                    addr = a;
                    t = el;
                }
            }
        }
        addr
    }

    fn operand(&mut self, o: &Operand, want: TyId) -> String {
        match o {
            Operand::Copy(p) | Operand::Move(p) => {
                let t = self.place_ty(p);
                let a = self.place_addr(p);
                let v = self.tmp();
                let lt = self.e.lty(t);
                self.line(format!("{} = load {}, ptr {}", v, lt, a));
                v
            }
            Operand::Const(c) => self.constant(c, want),
        }
    }

    fn constant(&mut self, c: &Const, want: TyId) -> String {
        match c {
            Const::Int(v) => match self.e.int_info(want) {
                Some(i) => i.constant(*v),
                None => v.to_string(),
            },
            Const::Float(f) => float_const(*f, self.e.float_bits(want).unwrap_or(64)),
            Const::Bool(b) => b.to_string(),
            Const::Unit => "0".into(),
            Const::Str(s) => {
                if s.is_empty() {
                    return "zeroinitializer".into();
                }
                let (g, n) = self.e.string_global(s);
                format!("{{ ptr {}, i64 {}, i64 0 }}", g, n)
            }
            Const::Zero(t) => self.e.zero(*t),
            Const::Fn(id) => {
                self.e.thunks.insert(*id);
                format!("@{}.c", self.e.p.funcs[*id as usize].symbol)
            }
            Const::ExternFn(sym) => format!("@{}", sym),
            Const::Func(id) => format!("@{}", self.e.p.funcs[*id as usize].symbol),
        }
    }

    /// The address of an argument: borrowed places directly, values through a temporary.
    fn arg_ptr(&mut self, a: &Arg, t: TyId) -> String {
        match a {
            Arg::Ref(p) | Arg::Mut(p) => self.place_addr(p),
            Arg::Val(o) => {
                let v = self.operand(o, t);
                let lt = self.e.lty(t);
                let tmp = self.alloca(&lt);
                self.line(format!("store {} {}, ptr {}", lt, v, tmp));
                tmp
            }
        }
    }

    fn arg_val(&mut self, a: &Arg, t: TyId) -> String {
        match a {
            Arg::Val(o) => self.operand(o, t),
            Arg::Ref(p) | Arg::Mut(p) => {
                let addr = self.place_addr(p);
                let v = self.tmp();
                let lt = self.e.lty(t);
                self.line(format!("{} = load {}, ptr {}", v, lt, addr));
                v
            }
        }
    }

    // ----- aggregates ----------------------------------------------------------------------

    /// Build a struct (`variant: None`) or enum value in a temporary and load it.
    fn aggregate(&mut self, t: TyId, variant: Option<u32>, vals: Vec<(String, TyId)>) -> String {
        let lt = self.e.lty(t);
        let slot = self.alloca(&lt);
        match variant {
            None => {
                let boxed = self.e.ty(t).boxed[0].clone();
                for (i, (v, ft)) in vals.iter().enumerate() {
                    let fp = self.tmp();
                    self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 {}", fp, lt, slot, i));
                    self.store_field(&fp, v, *ft, boxed[i]);
                }
            }
            Some(vi) => {
                let tp = self.tmp();
                self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 0", tp, lt, slot));
                self.line(format!("store i32 {}, ptr {}", vi, tp));
                let pl = self.tmp();
                self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 1", pl, lt, slot));
                let boxed = self.e.ty(t).boxed[vi as usize].clone();
                for (i, (v, ft)) in vals.iter().enumerate() {
                    let fp = self.tmp();
                    self.line(format!("{} = getelementptr %T{}.v{}, ptr {}, i32 0, i32 {}", fp, t, vi, pl, i));
                    self.store_field(&fp, v, *ft, boxed[i]);
                }
            }
        }
        let r = self.tmp();
        self.line(format!("{} = load {}, ptr {}", r, lt, slot));
        r
    }

    fn store_field(&mut self, fp: &str, v: &str, ft: TyId, boxed: bool) {
        let flt = self.e.lty(ft);
        if boxed {
            let sz = self.e.size(ft).max(1);
            let b = self.slab_box_alloc(sz);
            self.line(format!("store {} {}, ptr {}", flt, v, b));
            self.line(format!("store ptr {}, ptr {}", b, fp));
        } else {
            self.line(format!("store {} {}, ptr {}", flt, v, fp));
        }
    }

    /// Build a `Result<T, String>`: `Ok(okv)` when `ok` is true, otherwise `Err(errv)`. Only the
    /// chosen payload is stored; the runtime leaves the other one empty.
    fn result(&mut self, res_ty: TyId, ok: &str, okv: &str, ok_ty: TyId, errv: &str) -> String {
        let lt = self.e.lty(res_ty);
        let slot = self.alloca(&lt);
        let (yes, no, done) = (self.bb(), self.bb(), self.bb());
        self.line(format!("br i1 {}, label %{}, label %{}", ok, yes, no));
        for (label, tag, v, vt) in [(&yes, 0u32, okv, ok_ty), (&no, 1u32, errv, T_STR)] {
            self.start(label);
            let tp = self.tmp();
            self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 0", tp, lt, slot));
            self.line(format!("store i32 {}, ptr {}", tag, tp));
            let pl = self.tmp();
            self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 1", pl, lt, slot));
            let fp = self.tmp();
            self.line(format!("{} = getelementptr %T{}.v{}, ptr {}, i32 0, i32 0", fp, res_ty, tag, pl));
            let boxed = self.e.ty(res_ty).boxed[tag as usize][0];
            self.store_field(&fp, v, vt, boxed);
            self.line(format!("br label %{}", done));
        }
        self.start(&done);
        let r = self.tmp();
        self.line(format!("{} = load {}, ptr {}", r, lt, slot));
        r
    }

    /// The function pointer inside the `Option<extern "C" fn(...)>` at `p`, or null for `None`.
    fn option_fn_ptr(&mut self, p: &str, t: TyId) -> String {
        let lt = self.e.lty(t);
        let (tp, tag, some) = (self.tmp(), self.tmp(), self.tmp());
        self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 0", tp, lt, p));
        self.line(format!("{} = load i32, ptr {}", tag, tp));
        self.line(format!("{} = icmp eq i32 {}, 0", some, tag));
        let (pl, fpp, f, r) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
        self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 1", pl, lt, p));
        self.line(format!("{} = getelementptr %T{}.v0, ptr {}, i32 0, i32 0", fpp, t, pl));
        self.line(format!("{} = load ptr, ptr {}", f, fpp));
        self.line(format!("{} = select i1 {}, ptr {}, ptr null", r, some, f));
        r
    }

    fn option(&mut self, opt_ty: TyId, is_some: &str, payload: &str, payload_ty: TyId) -> String {
        let lt = self.e.lty(opt_ty);
        let slot = self.alloca(&lt);
        let tag = self.tmp();
        self.line(format!("{} = select i1 {}, i32 0, i32 1", tag, is_some));
        let tp = self.tmp();
        self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 0", tp, lt, slot));
        self.line(format!("store i32 {}, ptr {}", tag, tp));
        let pl = self.tmp();
        self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 1", pl, lt, slot));
        let fp = self.tmp();
        self.line(format!("{} = getelementptr %T{}.v0, ptr {}, i32 0, i32 0", fp, opt_ty, pl));
        let boxed = self.e.ty(opt_ty).boxed[0][0];
        if boxed {
            // only allocate a box for Some
            let (yes, done) = (self.bb(), self.bb());
            self.line(format!("br i1 {}, label %{}, label %{}", is_some, yes, done));
            self.start(&yes);
            self.store_field(&fp, payload, payload_ty, true);
            self.start(&done);
        } else {
            let plt = self.e.lty(payload_ty);
            self.line(format!("store {} {}, ptr {}", plt, payload, fp));
        }
        let r = self.tmp();
        self.line(format!("{} = load {}, ptr {}", r, lt, slot));
        r
    }

    // ----- rvalues -------------------------------------------------------------------------

    fn rvalue(&mut self, rv: &'a Rvalue, dest: TyId) -> String {
        match rv {
            Rvalue::Use(o) => self.operand(o, dest),
            Rvalue::Bin(op, t, a, b, loc) => {
                let x = self.operand(a, *t);
                let y = self.operand(b, *t);
                self.binop(*op, *t, &x, &y, *loc)
            }
            Rvalue::UncheckedBin(op, t, a, b) => {
                let x = self.operand(a, *t);
                let y = self.operand(b, *t);
                let r = self.tmp();
                let inst = match op {
                    BinOp::Add => "add nsw i64",
                    BinOp::Sub => "sub nsw i64",
                    BinOp::Mul => "mul nsw i64",
                    _ => unreachable!("UncheckedBin only emitted for Add/Sub/Mul"),
                };
                self.line(format!("{} = {} {}, {}", r, inst, x, y));
                r
            }
            Rvalue::Un(op, t, a, loc) => {
                let x = self.operand(a, *t);
                let r = self.tmp();
                match (op, &self.e.ty(*t).kind) {
                    (UnOp::Not, _) => self.line(format!("{} = xor i1 {}, true", r, x)),
                    (UnOp::Neg, _) => {
                        if let Some(fb) = self.e.float_bits(*t) {
                            self.line(format!("{} = fneg {} {}", r, float_lty(fb), x));
                        } else {
                            let i = self.e.int_info(*t).expect("negation of a number");
                            let (lt, (min, _)) = (i.lty(), i.range());
                            let ov = self.tmp();
                            self.line(format!("{} = icmp eq {} {}, {}", ov, lt, x, min));
                            self.check(&ov, &format!("integer overflow: negation of the smallest {}", i.name), *loc);
                            self.line(format!("{} = sub {} 0, {}", r, lt, x));
                        }
                    }
                }
                r
            }
            Rvalue::Struct(t, ops) => {
                let TyKind::Struct(fs) = self.e.ty(*t).kind.clone() else { return "zeroinitializer".into() };
                let mut vals = Vec::new();
                for (o, (_, ft)) in ops.iter().zip(fs.iter()) {
                    let v = self.operand(o, *ft);
                    vals.push((v, *ft));
                }
                self.aggregate(*t, None, vals)
            }
            Rvalue::Variant(t, v, ops) => {
                let TyKind::Enum(vs) = self.e.ty(*t).kind.clone() else { return "zeroinitializer".into() };
                let mut vals = Vec::new();
                for (o, ft) in ops.iter().zip(vs[*v as usize].1.iter()) {
                    let x = self.operand(o, *ft);
                    vals.push((x, *ft));
                }
                self.aggregate(*t, Some(*v), vals)
            }
            Rvalue::List(t, ops) => {
                let TyKind::List(el) = self.e.ty(*t).kind.clone() else { return "zeroinitializer".into() };
                let slot = self.alloca("%List");
                let sz = self.e.size(el).max(1);
                self.line(format!("call void @sg_list_init(ptr {}, i64 {}, i64 {})", slot, ops.len(), sz));
                let (dp, data) = (self.tmp(), self.tmp());
                self.line(format!("{} = getelementptr %List, ptr {}, i32 0, i32 0", dp, slot));
                self.line(format!("{} = load ptr, ptr {}", data, dp));
                let elt = self.e.lty(el);
                // a long literal of number or Bool constants is one constant array, copied in:
                // a chain of thousands of stores is slow for LLVM to compile
                let scalar = matches!(self.e.ty(el).kind, TyKind::Int | TyKind::Float | TyKind::Prim(_) | TyKind::Bool);
                let constant = ops.iter().all(|o| matches!(o, Operand::Const(Const::Int(_) | Const::Float(_) | Const::Bool(_))));
                if scalar && constant && ops.len() >= 16 {
                    // Bool is an `i1` in registers and one byte in memory
                    let (mty, bool_el) = if self.e.ty(el).kind == TyKind::Bool { ("i8".to_string(), true) } else { (elt.clone(), false) };
                    let vals: Vec<String> = ops
                        .iter()
                        .map(|o| {
                            let v = match o {
                                Operand::Const(Const::Bool(b)) if bool_el => (*b as u8).to_string(),
                                Operand::Const(c) => self.constant(c, el),
                                _ => unreachable!("checked above"),
                            };
                            format!("{} {}", mty, v)
                        })
                        .collect();
                    let g = self.e.const_array(&format!("[{} x {}]", ops.len(), mty), &vals.join(", "));
                    self.line(format!("call void @llvm.memcpy.p0.p0.i64(ptr {}, ptr {}, i64 {}, i1 false)", data, g, ops.len() as u64 * sz));
                } else {
                    for (i, o) in ops.iter().enumerate() {
                        let v = self.operand(o, el);
                        let a = self.tmp();
                        self.line(format!("{} = getelementptr {}, ptr {}, i64 {}", a, elt, data, i));
                        self.line(format!("store {} {}, ptr {}", elt, v, a));
                    }
                }
                let r = self.tmp();
                self.line(format!("{} = load %List, ptr {}", r, slot));
                r
            }
            Rvalue::Tag(p) => {
                let t = self.place_ty(p);
                let a = self.place_addr(p);
                let lt = self.e.lty(t);
                let (tp, tag, r) = (self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 0", tp, lt, a));
                self.line(format!("{} = load i32, ptr {}", tag, tp));
                self.line(format!("{} = sext i32 {} to i64", r, tag));
                r
            }
            Rvalue::AddrOf(p) => self.place_addr(p),
            Rvalue::Call(id, args) => {
                let callee = &self.e.p.funcs[*id as usize];
                let mut parts = Vec::new();
                for (a, (ix, mode)) in args.iter().zip(callee.params.iter()) {
                    let pt = callee.locals[*ix as usize].ty;
                    if mode.is_ref() {
                        let ptr = self.arg_ptr(a, pt);
                        parts.push(format!("ptr {}", ptr));
                    } else {
                        let v = self.arg_val(a, pt);
                        let lt = self.e.lty(pt);
                        parts.push(format!("{} {}", lt, v));
                    }
                }
                let rt = self.e.lty(callee.ret);
                let r = self.tmp();
                self.line(format!("{} = call {} @{}({})", r, rt, callee.symbol, parts.join(", ")));
                r
            }
            Rvalue::Extern(Callee::Value(o, ft), args, _, _) => {
                // Sigra's own convention, as for a direct call: a borrowed Copy value is passed by
                // value, anything else by pointer
                let TyKind::Fn(ps, r) = self.e.ty(*ft).kind.clone() else { unreachable!("a function type") };
                let fp = self.operand(o, *ft);
                let mut parts = Vec::new();
                for (a, pt) in args.iter().zip(ps.iter()) {
                    if self.e.ty(*pt).needs_drop {
                        let ptr = self.arg_ptr(a, *pt);
                        parts.push(format!("ptr {}", ptr));
                    } else {
                        let v = self.arg_val(a, *pt);
                        let lt = self.e.lty(*pt);
                        parts.push(format!("{} {}", lt, v));
                    }
                }
                let rt = self.e.lty(r);
                let res = self.tmp();
                self.line(format!("{} = call {} {}({})", res, rt, fp, parts.join(", ")));
                res
            }
            Rvalue::Extern(callee, args, ret, loc) => {
                let (x, target, sym) = match callee {
                    Callee::Symbol(sym) => (self.e.p.externs.iter().find(|x| x.symbol == *sym).cloned().expect("extern"), format!("@{}", sym), sym.clone()),
                    Callee::Value(..) => unreachable!("handled above"),
                    Callee::Pointer(o, ft) => {
                        let TyKind::CFn(ps, r) = self.e.ty(*ft).kind.clone() else { unreachable!("a C function pointer type") };
                        let fp = self.operand(o, *ft);
                        // a null pointer would crash the process: stop with a message instead
                        let null = self.tmp();
                        self.line(format!("{} = icmp eq ptr {}, null", null, fp));
                        self.check(&null, "called a null C function pointer", *loc);
                        (IrExtern { symbol: String::new(), muts: vec![false; ps.len()], params: ps, ret: r }, fp, "a C function pointer".to_string())
                    }
                };
                let sym = &sym;
                let sig = self.e.c_sig(&x);
                let mut parts = Vec::new();
                let mut temps = Vec::new();
                let sret = match &sig.ret {
                    CRet::Sret(t) => {
                        let slot = self.alloca(&format!("%T{}", t));
                        parts.push(format!("ptr sret(%T{}) align {} {}", t, self.e.size_align(*t).1, slot));
                        Some(slot)
                    }
                    _ => None,
                };
                for ((a, t), p) in args.iter().zip(x.params.iter()).zip(sig.params.iter()) {
                    match p {
                        CParam::Text => {
                            // a NUL-terminated copy, valid during the call
                            let ptr = self.arg_ptr(a, T_STR);
                            let la = self.loc_args(*loc);
                            self.e.declare("declare ptr @sg_c_string(ptr, ptr, i32, i32)".into());
                            let c = self.tmp();
                            self.line(format!("{} = call ptr @sg_c_string(ptr {}, {})", c, ptr, la));
                            parts.push(format!("ptr {}", c));
                            temps.push(c);
                        }
                        CParam::Slice => {
                            // the elements and their number
                            let ptr = self.arg_ptr(a, *t);
                            let (data, _, len) = self.list_parts(&ptr);
                            parts.push(format!("ptr {}", data));
                            parts.push(format!("i64 {}", len));
                        }
                        CParam::Pointer => {
                            let ptr = self.arg_ptr(a, *t);
                            parts.push(format!("ptr {}", ptr));
                        }
                        CParam::OptFn => {
                            let ptr = self.arg_ptr(a, *t);
                            let fp = self.option_fn_ptr(&ptr, *t);
                            parts.push(format!("ptr {}", fp));
                        }
                        CParam::Byval(bt) => {
                            // the callee gets its own copy on the stack
                            let ptr = self.arg_ptr(a, *t);
                            parts.push(format!("ptr byval(%T{}) align 8 {}", bt, ptr));
                        }
                        CParam::Stacked(ty) => {
                            let ptr = self.arg_ptr(a, *t);
                            let x = self.tmp();
                            self.line(format!("{} = load {}, ptr {}", x, ty, ptr));
                            parts.push(format!("{} {}", ty, x));
                        }
                        CParam::Regs(tys) => {
                            // the struct's bytes, read as its eightbytes
                            let v = self.arg_val(a, *t);
                            let lt = self.e.lty(*t);
                            let buf = self.alloca("[2 x i64]");
                            self.line(format!("store {} {}, ptr {}", lt, v, buf));
                            for (i, ty) in tys.iter().enumerate() {
                                let (gp, x) = (self.tmp(), self.tmp());
                                self.line(format!("{} = getelementptr i8, ptr {}, i64 {}", gp, buf, i * 8));
                                self.line(format!("{} = load {}, ptr {}", x, ty, gp));
                                parts.push(format!("{} {}", ty, x));
                            }
                        }
                        CParam::Scalar(at) => {
                            let v = self.arg_val(a, *t);
                            parts.push(format!("{} {}", at, v));
                        }
                    }
                }
                let call = format!("{}({})", target, parts.join(", "));
                let rlt = sig.ret.lty();
                let r = if rlt == "void" {
                    self.line(format!("call void {}", call));
                    String::new()
                } else {
                    let r = self.tmp();
                    self.line(format!("{} = call {} {}", r, rlt, call));
                    r
                };
                for t in &temps {
                    self.line(format!("call void @sg_free(ptr {})", t));
                }
                match &sig.ret {
                    CRet::Void => "0".into(),
                    CRet::Scalar(_) => r,
                    CRet::Sret(t) => {
                        let v = self.tmp();
                        self.line(format!("{} = load %T{}, ptr {}", v, t, sret.expect("sret slot")));
                        v
                    }
                    CRet::Regs(_) => {
                        // the registers' bytes, read back as the struct
                        let buf = self.alloca("[2 x i64]");
                        self.line(format!("store {} {}, ptr {}", rlt, r, buf));
                        let v = self.tmp();
                        let lt = self.e.lty(*ret);
                        self.line(format!("{} = load {}, ptr {}", v, lt, buf));
                        v
                    }
                    CRet::Text => {
                        // a copy of the C string; a null pointer stops the program
                        let la = self.loc_args(*loc);
                        let (g, n) = self.e.string_global(sym);
                        self.e.declare("declare void @sg_str_from_c(ptr, ptr, ptr, i64, ptr, i32, i32)".into());
                        self.out_str(|o| format!("call void @sg_str_from_c(ptr {}, ptr {}, ptr {}, i64 {}, {})", o, r, g, n, la))
                    }
                    CRet::OptFn => {
                        // Option<extern "C" fn>: None for a null pointer
                        let TyKind::Enum(vs) = self.e.ty(*ret).kind.clone() else { unreachable!("an Option") };
                        let ok = self.tmp();
                        self.line(format!("{} = icmp ne ptr {}, null", ok, r));
                        self.option(*ret, &ok, &r, vs[0].1[0])
                    }
                    CRet::OptText => {
                        // Option<String>: None for a null pointer
                        let ok = self.tmp();
                        self.line(format!("{} = icmp ne ptr {}, null", ok, r));
                        let s = self.alloca("%Str");
                        self.line(format!("store %Str zeroinitializer, ptr {}", s));
                        let (yes, done) = (self.bb(), self.bb());
                        self.line(format!("br i1 {}, label %{}, label %{}", ok, yes, done));
                        self.start(&yes);
                        self.e.declare("declare void @sg_str_from_c(ptr, ptr, ptr, i64, ptr, i32, i32)".into());
                        let la = self.loc_args(*loc);
                        self.line(format!("call void @sg_str_from_c(ptr {}, ptr {}, ptr null, i64 0, {})", s, r, la));
                        self.start(&done);
                        let v = self.tmp();
                        self.line(format!("{} = load %Str, ptr {}", v, s));
                        self.option(*ret, &ok, &v, T_STR)
                    }
                }
            }
            Rvalue::Op(op, args, loc) => self.op(op, args, *loc, dest),
        }
    }

    fn binop(&mut self, op: BinOp, t: TyId, x: &str, y: &str, loc: Loc) -> String {
        let r = self.tmp();
        if let Some(fb) = self.e.float_bits(t) {
            let ft = float_lty(fb);
            let s = match op {
                BinOp::Add => "fadd",
                BinOp::Sub => "fsub",
                BinOp::Mul => "fmul",
                BinOp::Div => "fdiv",
                BinOp::Rem => "frem",
                BinOp::Eq => "fcmp oeq",
                BinOp::Ne => "fcmp une",
                BinOp::Lt => "fcmp olt",
                BinOp::Le => "fcmp ole",
                BinOp::Gt => "fcmp ogt",
                BinOp::Ge => "fcmp oge",
                _ => "fadd",
            };
            self.line(format!("{} = {} {} {}, {}", r, s, ft, x, y));
            return r;
        }
        let Some(i) = self.e.int_info(t) else {
            // Bool and ()
            let lt = self.e.lty(t);
            let s = match op {
                BinOp::Eq => format!("icmp eq {} {}, {}", lt, x, y),
                BinOp::Ne => format!("icmp ne {} {}, {}", lt, x, y),
                BinOp::Lt => format!("icmp ult {} {}, {}", lt, x, y),
                BinOp::Le => format!("icmp ule {} {}, {}", lt, x, y),
                BinOp::Gt => format!("icmp ugt {} {}, {}", lt, x, y),
                BinOp::Ge => format!("icmp uge {} {}, {}", lt, x, y),
                BinOp::BitAnd => format!("and {} {}, {}", lt, x, y),
                BinOp::BitOr => format!("or {} {}, {}", lt, x, y),
                _ => format!("xor {} {}, {}", lt, x, y),
            };
            self.line(format!("{} = {}", r, s));
            return r;
        };
        let lt = i.lty();
        let sg = if i.signed { "s" } else { "u" };
        match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul => {
                let (name, sym) = match op {
                    BinOp::Add => ("add", "+"),
                    BinOp::Sub => ("sub", "-"),
                    _ => ("mul", "*"),
                };
                let f = format!("llvm.{}{}.with.overflow.{}", sg, name, lt);
                self.e.declare(format!("declare {{ {lt}, i1 }} @{f}({lt}, {lt})", lt = lt, f = f));
                let (pair, ov) = (self.tmp(), self.tmp());
                self.line(format!("{} = call {{ {lt}, i1 }} @{}({lt} {}, {lt} {})", pair, f, x, y, lt = lt));
                self.line(format!("{} = extractvalue {{ {}, i1 }} {}, 1", ov, lt, pair));
                self.check(&ov, &i.overflow(&format!("`{}`", sym)), loc);
                self.line(format!("{} = extractvalue {{ {}, i1 }} {}, 0", r, lt, pair));
            }
            BinOp::Div | BinOp::Rem => {
                let z = self.tmp();
                self.line(format!("{} = icmp eq {} {}, 0", z, lt, y));
                self.check(&z, if op == BinOp::Div { "division by zero" } else { "remainder by zero" }, loc);
                if i.signed {
                    let (m, n1, both) = (self.tmp(), self.tmp(), self.tmp());
                    self.line(format!("{} = icmp eq {} {}, {}", m, lt, x, i.range().0));
                    self.line(format!("{} = icmp eq {} {}, -1", n1, lt, y));
                    self.line(format!("{} = and i1 {}, {}", both, m, n1));
                    self.check(&both, &i.overflow(if op == BinOp::Div { "division" } else { "remainder" }), loc);
                }
                let inst = if op == BinOp::Div { "div" } else { "rem" };
                self.line(format!("{} = {}{} {} {}, {}", r, sg, inst, lt, x, y));
            }
            BinOp::Shl | BinOp::Shr => {
                let bad = self.tmp();
                self.line(format!("{} = icmp uge {} {}, {}", bad, lt, y, i.bits));
                self.check(&bad, &format!("shift amount must be between 0 and {}", i.bits - 1), loc);
                let inst = match (op, i.signed) {
                    (BinOp::Shl, _) => "shl",
                    (_, true) => "ashr",
                    _ => "lshr",
                };
                self.line(format!("{} = {} {} {}, {}", r, inst, lt, x, y));
            }
            BinOp::BitAnd => self.line(format!("{} = and {} {}, {}", r, lt, x, y)),
            BinOp::BitOr => self.line(format!("{} = or {} {}, {}", r, lt, x, y)),
            BinOp::BitXor => self.line(format!("{} = xor {} {}, {}", r, lt, x, y)),
            BinOp::Eq => self.line(format!("{} = icmp eq {} {}, {}", r, lt, x, y)),
            BinOp::Ne => self.line(format!("{} = icmp ne {} {}, {}", r, lt, x, y)),
            BinOp::Lt => self.line(format!("{} = icmp {}lt {} {}, {}", r, sg, lt, x, y)),
            BinOp::Le => self.line(format!("{} = icmp {}le {} {}, {}", r, sg, lt, x, y)),
            BinOp::Gt => self.line(format!("{} = icmp {}gt {} {}, {}", r, sg, lt, x, y)),
            BinOp::Ge => self.line(format!("{} = icmp {}ge {} {}, {}", r, sg, lt, x, y)),
        }
        r
    }

    /// Convert `x` from one number type to another. Integers convert exactly or stop the
    /// program; floats convert to integers by truncation toward zero, checked; integers convert
    /// to floats by rounding; a `Float` too large for `Float32` stops the program.
    ///
    /// With `try_it`, nothing stops the program: the result comes with an i1 that is false
    /// where the conversion would have failed (and the value is then meaningless).
    fn convert(&mut self, src: TyId, dst: TyId, x: &str, loc: Loc, try_it: bool) -> (String, String) {
        match (self.e.int_info(src), self.e.float_bits(src), self.e.int_info(dst), self.e.float_bits(dst)) {
            (Some(s), _, Some(d), _) => {
                let ((slo, shi), (dlo, dhi)) = (s.range(), d.range());
                let mut ok = "true".to_string();
                if slo < dlo || shi > dhi {
                    let wide = self.tmp();
                    self.line(format!("{} = {} {} {} to i128", wide, if s.signed { "sext" } else { "zext" }, s.lty(), x));
                    let (lo, hi, bad) = (self.tmp(), self.tmp(), self.tmp());
                    self.line(format!("{} = icmp slt i128 {}, {}", lo, wide, dlo));
                    self.line(format!("{} = icmp sgt i128 {}, {}", hi, wide, dhi));
                    self.line(format!("{} = or i1 {}, {}", bad, lo, hi));
                    if try_it {
                        let k = self.tmp();
                        self.line(format!("{} = xor i1 {}, true", k, bad));
                        ok = k;
                    } else {
                        let (no, fine) = (self.bb(), self.bb());
                        self.line(format!("br i1 {}, label %{}, label %{}", bad, no, fine));
                        self.start(&no);
                        let v64 = self.tmp();
                        self.line(format!("{} = trunc i128 {} to i64", v64, wide));
                        let la = self.loc_args(loc);
                        self.e.declare("declare void @sg_panic_int_conv(i64, i32, i32, ptr, i32, i32) noreturn".into());
                        self.line(format!("call void @sg_panic_int_conv(i64 {}, i32 {}, i32 {}, {})", v64, !s.signed as i32, d.code, la));
                        self.line("unreachable".into());
                        self.start(&fine);
                    }
                }
                (self.resize(x, s, d.bits), ok)
            }
            (Some(s), _, _, Some(db)) => {
                let r = self.tmp();
                self.line(format!("{} = {} {} {} to {}", r, if s.signed { "sitofp" } else { "uitofp" }, s.lty(), x, float_lty(db)));
                (r, "true".into())
            }
            (_, Some(sb), Some(d), _) => {
                let xd = if sb == 32 {
                    let w = self.tmp();
                    self.line(format!("{} = fpext float {} to double", w, x));
                    w
                } else {
                    x.to_string()
                };
                // truncate toward zero, then check the bounds (exact powers of two as doubles);
                // the ordered comparisons are false for NaN
                let (lo, hi) = d.range();
                let (t, a, b, ok) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = call double @llvm.trunc.f64(double {})", t, xd));
                self.line(format!("{} = fcmp oge double {}, {}", a, t, float_const(lo as f64, 64)));
                self.line(format!("{} = fcmp olt double {}, {}", b, t, float_const((hi + 1) as f64, 64)));
                self.line(format!("{} = and i1 {}, {}", ok, a, b));
                if !try_it {
                    let (no, fine) = (self.bb(), self.bb());
                    self.line(format!("br i1 {}, label %{}, label %{}", ok, fine, no));
                    self.start(&no);
                    let la = self.loc_args(loc);
                    self.e.declare("declare void @sg_panic_float_conv(double, i32, i32, ptr, i32, i32) noreturn".into());
                    self.line(format!("call void @sg_panic_float_conv(double {}, i32 {}, i32 {}, {})", xd, (sb == 32) as i32, d.code, la));
                    self.line("unreachable".into());
                    self.start(&fine);
                }
                let (raw, v) = (self.tmp(), self.tmp());
                self.line(format!("{} = {} double {} to {}", raw, if d.signed { "fptosi" } else { "fptoui" }, t, d.lty()));
                self.line(format!("{} = freeze {} {}", v, d.lty(), raw));
                (v, if try_it { ok } else { "true".into() })
            }
            (_, Some(sb), _, Some(db)) => {
                let r = self.tmp();
                if sb < db {
                    self.line(format!("{} = fpext float {} to double", r, x));
                    return (r, "true".into());
                }
                self.line(format!("{} = fptrunc double {} to float", r, x));
                // a finite value that becomes infinite does not fit
                self.e.declare("declare float @llvm.fabs.f32(float)".into());
                let (ra, inf, xa, fin, bad) = (self.tmp(), self.tmp(), self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = call float @llvm.fabs.f32(float {})", ra, r));
                self.line(format!("{} = fcmp oeq float {}, 0x7FF0000000000000", inf, ra));
                self.line(format!("{} = call double @llvm.fabs.f64(double {})", xa, x));
                self.line(format!("{} = fcmp one double {}, 0x7FF0000000000000", fin, xa));
                self.line(format!("{} = and i1 {}, {}", bad, inf, fin));
                if try_it {
                    let k = self.tmp();
                    self.line(format!("{} = xor i1 {}, true", k, bad));
                    return (r, k);
                }
                self.check(&bad, "this Float does not fit in `Float32` (whose largest value is about 3.4e38)", loc);
                (r, "true".into())
            }
            _ => (x.to_string(), "true".into()),
        }
    }

    /// Change the width of an integer of type `s` to `bits`, extending by its signedness.
    fn resize(&mut self, x: &str, s: IntInfo, bits: u32) -> String {
        if bits == s.bits {
            return x.to_string();
        }
        let r = self.tmp();
        if bits < s.bits {
            self.line(format!("{} = trunc {} {} to i{}", r, s.lty(), x, bits));
        } else {
            self.line(format!("{} = {} {} {} to i{}", r, if s.signed { "sext" } else { "zext" }, s.lty(), x, bits));
        }
        r
    }

    fn op(&mut self, op: &'a Op, args: &'a [Arg], loc: Loc, dest: TyId) -> String {
        match op {
            Op::Clone(t) => {
                let src = self.arg_ptr(&args[0], *t);
                let lt = self.e.lty(*t);
                let d = self.alloca(&lt);
                let g = self.e.need(Glue::Clone, *t);
                self.line(format!("call void {}(ptr {}, ptr {})", g, d, src));
                let r = self.tmp();
                self.line(format!("{} = load {}, ptr {}", r, lt, d));
                r
            }
            Op::Eq(t) => {
                let a = self.arg_ptr(&args[0], *t);
                let b = self.arg_ptr(&args[1], *t);
                let g = self.e.need(Glue::Eq, *t);
                let (x, r) = (self.tmp(), self.tmp());
                self.line(format!("{} = call i8 {}(ptr {}, ptr {})", x, g, a, b));
                self.line(format!("{} = trunc i8 {} to i1", r, x));
                r
            }
            Op::Compare(t, cmp) => {
                let a = self.arg_ptr(&args[0], *t);
                let b = self.arg_ptr(&args[1], *t);
                let g = self.e.need(Glue::Cmp, *t);
                let (x, r) = (self.tmp(), self.tmp());
                self.line(format!("{} = call i32 {}(ptr {}, ptr {})", x, g, a, b));
                let pred = match cmp {
                    BinOp::Lt => "slt",
                    BinOp::Le => "sle",
                    BinOp::Gt => "sgt",
                    _ => "sge",
                };
                self.line(format!("{} = icmp {} i32 {}, 0", r, pred, x));
                r
            }
            Op::Show(t, spec) => {
                let buf = self.arg_ptr(&args[0], T_STR);
                let v = self.arg_ptr(&args[1], *t);
                let g = self.e.need(Glue::Show, *t);
                let mode = match spec {
                    FSpec::Display => 0,
                    FSpec::Debug => 1,
                    FSpec::Fixed(n) => 100 + *n as i32,
                };
                self.line(format!("call void {}(ptr {}, ptr {}, i32 {})", g, buf, v, mode));
                "0".into()
            }
            Op::AppendLit(s) => {
                let buf = self.arg_ptr(&args[0], T_STR);
                if !s.is_empty() {
                    let (g, n) = self.e.string_global(s);
                    self.line(format!("call void @sg_str_append_raw(ptr {}, ptr {}, i64 {})", buf, g, n));
                }
                "0".into()
            }
            Op::Concat => {
                let a = self.arg_ptr(&args[0], T_STR);
                let b = self.arg_ptr(&args[1], T_STR);
                let out = self.alloca("%Str");
                self.line(format!("call void @sg_str_concat(ptr {}, ptr {}, ptr {})", out, a, b));
                let r = self.tmp();
                self.line(format!("{} = load %Str, ptr {}", r, out));
                r
            }
            Op::Print { newline, stderr } => {
                let s = self.arg_ptr(&args[0], T_STR);
                self.line(format!("call void @sg_print(ptr {}, i32 {}, i32 {})", s, *newline as i32, *stderr as i32));
                "0".into()
            }
            Op::Panic => {
                let s = self.arg_ptr(&args[0], T_STR);
                let la = self.loc_args(loc);
                self.line(format!("call void @sg_panic_str(ptr {}, {})", s, la));
                self.line("unreachable".into());
                self.e.zero(dest)
            }
            Op::Builtin(b, tys) => self.builtin(*b, tys, args, loc, dest),
        }
    }

    /// Look a key up in a map or set (receiver and key are the first two arguments): a pointer to
    /// the value (to the stored key for a set), or null.
    fn map_find(&mut self, tys: &[TyId], args: &'a [Arg]) -> String {
        let (k, v) = (tys[0], tys.get(1).copied());
        let m = self.arg_ptr(&args[0], T_UNIT);
        let kp = self.arg_ptr(&args[1], k);
        let (hash, eq) = self.e.key_fns(k);
        let (ks, vs) = (self.e.size(k).max(1), self.e.value_size(v));
        self.e.declare("declare ptr @sg_map_find(ptr, ptr, ptr, ptr, i64, i64)".into());
        let p = self.tmp();
        self.line(format!("{} = call ptr @sg_map_find(ptr {}, ptr {}, ptr {}, ptr {}, i64 {}, i64 {})", p, m, kp, hash, eq, ks, vs));
        p
    }

    /// The float type a shared float method works on: `Float`, or `Float32` when the receiver is
    /// one. Returns the type, its LLVM name and the intrinsic suffix.
    fn float_of(&self, tys: &[TyId]) -> (TyId, &'static str, &'static str) {
        match tys.first() {
            Some(t) if self.e.float_bits(*t) == Some(32) => (*t, "float", "f32"),
            _ => (T_FLOAT, "double", "f64"),
        }
    }

    fn out_str(&mut self, call: impl FnOnce(&str) -> String) -> String {
        let out = self.alloca("%Str");
        let c = call(&out);
        self.line(c);
        let r = self.tmp();
        self.line(format!("{} = load %Str, ptr {}", r, out));
        r
    }

    fn list_parts(&mut self, l: &str) -> (String, String, String) {
        let (dp, data, lp, len) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
        self.line(format!("{} = getelementptr %List, ptr {}, i32 0, i32 0", dp, l));
        self.line(format!("{} = load ptr, ptr {}", data, dp));
        self.line(format!("{} = getelementptr %List, ptr {}, i32 0, i32 1", lp, l));
        self.line(format!("{} = load i64, ptr {}", len, lp));
        (data, lp, len)
    }

    fn builtin(&mut self, b: Builtin, tys: &[TyId], args: &'a [Arg], loc: Loc, dest: TyId) -> String {
        use Builtin as B;
        let la = self.loc_args(loc);
        match b {
            // ----- Int and Float
            B::IntAbs => {
                let x = self.arg_val(&args[0], T_INT);
                let ov = self.tmp();
                self.line(format!("{} = icmp eq i64 {}, -9223372036854775808", ov, x));
                self.check(&ov, "integer overflow: abs of the smallest Int", loc);
                let (neg, n, r) = (self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = icmp slt i64 {}, 0", neg, x));
                self.line(format!("{} = sub i64 0, {}", n, x));
                self.line(format!("{} = select i1 {}, i64 {}, i64 {}", r, neg, n, x));
                r
            }
            B::IntPow => {
                let x = self.arg_val(&args[0], T_INT);
                let y = self.arg_val(&args[1], T_INT);
                let r = self.tmp();
                self.line(format!("{} = call i64 @sg_int_pow(i64 {}, i64 {}, {})", r, x, y, la));
                r
            }
            B::IntToFloat => {
                let x = self.arg_val(&args[0], T_INT);
                let r = self.tmp();
                self.line(format!("{} = sitofp i64 {} to double", r, x));
                r
            }
            B::IntMin | B::IntMax => {
                let x = self.arg_val(&args[0], T_INT);
                let y = self.arg_val(&args[1], T_INT);
                let (c, r) = (self.tmp(), self.tmp());
                self.line(format!("{} = icmp {} i64 {}, {}", c, if b == B::IntMin { "slt" } else { "sgt" }, x, y));
                self.line(format!("{} = select i1 {}, i64 {}, i64 {}", r, c, x, y));
                r
            }
            B::FloatAbs | B::FloatSqrt | B::FloatFloor | B::FloatCeil | B::FloatRound | B::FloatTrunc => {
                let (t, ft, sfx) = self.float_of(tys);
                let x = self.arg_val(&args[0], t);
                let name = match b {
                    B::FloatAbs => "fabs",
                    B::FloatSqrt => "sqrt",
                    B::FloatFloor => "floor",
                    B::FloatCeil => "ceil",
                    B::FloatRound => "round",
                    _ => "trunc",
                };
                self.e.declare(format!("declare {ft} @llvm.{}.{}({ft})", name, sfx, ft = ft));
                let r = self.tmp();
                self.line(format!("{} = call {ft} @llvm.{}.{}({ft} {})", r, name, sfx, x, ft = ft));
                r
            }
            B::FloatMin | B::FloatMax => {
                let (t, ft, sfx) = self.float_of(tys);
                let x = self.arg_val(&args[0], t);
                let y = self.arg_val(&args[1], t);
                let name = if b == B::FloatMin { "minnum" } else { "maxnum" };
                self.e.declare(format!("declare {ft} @llvm.{}.{}({ft}, {ft})", name, sfx, ft = ft));
                let r = self.tmp();
                self.line(format!("{} = call {ft} @llvm.{}.{}({ft} {}, {ft} {})", r, name, sfx, x, y, ft = ft));
                r
            }
            B::FloatSin | B::FloatCos | B::FloatTan | B::FloatAtan | B::FloatExp | B::FloatLn | B::FloatLog10 => {
                let x = self.arg_val(&args[0], T_FLOAT);
                let name = match b {
                    B::FloatSin => "sin",
                    B::FloatCos => "cos",
                    B::FloatTan => "tan",
                    B::FloatAtan => "atan",
                    B::FloatExp => "exp",
                    B::FloatLn => "log",
                    _ => "log10",
                };
                let r = self.tmp();
                self.line(format!("{} = call double @{}(double {})", r, name, x));
                r
            }
            B::FloatAtan2 | B::FloatPow => {
                let x = self.arg_val(&args[0], T_FLOAT);
                let y = self.arg_val(&args[1], T_FLOAT);
                let name = if b == B::FloatAtan2 { "atan2" } else { "pow" };
                let r = self.tmp();
                self.line(format!("{} = call double @{}(double {}, double {})", r, name, x, y));
                r
            }
            B::FloatToInt => {
                let x = self.arg_val(&args[0], T_FLOAT);
                let r = self.tmp();
                self.line(format!("{} = call i64 @sg_float_to_int(double {}, {})", r, x, la));
                r
            }
            B::FloatIsNan => {
                let (t, ft, _) = self.float_of(tys);
                let x = self.arg_val(&args[0], t);
                let r = self.tmp();
                self.line(format!("{} = fcmp uno {} {}, {}", r, ft, x, x));
                r
            }
            // ----- conversions and the sized integers
            B::NumTo(_) => {
                let src = tys[0];
                let x = self.arg_val(&args[0], src);
                self.convert(src, dest, &x, loc, false).0
            }
            B::NumTryTo(_) => {
                let src = tys[0];
                let TyKind::Enum(vs) = self.e.ty(dest).kind.clone() else { unreachable!("try_to returns an Option") };
                let target = vs[0].1[0];
                let x = self.arg_val(&args[0], src);
                let (v, ok) = self.convert(src, target, &x, loc, true);
                self.option(dest, &ok, &v, target)
            }
            B::NumWrappingAdd | B::NumWrappingSub | B::NumWrappingMul => {
                let t = tys[0];
                let lt = self.e.lty(t);
                let x = self.arg_val(&args[0], t);
                let y = self.arg_val(&args[1], t);
                let inst = match b {
                    B::NumWrappingAdd => "add",
                    B::NumWrappingSub => "sub",
                    _ => "mul",
                };
                let r = self.tmp();
                self.line(format!("{} = {} {} {}, {}", r, inst, lt, x, y));
                r
            }
            B::NumAbs => {
                let t = tys[0];
                let i = self.e.int_info(t).expect("abs of an integer");
                let lt = i.lty();
                let x = self.arg_val(&args[0], t);
                let ov = self.tmp();
                self.line(format!("{} = icmp eq {} {}, {}", ov, lt, x, i.range().0));
                self.check(&ov, &format!("integer overflow: abs of the smallest {}", i.name), loc);
                let (neg, n, r) = (self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = icmp slt {} {}, 0", neg, lt, x));
                self.line(format!("{} = sub {} 0, {}", n, lt, x));
                self.line(format!("{} = select i1 {}, {lt} {}, {lt} {}", r, neg, n, x, lt = lt));
                r
            }
            B::NumMin | B::NumMax => {
                let t = tys[0];
                let i = self.e.int_info(t).expect("min of integers");
                let lt = i.lty();
                let x = self.arg_val(&args[0], t);
                let y = self.arg_val(&args[1], t);
                let (c, r) = (self.tmp(), self.tmp());
                let pred = format!("{}{}", if i.signed { "s" } else { "u" }, if b == B::NumMin { "lt" } else { "gt" });
                self.line(format!("{} = icmp {} {} {}, {}", c, pred, lt, x, y));
                self.line(format!("{} = select i1 {}, {lt} {}, {lt} {}", r, c, x, y, lt = lt));
                r
            }
            B::NumPow => {
                let t = tys[0];
                let i = self.e.int_info(t).expect("pow of an integer");
                let x = self.arg_val(&args[0], t);
                let n = self.arg_val(&args[1], T_INT);
                let x64 = self.resize(&x, i, 64);
                self.e.declare("declare i64 @sg_num_pow(i64, i64, i32, ptr, i32, i32)".into());
                let v = self.tmp();
                self.line(format!("{} = call i64 @sg_num_pow(i64 {}, i64 {}, i32 {}, {})", v, x64, n, i.code, la));
                let wide = IntInfo { bits: 64, ..i };
                self.resize(&v, wide, i.bits)
            }
            // ----- String
            B::StrLen | B::StrIsEmpty => {
                let s = self.arg_ptr(&args[0], T_STR);
                let (lp, len) = (self.tmp(), self.tmp());
                self.line(format!("{} = getelementptr %Str, ptr {}, i32 0, i32 1", lp, s));
                self.line(format!("{} = load i64, ptr {}", len, lp));
                if b == B::StrLen {
                    return len;
                }
                let r = self.tmp();
                self.line(format!("{} = icmp eq i64 {}, 0", r, len));
                r
            }
            B::StrByte => {
                let s = self.arg_ptr(&args[0], T_STR);
                let i = self.arg_val(&args[1], T_INT);
                let r = self.tmp();
                self.line(format!("{} = call i64 @sg_str_byte(ptr {}, i64 {}, {})", r, s, i, la));
                r
            }
            B::StrSlice => {
                let s = self.arg_ptr(&args[0], T_STR);
                let a = self.arg_val(&args[1], T_INT);
                let c = self.arg_val(&args[2], T_INT);
                self.out_str(|o| format!("call void @sg_str_slice(ptr {}, ptr {}, i64 {}, i64 {}, {})", o, s, a, c, la))
            }
            B::StrContains | B::StrStartsWith | B::StrEndsWith => {
                let s = self.arg_ptr(&args[0], T_STR);
                let t = self.arg_ptr(&args[1], T_STR);
                let name = match b {
                    B::StrContains => "sg_str_contains",
                    B::StrStartsWith => "sg_str_starts_with",
                    _ => "sg_str_ends_with",
                };
                let (x, r) = (self.tmp(), self.tmp());
                self.line(format!("{} = call i8 @{}(ptr {}, ptr {})", x, name, s, t));
                self.line(format!("{} = trunc i8 {} to i1", r, x));
                r
            }
            B::StrFind => {
                let s = self.arg_ptr(&args[0], T_STR);
                let t = self.arg_ptr(&args[1], T_STR);
                let (x, ok) = (self.tmp(), self.tmp());
                self.line(format!("{} = call i64 @sg_str_find(ptr {}, ptr {})", x, s, t));
                self.line(format!("{} = icmp sge i64 {}, 0", ok, x));
                self.option(dest, &ok, &x, T_INT)
            }
            B::StrSplit | B::StrLines | B::StrSplitWhitespace => {
                let s = self.arg_ptr(&args[0], T_STR);
                let out = self.alloca("%List");
                if b == B::StrSplit {
                    let sep = self.arg_ptr(&args[1], T_STR);
                    self.line(format!("call void @sg_str_split(ptr {}, ptr {}, ptr {})", out, s, sep));
                } else if b == B::StrSplitWhitespace {
                    self.line(format!("call void @sg_str_split_whitespace(ptr {}, ptr {})", out, s));
                } else {
                    self.line(format!("call void @sg_str_lines(ptr {}, ptr {})", out, s));
                }
                let r = self.tmp();
                self.line(format!("{} = load %List, ptr {}", r, out));
                r
            }
            B::StrTrim | B::StrToUpper | B::StrToLower => {
                let s = self.arg_ptr(&args[0], T_STR);
                let name = match b {
                    B::StrTrim => "sg_str_trim",
                    B::StrToUpper => "sg_str_to_upper",
                    _ => "sg_str_to_lower",
                };
                self.out_str(|o| format!("call void @{}(ptr {}, ptr {})", name, o, s))
            }
            B::StrParseInt | B::StrParseFloat => {
                let s = self.arg_ptr(&args[0], T_STR);
                let (vt, lt, name) = if b == B::StrParseInt { (T_INT, "i64", "sg_str_parse_int") } else { (T_FLOAT, "double", "sg_str_parse_float") };
                let slot = self.alloca(lt);
                let (x, ok, v) = (self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = call i8 @{}(ptr {}, ptr {})", x, name, s, slot));
                self.line(format!("{} = trunc i8 {} to i1", ok, x));
                self.line(format!("{} = load {}, ptr {}", v, lt, slot));
                self.option(dest, &ok, &v, vt)
            }
            B::StrReplace => {
                let s = self.arg_ptr(&args[0], T_STR);
                let from = self.arg_ptr(&args[1], T_STR);
                let to = self.arg_ptr(&args[2], T_STR);
                self.out_str(|o| format!("call void @sg_str_replace(ptr {}, ptr {}, ptr {}, ptr {})", o, s, from, to))
            }
            B::StrRepeat => {
                let s = self.arg_ptr(&args[0], T_STR);
                let n = self.arg_val(&args[1], T_INT);
                self.out_str(|o| format!("call void @sg_str_repeat(ptr {}, ptr {}, i64 {}, {})", o, s, n, la))
            }
            B::StrPush => {
                let s = self.arg_ptr(&args[0], T_STR);
                let t = self.arg_ptr(&args[1], T_STR);
                self.line(format!("call void @sg_str_append(ptr {}, ptr {})", s, t));
                "0".into()
            }
            B::StrNew => "zeroinitializer".into(),
            B::StrWithCapacity => {
                let n = self.arg_val(&args[0], T_INT);
                self.e.declare("declare void @sg_str_with_capacity(ptr, i64, ptr, i32, i32)".into());
                self.out_str(|o| format!("call void @sg_str_with_capacity(ptr {}, i64 {}, {})", o, n, la))
            }
            B::StrPushByte => {
                let s = self.arg_ptr(&args[0], T_STR);
                let x = self.arg_val(&args[1], T_INT);
                self.e.declare("declare void @sg_str_push_byte(ptr, i64, ptr, i32, i32)".into());
                self.line(format!("call void @sg_str_push_byte(ptr {}, i64 {}, {})", s, x, la));
                "0".into()
            }
            B::EnvVar => {
                let n = self.arg_ptr(&args[0], T_STR);
                let s = self.alloca("%Str");
                self.e.declare("declare i8 @sg_env_var(ptr, ptr)".into());
                let (x, ok, v) = (self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = call i8 @sg_env_var(ptr {}, ptr {})", x, s, n));
                self.line(format!("{} = trunc i8 {} to i1", ok, x));
                self.line(format!("{} = load %Str, ptr {}", v, s));
                self.option(dest, &ok, &v, T_STR)
            }
            B::ListExtend => {
                let el = tys[0];
                let lt = self.e.p.types.iter().position(|t| t.kind == TyKind::List(el)).expect("the list type is interned") as TyId;
                let l = self.arg_ptr(&args[0], lt);
                let o = self.arg_ptr(&args[1], lt);
                let sz = self.e.size(el).max(1);
                self.e.declare("declare void @sg_list_extend(ptr, ptr, i64)".into());
                self.line(format!("call void @sg_list_extend(ptr {}, ptr {}, i64 {})", l, o, sz));
                "0".into()
            }
            B::StrFromByte => {
                let x = self.arg_val(&args[0], T_INT);
                self.out_str(|o| format!("call void @sg_str_from_byte(ptr {}, i64 {}, {})", o, x, la))
            }
            // ----- List
            B::ListLen | B::ListIsEmpty => {
                let l = self.arg_ptr(&args[0], T_UNIT);
                let (lp, len) = (self.tmp(), self.tmp());
                self.line(format!("{} = getelementptr %List, ptr {}, i32 0, i32 1", lp, l));
                self.line(format!("{} = load i64, ptr {}", len, lp));
                if b == B::ListLen {
                    return len;
                }
                let r = self.tmp();
                self.line(format!("{} = icmp eq i64 {}, 0", r, len));
                r
            }
            B::ListPush => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let v = self.arg_val(&args[1], el);
                let sz = self.e.size(el).max(1);
                // The common append path already has room. Keep the growth routine
                // out of that path so LLVM can optimize geometry/number buffer loops.
                // Reload the data pointer after growth: realloc may have moved it.
                let (lp, cp, len, cap, full) =
                    (self.tmp(), self.tmp(), self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = getelementptr %List, ptr {}, i32 0, i32 1", lp, l));
                self.line(format!("{} = getelementptr %List, ptr {}, i32 0, i32 2", cp, l));
                self.line(format!("{} = load i64, ptr {}", len, lp));
                self.line(format!("{} = load i64, ptr {}", cap, cp));
                self.line(format!("{} = icmp uge i64 {}, {}", full, len, cap));
                let (grow, ready) = (self.bb(), self.bb());
                self.line(format!("br i1 {}, label %{}, label %{}", full, grow, ready));
                self.start(&grow);
                self.line(format!("call void @sg_list_reserve(ptr {}, i64 1, i64 {})", l, sz));
                self.line(format!("br label %{}", ready));
                self.start(&ready);
                let (data, lp, len) = self.list_parts(&l);
                let elt = self.e.lty(el);
                let (a, n) = (self.tmp(), self.tmp());
                self.line(format!("{} = getelementptr {}, ptr {}, i64 {}", a, elt, data, len));
                self.line(format!("store {} {}, ptr {}", elt, v, a));
                self.line(format!("{} = add i64 {}, 1", n, len));
                self.line(format!("store i64 {}, ptr {}", n, lp));
                "0".into()
            }
            B::ListPop => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let (data, lp, len) = self.list_parts(&l);
                let lt = self.e.lty(dest);
                let slot = self.alloca(&lt);
                let (empty, some, none, done) = (self.tmp(), self.bb(), self.bb(), self.bb());
                self.line(format!("{} = icmp eq i64 {}, 0", empty, len));
                self.line(format!("br i1 {}, label %{}, label %{}", empty, none, some));
                self.start(&none);
                let tp = self.tmp();
                self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 0", tp, lt, slot));
                self.line(format!("store i32 1, ptr {}", tp));
                self.line(format!("br label %{}", done));
                self.start(&some);
                let (n, a, v) = (self.tmp(), self.tmp(), self.tmp());
                let elt = self.e.lty(el);
                self.line(format!("{} = sub i64 {}, 1", n, len));
                self.line(format!("store i64 {}, ptr {}", n, lp));
                self.line(format!("{} = getelementptr {}, ptr {}, i64 {}", a, elt, data, n));
                self.line(format!("{} = load {}, ptr {}", v, elt, a));
                let r = self.option(dest, "true", &v, el);
                self.line(format!("store {} {}, ptr {}", lt, r, slot));
                self.line(format!("br label %{}", done));
                self.start(&done);
                let out = self.tmp();
                self.line(format!("{} = load {}, ptr {}", out, lt, slot));
                out
            }
            B::ListInsert => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let i = self.arg_val(&args[1], T_INT);
                let v = self.arg_val(&args[2], el);
                let sz = self.e.size(el).max(1);
                let slot = self.tmp();
                self.line(format!("{} = call ptr @sg_list_insert_slot(ptr {}, i64 {}, i64 {}, {})", slot, l, i, sz, la));
                let elt = self.e.lty(el);
                self.line(format!("store {} {}, ptr {}", elt, v, slot));
                "0".into()
            }
            B::ListRemove => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let i = self.arg_val(&args[1], T_INT);
                let elt = self.e.lty(el);
                let out = self.alloca(&elt);
                let sz = self.e.size(el).max(1);
                self.line(format!("call void @sg_list_remove_slot(ptr {}, i64 {}, ptr {}, i64 {}, {})", l, i, out, sz, la));
                let r = self.tmp();
                self.line(format!("{} = load {}, ptr {}", r, elt, out));
                r
            }
            B::ListClear => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let d = if self.e.ty(el).needs_drop { self.e.need(Glue::Drop, el) } else { "null".into() };
                let sz = self.e.size(el).max(1);
                self.line(format!("call void @sg_list_clear(ptr {}, i64 {}, ptr {})", l, sz, d));
                "0".into()
            }
            B::ListContains | B::ListIndexOf => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let x = self.arg_ptr(&args[1], el);
                let g = self.e.need(Glue::Eq, el);
                let sz = self.e.size(el).max(1);
                let r = self.tmp();
                self.line(format!("{} = call i64 @sg_list_index_of(ptr {}, ptr {}, i64 {}, ptr {})", r, l, x, sz, g));
                let ok = self.tmp();
                self.line(format!("{} = icmp sge i64 {}, 0", ok, r));
                if b == B::ListContains {
                    return ok;
                }
                self.option(dest, &ok, &r, T_INT)
            }
            B::ListMin | B::ListMax => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let g = self.e.need(Glue::Cmp, el);
                let sz = self.e.size(el).max(1);
                self.e.declare("declare i64 @sg_list_extreme(ptr, i64, ptr, i32)".into());
                let i = self.tmp();
                self.line(format!("{} = call i64 @sg_list_extreme(ptr {}, i64 {}, ptr {}, i32 {})", i, l, sz, g, (b == B::ListMax) as i32));
                let ok = self.tmp();
                self.line(format!("{} = icmp sge i64 {}, 0", ok, i));
                let elt = self.e.lty(el);
                let slot = self.alloca(&elt);
                let (some, done) = (self.bb(), self.bb());
                self.line(format!("br i1 {}, label %{}, label %{}", ok, some, done));
                self.start(&some);
                let (data, _, _) = self.list_parts(&l);
                let a = self.tmp();
                self.line(format!("{} = getelementptr {}, ptr {}, i64 {}", a, elt, data, i));
                if self.e.ty(el).needs_drop {
                    let c = self.e.need(Glue::Clone, el);
                    self.line(format!("call void {}(ptr {}, ptr {})", c, slot, a));
                } else {
                    let v = self.tmp();
                    self.line(format!("{} = load {}, ptr {}", v, elt, a));
                    self.line(format!("store {} {}, ptr {}", elt, v, slot));
                }
                self.line(format!("br label %{}", done));
                self.start(&done);
                let v = self.tmp();
                self.line(format!("{} = load {}, ptr {}", v, elt, slot));
                self.option(dest, &ok, &v, el)
            }
            B::ListMap | B::ListFilter => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let out = self.alloca("%List");
                let sz = self.e.size(el).max(1);
                if b == B::ListMap {
                    let u = tys[1];
                    let fty = self.e.p.types.iter().position(|t| matches!(&t.kind, TyKind::Fn(ps, r) if ps.as_slice() == [el] && *r == u)).expect("map's function type is interned") as TyId;
                    let fp = self.arg_val(&args[1], fty);
                    let thunk = self.e.map_thunk(el, u);
                    let usz = self.e.size(u).max(1);
                    self.e.declare("declare void @sg_list_map(ptr, ptr, i64, i64, ptr, ptr)".into());
                    self.line(format!("call void @sg_list_map(ptr {}, ptr {}, i64 {}, i64 {}, ptr {}, ptr {})", out, l, sz, usz, thunk, fp));
                } else {
                    let fty = self.e.find_fn_type(&[el], |k| matches!(k, TyKind::Bool));
                    let fp = self.arg_val(&args[1], fty);
                    let thunk = self.e.keep_thunk(el);
                    let c = if self.e.ty(el).needs_drop { self.e.need(Glue::Clone, el) } else { "null".into() };
                    self.e.declare("declare void @sg_list_filter(ptr, ptr, i64, ptr, ptr, ptr)".into());
                    self.line(format!("call void @sg_list_filter(ptr {}, ptr {}, i64 {}, ptr {}, ptr {}, ptr {})", out, l, sz, thunk, fp, c));
                }
                let r = self.tmp();
                self.line(format!("{} = load %List, ptr {}", r, out));
                r
            }
            B::ListSortBy => {
                // the runtime's stable merge sort, asking `before(right, left)` through a small
                // function that passes two elements the way a Sigra function takes them
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let fty = self.e.fn_type_of(el);
                let fp = self.arg_val(&args[1], fty);
                let thunk = self.e.sort_by_thunk(el);
                let sz = self.e.size(el).max(1);
                self.e.declare("declare void @sg_list_sort_by(ptr, i64, ptr, ptr)".into());
                self.line(format!("call void @sg_list_sort_by(ptr {}, i64 {}, ptr {}, ptr {})", l, sz, thunk, fp));
                "0".into()
            }
            B::ListSum => {
                let l = self.arg_ptr(&args[0], T_UNIT);
                let r = self.tmp();
                if self.e.lty(tys[0]) == "double" {
                    self.line(format!("{} = call double @sg_list_sum_float(ptr {})", r, l));
                } else {
                    self.line(format!("{} = call i64 @sg_list_sum_int(ptr {}, {})", r, l, la));
                }
                r
            }
            B::ListTakeLast => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let (data, lp, len) = self.list_parts(&l);
                let (n, a, v) = (self.tmp(), self.tmp(), self.tmp());
                let elt = self.e.lty(el);
                self.line(format!("{} = sub i64 {}, 1", n, len));
                self.line(format!("store i64 {}, ptr {}", n, lp));
                self.line(format!("{} = getelementptr {}, ptr {}, i64 {}", a, elt, data, n));
                self.line(format!("{} = load {}, ptr {}", v, elt, a));
                v
            }
            B::ListReverse => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let sz = self.e.size(el).max(1);
                self.line(format!("call void @sg_list_reverse(ptr {}, i64 {})", l, sz));
                "0".into()
            }
            B::ListSort => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                // the runtime has a sort for each `Ord` type, with the comparison inlined
                let special = match &self.e.ty(el).kind {
                    TyKind::Int => Some("i64"),
                    TyKind::Float => Some("f64"),
                    TyKind::Bool => Some("u8"),
                    TyKind::Str => Some("str"),
                    TyKind::Prim(p) => Some(match p {
                        Prim::I8 => "i8",
                        Prim::I16 => "i16",
                        Prim::I32 => "i32",
                        Prim::U8 => "u8",
                        Prim::U16 => "u16",
                        Prim::U32 => "u32",
                        Prim::U64 => "u64",
                        Prim::F32 => "f32",
                    }),
                    _ => None,
                };
                match special {
                    Some(name) => {
                        self.e.declare(format!("declare void @sg_sort_{}(ptr)", name));
                        self.line(format!("call void @sg_sort_{}(ptr {})", name, l));
                    }
                    None => {
                        let g = self.e.need(Glue::Cmp, el);
                        let sz = self.e.size(el).max(1);
                        self.line(format!("call void @sg_list_sort(ptr {}, i64 {}, ptr {})", l, sz, g));
                    }
                }
                "0".into()
            }
            B::ListSwap => {
                let el = tys[0];
                let l = self.arg_ptr(&args[0], T_UNIT);
                let i = self.arg_val(&args[1], T_INT);
                let j = self.arg_val(&args[2], T_INT);
                let sz = self.e.size(el).max(1);
                self.line(format!("call void @sg_list_swap(ptr {}, i64 {}, i64 {}, i64 {}, {})", l, i, j, sz, la));
                "0".into()
            }
            B::ListJoin => {
                let l = self.arg_ptr(&args[0], T_UNIT);
                let sep = self.arg_ptr(&args[1], T_STR);
                self.out_str(|o| format!("call void @sg_list_join(ptr {}, ptr {}, ptr {})", o, l, sep))
            }
            B::ListNew => "zeroinitializer".into(),
            B::ListWithCapacity | B::ListFilled => {
                let el = tys[0];
                let n = self.arg_val(&args[0], T_INT);
                let sz = self.e.size(el).max(1);
                let out = self.alloca("%List");
                if b == B::ListWithCapacity {
                    self.line(format!("call void @sg_list_with_capacity(ptr {}, i64 {}, i64 {}, {})", out, n, sz, la));
                } else {
                    let x = self.arg_ptr(&args[1], el);
                    let c = if self.e.ty(el).needs_drop { self.e.need(Glue::Clone, el) } else { "null".into() };
                    self.line(format!("call void @sg_list_filled(ptr {}, i64 {}, ptr {}, i64 {}, ptr {}, {})", out, n, x, sz, c, la));
                }
                let r = self.tmp();
                self.line(format!("{} = load %List, ptr {}", r, out));
                r
            }
            // ----- console, environment, clock, process
            B::ReadLine => {
                let s = self.alloca("%Str");
                let (x, ok, v) = (self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = call i8 @sg_read_line(ptr {})", x, s));
                self.line(format!("{} = trunc i8 {} to i1", ok, x));
                self.line(format!("{} = load %Str, ptr {}", v, s));
                self.option(dest, &ok, &v, T_STR)
            }
            B::Args => {
                let out = self.alloca("%List");
                self.line(format!("call void @sg_args(ptr {})", out));
                let r = self.tmp();
                self.line(format!("{} = load %List, ptr {}", r, out));
                r
            }
            B::ClockNs => {
                let r = self.tmp();
                self.line(format!("{} = call i64 @sg_clock_ns()", r));
                r
            }
            B::UnixTimeNs => {
                self.e.declare("declare i64 @sg_unix_time_ns()".into());
                let r = self.tmp();
                self.line(format!("{} = call i64 @sg_unix_time_ns()", r));
                r
            }
            // ----- Ptr<T>: raw pointers (the type checker keeps reads and writes in `unsafe`)
            B::PtrNull => "null".into(),
            B::PtrIsNull | B::FnIsNull => {
                let p = self.arg_val(&args[0], dest);
                let r = self.tmp();
                self.line(format!("{} = icmp eq ptr {}, null", r, p));
                r
            }
            B::PtrOffset | B::PtrReadAt | B::PtrWriteAt | B::PtrRead | B::PtrWrite => {
                let el = tys[0];
                let elt = self.e.lty(el);
                let p = self.arg_val(&args[0], T_INT);
                // the address of element `i`, for the operations that take one
                let at = match b {
                    B::PtrOffset | B::PtrReadAt | B::PtrWriteAt => {
                        let i = self.arg_val(&args[1], T_INT);
                        let a = self.tmp();
                        self.line(format!("{} = getelementptr {}, ptr {}, i64 {}", a, elt, p, i));
                        a
                    }
                    _ => p,
                };
                match b {
                    B::PtrOffset => at,
                    B::PtrRead | B::PtrReadAt => {
                        let r = self.tmp();
                        self.line(format!("{} = load {}, ptr {}", r, elt, at));
                        r
                    }
                    _ => {
                        let vi = if b == B::PtrWrite { 1 } else { 2 };
                        let v = self.arg_val(&args[vi], el);
                        self.line(format!("store {} {}, ptr {}", elt, v, at));
                        "0".into()
                    }
                }
            }
            B::PtrReadString => {
                let p = self.arg_val(&args[0], T_INT);
                self.e.declare("declare void @sg_str_from_cptr(ptr, ptr, ptr, i32, i32)".into());
                self.out_str(|o| format!("call void @sg_str_from_cptr(ptr {}, ptr {}, {})", o, p, la))
            }
            // ----- Map and Set (a set is a map whose values have size 0)
            B::MapNew => "zeroinitializer".into(),
            B::MapLen | B::MapIsEmpty => {
                let m = self.arg_ptr(&args[0], T_UNIT);
                let (lp, len) = (self.tmp(), self.tmp());
                self.line(format!("{} = getelementptr %Map, ptr {}, i32 0, i32 1", lp, m));
                self.line(format!("{} = load i64, ptr {}", len, lp));
                if b == B::MapLen {
                    return len;
                }
                let r = self.tmp();
                self.line(format!("{} = icmp eq i64 {}, 0", r, len));
                r
            }
            B::MapClear => {
                let (k, v) = (tys[0], tys.get(1).copied());
                let m = self.arg_ptr(&args[0], T_UNIT);
                let kd = self.e.drop_fn(k);
                let vd = v.map_or("null".to_string(), |v| self.e.drop_fn(v));
                let (ks, vs) = (self.e.size(k).max(1), self.e.value_size(v));
                self.e.declare("declare void @sg_map_clear(ptr, ptr, ptr, i64, i64)".into());
                self.line(format!("call void @sg_map_clear(ptr {}, ptr {}, ptr {}, i64 {}, i64 {})", m, kd, vd, ks, vs));
                "0".into()
            }
            B::MapContains => {
                let p = self.map_find(tys, args);
                let r = self.tmp();
                self.line(format!("{} = icmp ne ptr {}, null", r, p));
                r
            }
            B::MapGet | B::MapGetOr => {
                let vt = tys[1];
                let p = self.map_find(tys, args);
                let vlt = self.e.lty(vt);
                let slot = self.alloca(&vlt);
                let found = self.tmp();
                self.line(format!("{} = icmp ne ptr {}, null", found, p));
                let default = if b == B::MapGetOr { Some(self.arg_val(&args[2], vt)) } else { None };
                let (yes, no) = (self.bb(), self.bb());
                self.line(format!("br i1 {}, label %{}, label %{}", found, yes, no));
                self.start(&yes);
                // a copy of the stored value; an unused default is dropped
                if self.e.ty(vt).needs_drop {
                    let c = self.e.need(Glue::Clone, vt);
                    self.line(format!("call void {}(ptr {}, ptr {})", c, slot, p));
                    if let Some(d) = &default {
                        let dp = self.alloca(&vlt);
                        self.line(format!("store {} {}, ptr {}", vlt, d, dp));
                        let g = self.e.need(Glue::Drop, vt);
                        self.line(format!("call void {}(ptr {})", g, dp));
                    }
                } else {
                    let x = self.tmp();
                    self.line(format!("{} = load {}, ptr {}", x, vlt, p));
                    self.line(format!("store {} {}, ptr {}", vlt, x, slot));
                }
                let done = self.bb();
                self.line(format!("br label %{}", done));
                self.start(&no);
                match &default {
                    Some(d) => self.line(format!("store {} {}, ptr {}", vlt, d, slot)),
                    None => self.line(format!("store {} zeroinitializer, ptr {}", vlt, slot)),
                }
                self.start(&done);
                let v = self.tmp();
                self.line(format!("{} = load {}, ptr {}", v, vlt, slot));
                if b == B::MapGetOr {
                    return v;
                }
                self.option(dest, &found, &v, vt)
            }
            B::MapInsert | B::MapSet => {
                let (k, vt) = (tys[0], tys[1]);
                let m = self.arg_ptr(&args[0], T_UNIT);
                let kp = self.arg_ptr(&args[1], k);
                let vp = self.arg_ptr(&args[2], vt);
                let (hash, eq) = self.e.key_fns(k);
                let kd = self.e.drop_fn(k);
                let (ks, vs) = (self.e.size(k).max(1), self.e.value_size(Some(vt)));
                let vlt = self.e.lty(vt);
                let old = self.alloca(&vlt);
                self.e.declare("declare i8 @sg_map_insert(ptr, ptr, ptr, ptr, ptr, ptr, i64, i64, ptr)".into());
                let (x, replaced) = (self.tmp(), self.tmp());
                self.line(format!("{} = call i8 @sg_map_insert(ptr {}, ptr {}, ptr {}, ptr {}, ptr {}, ptr {}, i64 {}, i64 {}, ptr {})", x, m, kp, vp, hash, eq, kd, ks, vs, old));
                self.line(format!("{} = trunc i8 {} to i1", replaced, x));
                if b == B::MapSet {
                    // `m[key] = value`: a replaced value is dropped
                    if self.e.ty(vt).needs_drop {
                        let (yes, done) = (self.bb(), self.bb());
                        self.line(format!("br i1 {}, label %{}, label %{}", replaced, yes, done));
                        self.start(&yes);
                        let g = self.e.need(Glue::Drop, vt);
                        self.line(format!("call void {}(ptr {})", g, old));
                        self.start(&done);
                    }
                    return "0".into();
                }
                let v = self.tmp();
                self.line(format!("{} = load {}, ptr {}", v, vlt, old));
                self.option(dest, &replaced, &v, vt)
            }
            B::MapRemove => {
                let (k, vt) = (tys[0], tys[1]);
                let m = self.arg_ptr(&args[0], T_UNIT);
                let kp = self.arg_ptr(&args[1], k);
                let (hash, eq) = self.e.key_fns(k);
                let kd = self.e.drop_fn(k);
                let (ks, vs) = (self.e.size(k).max(1), self.e.value_size(Some(vt)));
                let vlt = self.e.lty(vt);
                let out = self.alloca(&vlt);
                self.e.declare("declare i8 @sg_map_remove(ptr, ptr, ptr, ptr, ptr, i64, i64, ptr)".into());
                let (x, ok, v) = (self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = call i8 @sg_map_remove(ptr {}, ptr {}, ptr {}, ptr {}, ptr {}, i64 {}, i64 {}, ptr {})", x, m, kp, hash, eq, kd, ks, vs, out));
                self.line(format!("{} = trunc i8 {} to i1", ok, x));
                self.line(format!("{} = load {}, ptr {}", v, vlt, out));
                self.option(dest, &ok, &v, vt)
            }
            B::SetInsert | B::SetRemove => {
                let k = tys[0];
                let m = self.arg_ptr(&args[0], T_UNIT);
                let kp = self.arg_ptr(&args[1], k);
                let (hash, eq) = self.e.key_fns(k);
                let kd = self.e.drop_fn(k);
                let ks = self.e.size(k).max(1);
                let x = self.tmp();
                if b == B::SetInsert {
                    self.e.declare("declare i8 @sg_map_insert(ptr, ptr, ptr, ptr, ptr, ptr, i64, i64, ptr)".into());
                    self.line(format!("{} = call i8 @sg_map_insert(ptr {}, ptr {}, ptr null, ptr {}, ptr {}, ptr {}, i64 {}, i64 0, ptr null)", x, m, kp, hash, eq, kd, ks));
                    // true when the value was not there before
                    let r = self.tmp();
                    self.line(format!("{} = icmp eq i8 {}, 0", r, x));
                    return r;
                }
                self.e.declare("declare i8 @sg_map_remove(ptr, ptr, ptr, ptr, ptr, i64, i64, ptr)".into());
                self.line(format!("{} = call i8 @sg_map_remove(ptr {}, ptr {}, ptr {}, ptr {}, ptr {}, i64 {}, i64 0, ptr null)", x, m, kp, hash, eq, kd, ks));
                let r = self.tmp();
                self.line(format!("{} = trunc i8 {} to i1", r, x));
                r
            }
            B::MapKeys | B::MapValues | B::SetToList => {
                let (k, v) = (tys[0], tys.get(1).copied());
                let m = self.arg_ptr(&args[0], T_UNIT);
                let values = b == B::MapValues;
                let c = if values { self.e.clone_fn(v.expect("a map")) } else { self.e.clone_fn(k) };
                let (ks, vs) = (self.e.size(k).max(1), self.e.value_size(v));
                let out = self.alloca("%List");
                self.e.declare("declare void @sg_map_list(ptr, ptr, ptr, i64, i64, i32)".into());
                self.line(format!("call void @sg_map_list(ptr {}, ptr {}, ptr {}, i64 {}, i64 {}, i32 {})", out, m, c, ks, vs, values as i32));
                let r = self.tmp();
                self.line(format!("{} = load %List, ptr {}", r, out));
                r
            }
            // ----- files
            B::ReadFile | B::ListDir => {
                let p = self.arg_ptr(&args[0], T_STR);
                let (vt, name) = if b == B::ReadFile { ("%Str", "sg_read_file") } else { ("%List", "sg_list_dir") };
                let (out, err) = (self.alloca(vt), self.alloca("%Str"));
                let (x, ok, v, e) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
                self.e.declare(format!("declare i8 @{}(ptr, ptr, ptr)", name));
                self.line(format!("{} = call i8 @{}(ptr {}, ptr {}, ptr {})", x, name, out, err, p));
                self.line(format!("{} = trunc i8 {} to i1", ok, x));
                self.line(format!("{} = load {}, ptr {}", v, vt, out));
                self.line(format!("{} = load %Str, ptr {}", e, err));
                let TyKind::Enum(vs) = self.e.ty(dest).kind.clone() else { unreachable!("a Result") };
                self.result(dest, &ok, &v, vs[0].1[0], &e)
            }
            B::WriteFile | B::AppendFile | B::DeleteFile | B::CreateDir => {
                let p = self.arg_ptr(&args[0], T_STR);
                let err = self.alloca("%Str");
                let (x, ok, e) = (self.tmp(), self.tmp(), self.tmp());
                match b {
                    B::WriteFile | B::AppendFile => {
                        let t = self.arg_ptr(&args[1], T_STR);
                        self.e.declare("declare i8 @sg_write_file(ptr, ptr, ptr, i32)".into());
                        self.line(format!("{} = call i8 @sg_write_file(ptr {}, ptr {}, ptr {}, i32 {})", x, err, p, t, (b == B::AppendFile) as i32));
                    }
                    _ => {
                        let name = if b == B::DeleteFile { "sg_delete_file" } else { "sg_create_dir" };
                        self.e.declare(format!("declare i8 @{}(ptr, ptr)", name));
                        self.line(format!("{} = call i8 @{}(ptr {}, ptr {})", x, name, err, p));
                    }
                }
                self.line(format!("{} = trunc i8 {} to i1", ok, x));
                self.line(format!("{} = load %Str, ptr {}", e, err));
                self.result(dest, &ok, "0", T_UNIT, &e)
            }
            B::FileExists => {
                let p = self.arg_ptr(&args[0], T_STR);
                self.e.declare("declare i8 @sg_file_exists(ptr)".into());
                let (x, r) = (self.tmp(), self.tmp());
                self.line(format!("{} = call i8 @sg_file_exists(ptr {})", x, p));
                self.line(format!("{} = trunc i8 {} to i1", r, x));
                r
            }
            // ----- networking
            B::NetListen | B::NetConnect => {
                let h = self.arg_ptr(&args[0], T_STR);
                let port = self.arg_val(&args[1], T_INT);
                let name = if b == B::NetListen { "sg_net_listen" } else { "sg_net_connect" };
                let (out, err) = (self.alloca("i64"), self.alloca("%Str"));
                let (x, ok, v, e) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
                self.e.declare(format!("declare i8 @{}(ptr, ptr, ptr, i64)", name));
                self.line(format!("{} = call i8 @{}(ptr {}, ptr {}, ptr {}, i64 {})", x, name, out, err, h, port));
                self.line(format!("{} = trunc i8 {} to i1", ok, x));
                self.line(format!("{} = load i64, ptr {}", v, out));
                self.line(format!("{} = load %Str, ptr {}", e, err));
                self.result(dest, &ok, &v, T_INT, &e)
            }
            B::NetAccept => {
                let fd = self.arg_val(&args[0], T_INT);
                let (out, err) = (self.alloca("i64"), self.alloca("%Str"));
                let (x, ok, v, e) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
                self.e.declare("declare i8 @sg_net_accept(ptr, ptr, i64)".into());
                self.line(format!("{} = call i8 @sg_net_accept(ptr {}, ptr {}, i64 {})", x, out, err, fd));
                self.line(format!("{} = trunc i8 {} to i1", ok, x));
                self.line(format!("{} = load i64, ptr {}", v, out));
                self.line(format!("{} = load %Str, ptr {}", e, err));
                self.result(dest, &ok, &v, T_INT, &e)
            }
            B::NetRead => {
                let fd = self.arg_val(&args[0], T_INT);
                let maxb = self.arg_val(&args[1], T_INT);
                let (out, err) = (self.alloca("%Str"), self.alloca("%Str"));
                let (x, ok, v, e) = (self.tmp(), self.tmp(), self.tmp(), self.tmp());
                self.e.declare("declare i8 @sg_net_read(ptr, ptr, i64, i64)".into());
                self.line(format!("{} = call i8 @sg_net_read(ptr {}, ptr {}, i64 {}, i64 {})", x, out, err, fd, maxb));
                self.line(format!("{} = trunc i8 {} to i1", ok, x));
                self.line(format!("{} = load %Str, ptr {}", v, out));
                self.line(format!("{} = load %Str, ptr {}", e, err));
                self.result(dest, &ok, &v, T_STR, &e)
            }
            B::NetWrite => {
                let fd = self.arg_val(&args[0], T_INT);
                let data = self.arg_ptr(&args[1], T_STR);
                let err = self.alloca("%Str");
                let (x, ok, e) = (self.tmp(), self.tmp(), self.tmp());
                self.e.declare("declare i8 @sg_net_write(ptr, i64, ptr)".into());
                self.line(format!("{} = call i8 @sg_net_write(ptr {}, i64 {}, ptr {})", x, err, fd, data));
                self.line(format!("{} = trunc i8 {} to i1", ok, x));
                self.line(format!("{} = load %Str, ptr {}", e, err));
                self.result(dest, &ok, "0", T_UNIT, &e)
            }
            B::NetClose => {
                let fd = self.arg_val(&args[0], T_INT);
                self.e.declare("declare void @sg_net_close(i64)".into());
                self.line(format!("call void @sg_net_close(i64 {})", fd));
                "0".into()
            }
            B::Exit => {
                let c = self.arg_val(&args[0], T_INT);
                self.line(format!("call void @sg_exit(i64 {})", c));
                self.line("unreachable".into());
                self.e.zero(dest)
            }
            // handled during lowering
            B::Print | B::Println | B::Eprint | B::Eprintln | B::Panic | B::Assert | B::Clone | B::ToString | B::OptUnwrap | B::OptExpect | B::ResUnwrap | B::ResExpect => self.e.zero(dest),
        }
    }

    // ----- glue helpers --------------------------------------------------------------------

    fn switch_variants(&mut self, t: TyId, ptr: &str, vs: &[(String, Vec<TyId>)], mut each: impl FnMut(&mut Self, usize, &str)) {
        let lt = self.e.lty(t);
        let (tp, tag, pl) = (self.tmp(), self.tmp(), self.tmp());
        self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 0", tp, lt, ptr));
        self.line(format!("{} = load i32, ptr {}", tag, tp));
        self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 1", pl, lt, ptr));
        let done = self.bb();
        let labels: Vec<String> = vs.iter().map(|_| self.bb()).collect();
        let cases: Vec<String> = labels.iter().enumerate().map(|(i, l)| format!("i32 {}, label %{}", i, l)).collect();
        self.line(format!("switch i32 {}, label %{} [ {} ]", tag, done, cases.join(" ")));
        for (v, l) in labels.iter().enumerate() {
            self.start(l);
            each(self, v, &pl);
            self.line(format!("br label %{}", done));
        }
        self.start(&done);
    }

    fn drop_field(&mut self, container: &str, base: &str, i: usize, ft: TyId, boxed: bool) {
        if !self.e.ty(ft).needs_drop && !boxed {
            return;
        }
        let fp = self.tmp();
        self.line(format!("{} = getelementptr inbounds {}, ptr {}, i32 0, i32 {}", fp, container, base, i));
        if boxed {
            let b = self.tmp();
            self.line(format!("{} = load ptr, ptr {}", b, fp));
            if self.e.ty(ft).needs_drop {
                let d = self.e.need(Glue::Drop, ft);
                self.line(format!("call void {}(ptr {})", d, b));
            }
            let sz = self.e.size(ft).max(1);
            self.slab_box_free(&b, sz);
        } else {
            let d = self.e.need(Glue::Drop, ft);
            self.line(format!("call void {}(ptr {})", d, fp));
        }
    }

    fn clone_field(&mut self, container: &str, dst: &str, src: &str, i: usize, ft: TyId, boxed: bool) {
        let (dp, sp) = (self.tmp(), self.tmp());
        self.line(format!("{} = getelementptr inbounds {}, ptr {}, i32 0, i32 {}", dp, container, dst, i));
        self.line(format!("{} = getelementptr inbounds {}, ptr {}, i32 0, i32 {}", sp, container, src, i));
        let flt = self.e.lty(ft);
        if boxed {
            let sb = self.tmp();
            self.line(format!("{} = load ptr, ptr {}", sb, sp));
            let sz = self.e.size(ft).max(1);
            let nb = self.slab_box_alloc(sz);
            if self.e.ty(ft).needs_drop {
                let c = self.e.need(Glue::Clone, ft);
                self.line(format!("call void {}(ptr {}, ptr {})", c, nb, sb));
            } else {
                let v = self.tmp();
                self.line(format!("{} = load {}, ptr {}", v, flt, sb));
                self.line(format!("store {} {}, ptr {}", flt, v, nb));
            }
            self.line(format!("store ptr {}, ptr {}", nb, dp));
        } else if self.e.ty(ft).needs_drop {
            let c = self.e.need(Glue::Clone, ft);
            self.line(format!("call void {}(ptr {}, ptr {})", c, dp, sp));
        } else {
            let v = self.tmp();
            self.line(format!("{} = load {}, ptr {}", v, flt, sp));
            self.line(format!("store {} {}, ptr {}", flt, v, dp));
        }
    }

    /// Field pointer for glue code, following a box if there is one.
    fn field_ptr(&mut self, container: &str, base: &str, i: usize, boxed: bool) -> String {
        let fp = self.tmp();
        self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 {}", fp, container, base, i));
        if boxed {
            let b = self.tmp();
            self.line(format!("{} = load ptr, ptr {}", b, fp));
            return b;
        }
        fp
    }

    /// An i1 that is true when the values at `a` and `b` are equal.
    fn eq_value(&mut self, t: TyId, a: &str, b: &str) -> String {
        let kind = self.e.ty(t).kind.clone();
        let lt = self.e.lty(t);
        match kind {
            TyKind::Int | TyKind::Bool | TyKind::Unit | TyKind::Float | TyKind::Prim(_) => {
                let (x, y, r) = (self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = load {}, ptr {}", x, lt, a));
                self.line(format!("{} = load {}, ptr {}", y, lt, b));
                if self.e.float_bits(t).is_some() {
                    self.line(format!("{} = fcmp oeq {} {}, {}", r, lt, x, y));
                } else {
                    self.line(format!("{} = icmp eq {} {}, {}", r, lt, x, y));
                }
                r
            }
            TyKind::Str => {
                let (x, r) = (self.tmp(), self.tmp());
                self.line(format!("{} = call i8 @sg_str_eq(ptr {}, ptr {})", x, a, b));
                self.line(format!("{} = trunc i8 {} to i1", r, x));
                r
            }
            TyKind::Ptr(_) | TyKind::CFn(..) | TyKind::Fn(..) => {
                let (x, y, r) = (self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = load ptr, ptr {}", x, a));
                self.line(format!("{} = load ptr, ptr {}", y, b));
                self.line(format!("{} = icmp eq ptr {}, {}", r, x, y));
                r
            }
            TyKind::Map(..) | TyKind::Set(_) => {
                let (k, v) = self.e.map_parts(t);
                let (_, keq) = self.e.key_fns(k);
                let veq = match v {
                    Some(v) if !self.e.plain_key(v) => self.e.need(Glue::Eq, v),
                    _ => "null".to_string(),
                };
                let (ks, vs) = (self.e.size(k).max(1), self.e.value_size(v));
                self.e.declare("declare i8 @sg_map_eq(ptr, ptr, ptr, ptr, i64, i64)".into());
                let (x, r) = (self.tmp(), self.tmp());
                self.line(format!("{} = call i8 @sg_map_eq(ptr {}, ptr {}, ptr {}, ptr {}, i64 {}, i64 {})", x, a, b, keq, veq, ks, vs));
                self.line(format!("{} = trunc i8 {} to i1", r, x));
                r
            }
            TyKind::List(el) => {
                let g = self.e.need(Glue::Eq, el);
                let sz = self.e.size(el).max(1);
                let (x, r) = (self.tmp(), self.tmp());
                self.line(format!("{} = call i8 @sg_list_eq(ptr {}, ptr {}, i64 {}, ptr {})", x, a, b, sz, g));
                self.line(format!("{} = trunc i8 {} to i1", r, x));
                r
            }
            TyKind::Struct(fs) => {
                let res = self.alloca("i1");
                self.line(format!("store i1 true, ptr {}", res));
                let done = self.bb();
                let boxed = self.e.ty(t).boxed[0].clone();
                for (i, (_, ft)) in fs.iter().enumerate() {
                    let fa = self.field_ptr(&lt, a, i, boxed[i]);
                    let fb = self.field_ptr(&lt, b, i, boxed[i]);
                    let e = self.eq_value(*ft, &fa, &fb);
                    let next = self.bb();
                    self.line(format!("store i1 {}, ptr {}", e, res));
                    self.line(format!("br i1 {}, label %{}, label %{}", e, next, done));
                    self.start(&next);
                }
                self.start(&done);
                let r = self.tmp();
                self.line(format!("{} = load i1, ptr {}", r, res));
                r
            }
            TyKind::Enum(vs) => {
                let res = self.alloca("i1");
                self.line(format!("store i1 false, ptr {}", res));
                let (tpa, ta, tpb, tb, same) = (self.tmp(), self.tmp(), self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 0", tpa, lt, a));
                self.line(format!("{} = load i32, ptr {}", ta, tpa));
                self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 0", tpb, lt, b));
                self.line(format!("{} = load i32, ptr {}", tb, tpb));
                self.line(format!("{} = icmp eq i32 {}, {}", same, ta, tb));
                let (cmp, done) = (self.bb(), self.bb());
                self.line(format!("br i1 {}, label %{}, label %{}", same, cmp, done));
                self.start(&cmp);
                let (pa, pb) = (self.tmp(), self.tmp());
                self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 1", pa, lt, a));
                self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 1", pb, lt, b));
                let labels: Vec<String> = vs.iter().map(|_| self.bb()).collect();
                let cases: Vec<String> = labels.iter().enumerate().map(|(i, l)| format!("i32 {}, label %{}", i, l)).collect();
                self.line(format!("switch i32 {}, label %{} [ {} ]", ta, done, cases.join(" ")));
                for (v, l) in labels.iter().enumerate() {
                    self.start(l);
                    let vt = format!("%T{}.v{}", t, v);
                    let boxed = self.e.ty(t).boxed[v].clone();
                    for (i, ft) in vs[v].1.iter().enumerate() {
                        let fa = self.field_ptr(&vt, &pa, i, boxed[i]);
                        let fb = self.field_ptr(&vt, &pb, i, boxed[i]);
                        let e = self.eq_value(*ft, &fa, &fb);
                        let next = self.bb();
                        self.line(format!("br i1 {}, label %{}, label %{}", e, next, done));
                        self.start(&next);
                    }
                    self.line(format!("store i1 true, ptr {}", res));
                    self.line(format!("br label %{}", done));
                }
                self.start(&done);
                let r = self.tmp();
                self.line(format!("{} = load i1, ptr {}", r, res));
                r
            }
        }
    }

    /// An i64 hash of the value at `v`, consistent with `eq_value` (the runtime mixes it).
    fn hash_value(&mut self, t: TyId, v: &str) -> String {
        let kind = self.e.ty(t).kind.clone();
        let lt = self.e.lty(t);
        let combine = |c: &mut Self, acc: &str, h: &str| -> String {
            let (x, r) = (c.tmp(), c.tmp());
            c.line(format!("{} = xor i64 {}, {}", x, acc, h));
            c.line(format!("{} = mul i64 {}, 1099511628211", r, x));
            r
        };
        match kind {
            TyKind::Int => {
                let x = self.tmp();
                self.line(format!("{} = load i64, ptr {}", x, v));
                x
            }
            TyKind::Unit => "0".into(),
            TyKind::Bool => {
                let (x, r) = (self.tmp(), self.tmp());
                self.line(format!("{} = load i1, ptr {}", x, v));
                self.line(format!("{} = zext i1 {} to i64", r, x));
                r
            }
            TyKind::Float | TyKind::Prim(Prim::F32) => {
                // equal floats hash alike: -0.0 + 0.0 is 0.0
                let x = self.tmp();
                self.line(format!("{} = load {}, ptr {}", x, lt, v));
                let d = if lt == "float" {
                    let w = self.tmp();
                    self.line(format!("{} = fpext float {} to double", w, x));
                    w
                } else {
                    x
                };
                let (z, r) = (self.tmp(), self.tmp());
                self.line(format!("{} = fadd double {}, 0.0", z, d));
                self.line(format!("{} = bitcast double {} to i64", r, z));
                r
            }
            TyKind::Prim(_) => {
                let i = self.e.int_info(t).expect("an integer");
                let x = self.tmp();
                self.line(format!("{} = load {}, ptr {}", x, lt, v));
                self.resize(&x, i, 64)
            }
            TyKind::Str => {
                self.e.declare("declare i64 @sg_str_hash(ptr)".into());
                let r = self.tmp();
                self.line(format!("{} = call i64 @sg_str_hash(ptr {})", r, v));
                r
            }
            TyKind::List(el) => {
                let h = if self.e.plain_key(el) { "null".to_string() } else { self.e.need(Glue::Hash, el) };
                let sz = self.e.size(el).max(1);
                self.e.declare("declare i64 @sg_list_hash(ptr, i64, ptr)".into());
                let r = self.tmp();
                self.line(format!("{} = call i64 @sg_list_hash(ptr {}, i64 {}, ptr {})", r, v, sz, h));
                r
            }
            TyKind::Ptr(_) | TyKind::CFn(..) | TyKind::Fn(..) => {
                let (x, r) = (self.tmp(), self.tmp());
                self.line(format!("{} = load ptr, ptr {}", x, v));
                self.line(format!("{} = ptrtoint ptr {} to i64", r, x));
                r
            }
            TyKind::Map(..) | TyKind::Set(_) => {
                self.e.declare("declare i64 @sg_map_hash(ptr)".into());
                let r = self.tmp();
                self.line(format!("{} = call i64 @sg_map_hash(ptr {})", r, v));
                r
            }
            TyKind::Struct(fs) => {
                let boxed = self.e.ty(t).boxed[0].clone();
                let mut acc = "17".to_string();
                for (i, (_, ft)) in fs.iter().enumerate() {
                    let fp = self.field_ptr(&lt, v, i, boxed[i]);
                    let g = self.e.need(Glue::Hash, *ft);
                    let h = self.tmp();
                    self.line(format!("{} = call i64 {}(ptr {})", h, g, fp));
                    acc = combine(self, &acc, &h);
                }
                acc
            }
            TyKind::Enum(vs) => {
                let slot = self.alloca("i64");
                let (tp, tag, t64) = (self.tmp(), self.tmp(), self.tmp());
                self.line(format!("{} = getelementptr {}, ptr {}, i32 0, i32 0", tp, lt, v));
                self.line(format!("{} = load i32, ptr {}", tag, tp));
                self.line(format!("{} = zext i32 {} to i64", t64, tag));
                self.line(format!("store i64 {}, ptr {}", t64, slot));
                self.switch_variants(t, v, &vs, |c, vi, payload| {
                    let vt = format!("%T{}.v{}", t, vi);
                    let boxed = c.e.ty(t).boxed[vi].clone();
                    for (i, ft) in vs[vi].1.iter().enumerate() {
                        let fp = c.field_ptr(&vt, payload, i, boxed[i]);
                        let g = c.e.need(Glue::Hash, *ft);
                        let (h, acc) = (c.tmp(), c.tmp());
                        c.line(format!("{} = call i64 {}(ptr {})", h, g, fp));
                        c.line(format!("{} = load i64, ptr {}", acc, slot));
                        let r = combine(c, &acc, &h);
                        c.line(format!("store i64 {}, ptr {}", r, slot));
                    }
                });
                let r = self.tmp();
                self.line(format!("{} = load i64, ptr {}", r, slot));
                r
            }
        }
    }

    fn lit(&mut self, s: &str) {
        let (g, n) = self.e.string_global(s);
        self.line(format!("call void @sg_str_append_raw(ptr %buf, ptr {}, i64 {})", g, n));
    }

    /// Append the text form of the value at `v` to `%buf`, honouring `%mode`
    /// (0 display, 1 debug, 100+N fixed decimals for Float).
    fn show_value(&mut self, t: TyId, v: &str) {
        let kind = self.e.ty(t).kind.clone();
        let lt = self.e.lty(t);
        match kind {
            TyKind::Int => {
                let x = self.tmp();
                self.line(format!("{} = load i64, ptr {}", x, v));
                self.line(format!("call void @sg_show_int(ptr %buf, i64 {})", x));
            }
            TyKind::Float => {
                let x = self.tmp();
                self.line(format!("{} = load double, ptr {}", x, v));
                self.line(format!("call void @sg_show_float(ptr %buf, double {}, i32 %mode)", x));
            }
            TyKind::Prim(p) if p.is_float() => {
                let x = self.tmp();
                self.line(format!("{} = load float, ptr {}", x, v));
                self.e.declare("declare void @sg_show_float32(ptr, float, i32)".into());
                self.line(format!("call void @sg_show_float32(ptr %buf, float {}, i32 %mode)", x));
            }
            TyKind::Prim(_) => {
                let i = self.e.int_info(t).expect("an integer");
                let x = self.tmp();
                self.line(format!("{} = load {}, ptr {}", x, lt, v));
                let w = self.resize(&x, i, 64);
                if i.bits == 64 && !i.signed {
                    self.e.declare("declare void @sg_show_uint(ptr, i64)".into());
                    self.line(format!("call void @sg_show_uint(ptr %buf, i64 {})", w));
                } else {
                    self.line(format!("call void @sg_show_int(ptr %buf, i64 {})", w));
                }
            }
            TyKind::Bool => {
                let (x, y) = (self.tmp(), self.tmp());
                self.line(format!("{} = load i1, ptr {}", x, v));
                self.line(format!("{} = zext i1 {} to i8", y, x));
                self.line(format!("call void @sg_show_bool(ptr %buf, i8 {})", y));
            }
            TyKind::Unit => self.lit("()"),
            TyKind::Str => self.line(format!("call void @sg_show_str(ptr %buf, ptr {}, i32 %mode)", v)),
            TyKind::Ptr(_) => {
                let x = self.tmp();
                self.line(format!("{} = load ptr, ptr {}", x, v));
                self.e.declare("declare void @sg_show_ptr(ptr, ptr)".into());
                self.line(format!("call void @sg_show_ptr(ptr %buf, ptr {})", x));
            }
            TyKind::Fn(..) => {
                // the same text in every run: an address would change from run to run
                self.e.declare("declare void @sg_show_fnvalue(ptr)".into());
                self.line("call void @sg_show_fnvalue(ptr %buf)".to_string());
            }
            TyKind::CFn(..) => {
                let x = self.tmp();
                self.line(format!("{} = load ptr, ptr {}", x, v));
                self.e.declare("declare void @sg_show_fnptr(ptr, ptr)".into());
                self.line(format!("call void @sg_show_fnptr(ptr %buf, ptr {})", x));
            }
            TyKind::Map(..) | TyKind::Set(_) => {
                let (k, val) = self.e.map_parts(t);
                let ksh = self.e.need(Glue::Show, k);
                let vsh = val.map_or("null".to_string(), |x| self.e.need(Glue::Show, x));
                let (ks, vs) = (self.e.size(k).max(1), self.e.value_size(val));
                self.e.declare("declare void @sg_map_show(ptr, ptr, ptr, ptr, i64, i64)".into());
                self.line(format!("call void @sg_map_show(ptr %buf, ptr {}, ptr {}, ptr {}, i64 {}, i64 {})", v, ksh, vsh, ks, vs));
            }
            TyKind::List(el) => {
                let g = self.e.need(Glue::Show, el);
                let sz = self.e.size(el).max(1);
                self.line(format!("call void @sg_show_list(ptr %buf, ptr {}, i64 {}, ptr {})", v, sz, g));
            }
            TyKind::Struct(fs) => {
                let name = self.e.ty(t).name.split('<').next().unwrap_or("").to_string();
                self.lit(&format!("{} {{ ", name));
                let boxed = self.e.ty(t).boxed[0].clone();
                for (i, (fname, ft)) in fs.iter().enumerate() {
                    if i > 0 {
                        self.lit(", ");
                    }
                    self.lit(&format!("{}: ", fname));
                    let fp = self.field_ptr(&lt, v, i, boxed[i]);
                    let g = self.e.need(Glue::Show, *ft);
                    self.line(format!("call void {}(ptr %buf, ptr {}, i32 1)", g, fp));
                }
                self.lit(" }");
            }
            TyKind::Enum(vs) => {
                let full = self.e.ty(t).name.clone();
                let base = full.split('<').next().unwrap_or("").to_string();
                let qualify = base != "Option" && base != "Result";
                self.switch_variants(t, v, &vs, |c, vi, payload| {
                    let vname = if qualify { format!("{}.{}", base, vs[vi].0) } else { vs[vi].0.clone() };
                    c.lit(&vname);
                    if !vs[vi].1.is_empty() {
                        c.lit("(");
                        let vt = format!("%T{}.v{}", t, vi);
                        let boxed = c.e.ty(t).boxed[vi].clone();
                        for (i, ft) in vs[vi].1.iter().enumerate() {
                            if i > 0 {
                                c.lit(", ");
                            }
                            let fp = c.field_ptr(&vt, payload, i, boxed[i]);
                            let g = c.e.need(Glue::Show, *ft);
                            c.line(format!("call void {}(ptr %buf, ptr {}, i32 1)", g, fp));
                        }
                        c.lit(")");
                    }
                });
            }
        }
    }
}

fn rvalue_ty(rv: &Rvalue) -> TyId {
    match rv {
        Rvalue::Struct(t, _) | Rvalue::Variant(t, _, _) | Rvalue::List(t, _) => *t,
        Rvalue::Bin(op, t, ..) | Rvalue::UncheckedBin(op, t, ..) => match op {
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => T_BOOL,
            _ => *t,
        },
        Rvalue::Un(_, t, ..) => *t,
        Rvalue::Extern(_, _, t, _) => *t,
        _ => T_UNIT,
    }
}

const RUNTIME_DECLS: &str = "
declare void @sg_panic(ptr, i64, ptr, i32, i32) cold noreturn nounwind
declare void @sg_panic_str(ptr, ptr, i32, i32) cold noreturn nounwind
declare void @sg_panic_index(i64, i64, ptr, i32, i32) cold noreturn nounwind
declare ptr @sg_alloc(i64) nounwind
declare void @sg_free(ptr) nounwind
declare void @sg_exit(i64) cold noreturn nounwind
declare i64 @sg_int_pow(i64, i64, ptr, i32, i32) nounwind
declare i64 @sg_float_to_int(double, ptr, i32, i32) nounwind
declare void @sg_str_drop(ptr) nounwind
declare void @sg_str_clone(ptr, ptr) nounwind
declare void @sg_str_concat(ptr, ptr, ptr) nounwind
declare void @sg_str_append(ptr, ptr) nounwind
declare void @sg_str_append_raw(ptr, ptr, i64) nounwind
declare i8 @sg_str_eq(ptr, ptr) nounwind
declare i32 @sg_str_cmp(ptr, ptr) nounwind
declare i64 @sg_str_byte(ptr, i64, ptr, i32, i32) nounwind
declare void @sg_str_slice(ptr, ptr, i64, i64, ptr, i32, i32) nounwind
declare i8 @sg_str_contains(ptr, ptr) nounwind
declare i8 @sg_str_starts_with(ptr, ptr) nounwind
declare i8 @sg_str_ends_with(ptr, ptr) nounwind
declare i64 @sg_str_find(ptr, ptr) nounwind
declare void @sg_str_split(ptr, ptr, ptr) nounwind
declare void @sg_str_lines(ptr, ptr) nounwind
declare void @sg_str_split_whitespace(ptr, ptr) nounwind
declare void @sg_str_trim(ptr, ptr) nounwind
declare void @sg_str_to_upper(ptr, ptr) nounwind
declare void @sg_str_to_lower(ptr, ptr) nounwind
declare i8 @sg_str_parse_int(ptr, ptr) nounwind
declare i8 @sg_str_parse_float(ptr, ptr) nounwind
declare void @sg_str_repeat(ptr, ptr, i64, ptr, i32, i32) nounwind
declare void @sg_str_replace(ptr, ptr, ptr, ptr) nounwind
declare void @sg_str_from_byte(ptr, i64, ptr, i32, i32) nounwind
declare void @sg_show_int(ptr, i64) nounwind
declare void @sg_show_float(ptr, double, i32) nounwind
declare void @sg_show_bool(ptr, i8) nounwind
declare void @sg_show_str(ptr, ptr, i32) nounwind
declare void @sg_show_list(ptr, ptr, i64, ptr) nounwind
declare void @sg_print(ptr, i32, i32) nounwind
declare i8 @sg_read_line(ptr) nounwind
declare void @sg_args(ptr) nounwind
declare i64 @sg_clock_ns() nounwind
declare i64 @sg_test_index() nounwind
declare void @sg_list_init(ptr, i64, i64) nounwind
declare void @sg_list_with_capacity(ptr, i64, i64, ptr, i32, i32) nounwind
declare void @sg_list_filled(ptr, i64, ptr, i64, ptr, ptr, i32, i32) nounwind
declare void @sg_list_reserve(ptr, i64, i64) nounwind
declare ptr @sg_list_insert_slot(ptr, i64, i64, ptr, i32, i32) nounwind
declare void @sg_list_remove_slot(ptr, i64, ptr, i64, ptr, i32, i32) nounwind
declare void @sg_list_clear(ptr, i64, ptr) nounwind
declare void @sg_list_free(ptr) nounwind
declare void @sg_list_clone(ptr, ptr, i64, ptr) nounwind
declare i8 @sg_list_eq(ptr, ptr, i64, ptr) nounwind
declare i64 @sg_list_index_of(ptr, ptr, i64, ptr) nounwind
declare void @sg_list_reverse(ptr, i64) nounwind
declare void @sg_list_sort(ptr, i64, ptr) nounwind
declare void @sg_list_swap(ptr, i64, i64, i64, ptr, i32, i32) nounwind
declare void @sg_list_join(ptr, ptr, ptr) nounwind
declare i64 @sg_list_sum_int(ptr, ptr, i32, i32) nounwind
declare double @sg_list_sum_float(ptr) nounwind
declare i1 @llvm.expect.i1(i1, i1)
declare { i64, i1 } @llvm.sadd.with.overflow.i64(i64, i64)
declare { i64, i1 } @llvm.ssub.with.overflow.i64(i64, i64)
declare { i64, i1 } @llvm.smul.with.overflow.i64(i64, i64)
declare double @llvm.fabs.f64(double)
declare double @llvm.sqrt.f64(double)
declare double @llvm.floor.f64(double)
declare double @llvm.ceil.f64(double)
declare double @llvm.round.f64(double)
declare double @llvm.trunc.f64(double)
declare double @llvm.minnum.f64(double, double)
declare double @llvm.maxnum.f64(double, double)
declare double @sin(double)
declare double @cos(double)
declare double @tan(double)
declare double @atan(double)
declare double @exp(double)
declare double @log(double)
declare double @log10(double)
declare double @atan2(double, double)
declare double @pow(double, double)
";
