// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The parser: tokens to an abstract syntax tree.
//!
//! Recursive descent for items and statements, precedence climbing for operators. After a syntax
//! error the parser skips to the next top-level item, so one mistake produces one diagnostic
//! rather than a cascade.

use crate::diag::{Diagnostic, FileId, Span};
use crate::frontend::ast::*;
use crate::frontend::lexer::{self, describe, FPart, Tok, Token, RESERVED};

type PResult<T> = Result<T, ()>;

/// Maximum nesting of expressions, blocks and patterns. The driver runs the compiler on a thread
/// with a large stack; this limit keeps every later stage's recursion bounded too.
pub const MAX_DEPTH: u32 = 128;

pub struct Parser<'a> {
    toks: Vec<Token>,
    pos: usize,
    text: &'a str,
    file: FileId,
    next_id: &'a mut u32,
    pub diags: Vec<Diagnostic>,
    depth: u32,
    braces: i32,
    /// Test items so far in this file, for their generated names.
    tests: u32,
    /// Items found inside another item (structs declared in an `extern "C"` block), added to
    /// the module after it.
    lifted: Vec<Item>,
    /// Byte offsets of the `<` and `>` used as generic brackets (for `sigra fmt`, which must not
    /// space them like comparisons).
    pub angles: Vec<u32>,
}

/// Parse one source file. Node ids are drawn from `next_id`, which is shared by all modules of a
/// program so that ids are unique program-wide.
pub fn parse_module(text: &str, file: FileId, next_id: &mut u32) -> (Module, Vec<Diagnostic>) {
    let (toks, mut diags) = lexer::lex(text, file);
    let mut p = Parser { toks, pos: 0, text, file, next_id, diags: Vec::new(), depth: 0, braces: 0, tests: 0, lifted: Vec::new(), angles: Vec::new() };
    let module = p.module();
    // A lexical error usually makes the rest of its line unparsable; report only the lexical
    // error for that line. Errors with a fix (a `;`, `::`, text in single quotes) are recovered
    // exactly as the fix would read, so the parser's errors on their lines are real and are kept:
    // an agent then sees every error in one check, not one more after each repair.
    let line_of = |at: u32| -> (usize, usize) {
        let at = (at as usize).min(text.len());
        let start = text[..at].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let end = text[at..].find('\n').map(|i| at + i).unwrap_or(text.len());
        (start, end)
    };
    let bad_lines: Vec<(usize, usize)> = diags.iter().filter(|d| d.fix.is_none()).map(|d| line_of(d.span.lo)).collect();
    for d in p.diags {
        let (a, _) = line_of(d.span.lo);
        if !bad_lines.iter().any(|(s, _)| *s == a) {
            diags.push(d);
        }
    }
    (module, diags)
}

/// Parse `text` for the formatter: the byte offsets of the generic brackets, or the errors.
pub fn generic_brackets(text: &str) -> Result<Vec<u32>, Vec<Diagnostic>> {
    let file = FileId(0);
    let (toks, diags) = lexer::lex(text, file);
    if diags.iter().any(|d| d.is_error()) {
        return Err(diags);
    }
    let mut next_id = 0;
    let mut p = Parser { toks, pos: 0, text, file, next_id: &mut next_id, diags: Vec::new(), depth: 0, braces: 0, tests: 0, lifted: Vec::new(), angles: Vec::new() };
    let _ = p.module();
    if p.diags.iter().any(|d| d.is_error()) {
        return Err(p.diags);
    }
    Ok(p.angles)
}

fn is_upper(name: &str) -> bool {
    name.chars().next().map_or(false, |c| c.is_ascii_uppercase())
}

fn binop(t: &Tok) -> Option<(BinOp, u8)> {
    Some(match t {
        Tok::OrOr => (BinOp::Or, 1),
        Tok::AndAnd => (BinOp::And, 2),
        Tok::EqEq => (BinOp::Eq, 3),
        Tok::NotEq => (BinOp::Ne, 3),
        Tok::Lt => (BinOp::Lt, 3),
        Tok::Le => (BinOp::Le, 3),
        Tok::Gt => (BinOp::Gt, 3),
        Tok::Ge => (BinOp::Ge, 3),
        Tok::Pipe => (BinOp::BitOr, 4),
        Tok::Caret => (BinOp::BitXor, 5),
        Tok::Amp => (BinOp::BitAnd, 6),
        Tok::Shl => (BinOp::Shl, 7),
        Tok::Shr => (BinOp::Shr, 7),
        Tok::Plus => (BinOp::Add, 8),
        Tok::Minus => (BinOp::Sub, 8),
        Tok::Star => (BinOp::Mul, 9),
        Tok::Slash => (BinOp::Div, 9),
        Tok::Percent => (BinOp::Rem, 9),
        _ => return None,
    })
}

fn assign_op(t: &Tok) -> Option<Option<BinOp>> {
    Some(match t {
        Tok::Assign => None,
        Tok::PlusAssign => Some(BinOp::Add),
        Tok::MinusAssign => Some(BinOp::Sub),
        Tok::StarAssign => Some(BinOp::Mul),
        Tok::SlashAssign => Some(BinOp::Div),
        Tok::PercentAssign => Some(BinOp::Rem),
        _ => return None,
    })
}

impl<'a> Parser<'a> {
    // ----- token helpers -------------------------------------------------------------------

    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        let i = (self.pos + n).min(self.toks.len() - 1);
        &self.toks[i].tok
    }
    fn span(&self) -> Span {
        self.toks[self.pos].span
    }
    fn prev_span(&self) -> Span {
        if self.pos == 0 {
            self.toks[0].span
        } else {
            self.toks[self.pos - 1].span
        }
    }
    fn from(&self, lo: Span) -> Span {
        let hi = self.prev_span();
        Span::new(self.file, lo.lo, hi.hi.max(lo.lo))
    }
    /// Skips a Rust or C++ reference (`&`, `&mut`) before a type or a value, reporting it with a
    /// fix that removes it. Returns the span of what was skipped and whether it said `mut`.
    fn skip_reference(&mut self) -> Option<(Span, bool)> {
        if !self.at(&Tok::Amp) {
            return None;
        }
        let lo = self.bump().span.lo;
        let is_mut = self.eat(&Tok::Mut);
        Some((Span::new(self.file, lo, self.span().lo), is_mut))
    }
    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        match t.tok {
            Tok::LBrace => self.braces += 1,
            Tok::RBrace => self.braces -= 1,
            _ => {}
        }
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn at(&self, t: &Tok) -> bool {
        self.peek() == t
    }
    fn eat(&mut self, t: &Tok) -> bool {
        if self.at(t) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn new_id(&mut self) -> NodeId {
        *self.next_id += 1;
        *self.next_id
    }
    fn err(&mut self, d: Diagnostic) {
        self.diags.push(d);
    }
    fn unexpected(&mut self, expected: &str) -> PResult<()> {
        let found = describe(self.peek());
        let mut d = Diagnostic::error("E0201", self.span(), format!("expected {}, found {}", expected, found)).label(format!("expected {}", expected));
        if let Tok::Ident(w) = self.peek() {
            match w.as_str() {
                "and" => d = d.help("use `&&` for logical and"),
                "or" => d = d.help("use `||` for logical or"),
                "not" => d = d.help("use `!` for logical not"),
                "elif" => d = d.help("write `else if`"),
                "then" => d = d.help("conditions are followed directly by a `{ ... }` block"),
                _ => {}
            }
        }
        if matches!(self.peek(), Tok::For) && expected == "`{`" {
            d = d.help("Sigra 0.4 has no traits to implement; write the methods in `impl Type { ... }` (a type prints with `f\"{x}\"` by its fields)");
        }
        self.err(d);
        Err(())
    }
    fn expect(&mut self, t: &Tok) -> PResult<Span> {
        if self.at(t) {
            Ok(self.bump().span)
        } else {
            let what = format!("`{}`", lexer::spelling(t));
            self.unexpected(&what)?;
            unreachable!()
        }
    }
    fn skip_newlines(&mut self) {
        while self.at(&Tok::Newline) {
            self.bump();
        }
    }
    /// Skip line breaks if the first token after them is one of `next`.
    fn skip_newlines_before(&mut self, next: &[Tok]) {
        if !self.at(&Tok::Newline) {
            return;
        }
        let mut i = 0;
        while matches!(self.peek_at(i), Tok::Newline) {
            i += 1;
        }
        if next.contains(self.peek_at(i)) {
            self.skip_newlines();
        }
    }
    fn at_terminator(&self) -> bool {
        matches!(self.peek(), Tok::Newline | Tok::RBrace | Tok::Eof)
    }
    /// A type that ends with `>` was the end of its line: the lexer kept the line going (a line
    /// that ends with an operator continues), but here the line break separates.
    fn line_ended_after_type(&self) -> bool {
        self.pos > 0 && matches!(self.toks[self.pos - 1].tok, Tok::Gt) && self.toks[self.pos].nl_before
    }

    fn expect_terminator(&mut self, what: &str) -> PResult<()> {
        match self.peek() {
            Tok::Newline => {
                self.bump();
                Ok(())
            }
            Tok::RBrace | Tok::Eof => Ok(()),
            _ if self.line_ended_after_type() => Ok(()),
            _ => {
                let found = describe(self.peek());
                let d = Diagnostic::error("E0201", self.span(), format!("expected the end of the line after {}, found {}", what, found))
                    .label("unexpected here")
                    .help("put each statement on its own line");
                self.err(d);
                Err(())
            }
        }
    }

    fn ident(&mut self) -> PResult<Ident> {
        match self.peek().clone() {
            Tok::Ident(name) => {
                let span = self.bump().span;
                if RESERVED.contains(&name.as_str()) {
                    self.err(Diagnostic::error("E0207", span, format!("`{}` is reserved for a future version of Sigra", name)).label("reserved word"));
                }
                Ok(Ident { name, span })
            }
            t if lexer::keyword(lexer::spelling(&t)).is_some() && !matches!(t, Tok::Underscore) => {
                let span = self.span();
                let kw = lexer::spelling(&t);
                self.err(Diagnostic::error("E0206", span, format!("`{}` is a keyword and cannot be used as a name", kw)).label("keyword"));
                Err(())
            }
            _ => {
                self.unexpected("a name")?;
                unreachable!()
            }
        }
    }

    fn type_name(&mut self) -> PResult<Ident> {
        let id = self.ident()?;
        if !is_upper(&id.name) {
            self.err(
                Diagnostic::error("E0206", id.span, format!("type names start with an upper-case letter: `{}`", id.name))
                    .fix(id.span, capitalise(&id.name), "capitalise the name"),
            );
        }
        Ok(id)
    }

    fn enter(&mut self) -> PResult<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.err(Diagnostic::error("E0701", self.span(), "expressions are nested too deeply").help("split the expression into several statements"));
            return Err(());
        }
        Ok(())
    }
    fn leave(&mut self) {
        self.depth -= 1;
    }

    // ----- items ---------------------------------------------------------------------------

    fn module(&mut self) -> Module {
        let mut items = Vec::new();
        loop {
            self.skip_newlines();
            if self.at(&Tok::Eof) {
                break;
            }
            let before = self.pos;
            match self.item() {
                Ok(item) => items.push(item),
                Err(()) => {
                    self.depth = 0;
                    self.recover(before);
                }
            }
            items.append(&mut self.lifted);
        }
        Module { items }
    }

    /// Skip to the next token that can start a top-level item.
    fn recover(&mut self, start: usize) {
        if self.pos == start {
            self.bump();
        }
        loop {
            match self.peek() {
                Tok::Eof => return,
                Tok::Fn | Tok::Struct | Tok::Enum | Tok::Impl | Tok::Import | Tok::Const | Tok::Pub | Tok::Extern | Tok::Let | Tok::Var
                    if self.braces <= 0 && matches!(self.toks[self.pos.saturating_sub(1)].tok, Tok::Newline | Tok::RBrace) =>
                {
                    self.braces = 0;
                    return;
                }
                // `test "name"`: `test` is a name everywhere else
                Tok::Ident(w) if w == "test" && matches!(self.peek_at(1), Tok::Str(_)) && self.braces <= 0 && matches!(self.toks[self.pos.saturating_sub(1)].tok, Tok::Newline | Tok::RBrace) => {
                    self.braces = 0;
                    return;
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn item(&mut self) -> PResult<Item> {
        let lo = self.span();
        let is_pub = self.eat(&Tok::Pub);
        if matches!(self.peek(), Tok::Ident(w) if w == "test") && matches!(self.peek_at(1), Tok::Str(_)) {
            if is_pub {
                self.err(Diagnostic::error("E0201", lo, "tests cannot be `pub`").help("remove `pub`: tests are run by `sigra test`, never called"));
            }
            let t = self.test_decl()?;
            return Ok(Item { kind: ItemKind::Test(t), is_pub: false, span: self.from(lo) });
        }
        let kind = match self.peek() {
            Tok::Fn => ItemKind::Fn(self.fn_decl(is_pub, true)?),
            Tok::Struct => ItemKind::Struct(self.struct_decl()?),
            Tok::Enum => ItemKind::Enum(self.enum_decl()?),
            Tok::Impl => {
                if is_pub {
                    self.err(Diagnostic::error("E0201", lo, "`impl` blocks cannot be `pub`; mark the methods `pub` instead"));
                }
                ItemKind::Impl(self.impl_decl()?)
            }
            Tok::Import => ItemKind::Import(self.import_decl()?),
            Tok::Const => ItemKind::Const(self.const_decl()?),
            Tok::Extern => ItemKind::Extern(self.extern_block(is_pub)?),
            _ => {
                let found = describe(self.peek());
                let mut d = Diagnostic::error("E0204", self.span(), format!("expected an item (fn, struct, enum, impl, import, const), found {}", found));
                let word = if let Tok::Ident(w) = self.peek() { w.clone() } else { String::new() };
                if word == "trait" || word == "interface" {
                    d = d.help("Sigra 0.4 has no user-defined traits or interfaces; write the methods in `impl Type { ... }` for each type (the built-in bounds are `Eq`, `Ord`, `Clone` and `Show`)");
                } else if word == "use" && matches!(self.peek_at(1), Tok::Ident(w) if w == "std") {
                    // Rust's `use std::...`: Sigra's prelude needs no import
                    let sp = self.span();
                    let eol = self.text[sp.lo as usize..].find('\n').map_or(self.text.len(), |p| sp.lo as usize + p + 1);
                    d = d.help("Sigra's standard functions and types need no import").fix(Span::new(self.file, sp.lo, eol as u32), "", "remove the line");
                } else if word == "use" {
                    d = d.help("other Sigra files are brought in with `import name`");
                } else if matches!(self.peek(), Tok::Let | Tok::Var | Tok::Ident(_) | Tok::If | Tok::While | Tok::For | Tok::Return) {
                    d = d.help("statements belong inside a function, such as `fn main() { ... }`");
                }
                self.err(d);
                return Err(());
            }
        };
        Ok(Item { kind, is_pub, span: self.from(lo) })
    }

    fn generics(&mut self) -> PResult<Vec<GenericParam>> {
        let mut out = Vec::new();
        if !self.at(&Tok::Lt) {
            return Ok(out);
        }
        let at = self.bump().span.lo;
        self.angles.push(at);
        loop {
            let name = self.type_name()?;
            let mut bounds = Vec::new();
            if self.eat(&Tok::Colon) {
                bounds.push(self.ident()?);
                while self.eat(&Tok::Plus) {
                    bounds.push(self.ident()?);
                }
            }
            out.push(GenericParam { name, bounds });
            if !self.eat(&Tok::Comma) {
                break;
            }
            if self.at(&Tok::Gt) {
                break;
            }
        }
        self.expect_gt()?;
        Ok(out)
    }

    fn expect_gt(&mut self) -> PResult<()> {
        if matches!(self.peek(), Tok::Gt | Tok::Shr | Tok::Ge) {
            let at = self.span().lo;
            self.angles.push(at);
        }
        match self.peek() {
            Tok::Gt => {
                self.bump();
                Ok(())
            }
            Tok::Shr => {
                // `>>` closing two generic lists: split it.
                let sp = self.span();
                self.toks[self.pos].tok = Tok::Gt;
                self.toks[self.pos].span = Span::new(sp.file, sp.lo + 1, sp.hi);
                Ok(())
            }
            Tok::Ge => {
                let sp = self.span();
                self.toks[self.pos].tok = Tok::Assign;
                self.toks[self.pos].span = Span::new(sp.file, sp.lo + 1, sp.hi);
                Ok(())
            }
            _ => self.unexpected("`>`"),
        }
    }

    fn fn_decl(&mut self, is_pub: bool, has_body: bool) -> PResult<FnDecl> {
        let lo = self.expect(&Tok::Fn)?;
        let name = self.ident()?;
        let generics = self.generics()?;
        self.expect(&Tok::LParen)?;
        let mut params = Vec::new();
        while !self.at(&Tok::RParen) {
            params.push(self.param()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::RParen)?;
        self.skip_newlines_before(&[Tok::Arrow, Tok::Uses, Tok::Requires, Tok::Ensures]);
        let ret = if self.eat(&Tok::Arrow) { Some(self.type_expr()?) } else { None };
        self.skip_newlines_before(&[Tok::Uses, Tok::Requires, Tok::Ensures]);
        let effects = self.uses_clause()?;
        let span = self.from(lo);
        let mut requires = Vec::new();
        let mut ensures = Vec::new();
        loop {
            self.skip_newlines_before(&[Tok::Requires, Tok::Ensures]);
            if self.eat(&Tok::Requires) {
                requires.push(self.expr_ns()?);
            } else if self.eat(&Tok::Ensures) {
                ensures.push(self.expr_ns()?);
            } else {
                break;
            }
        }
        let body = if has_body {
            self.skip_newlines();
            if !self.at(&Tok::LBrace) {
                let found = describe(self.peek());
                let mut d = Diagnostic::error("E0201", self.span(), format!("expected `{{` to start the body of `{}`, found {}", name.name, found));
                if matches!(self.peek(), Tok::Colon) {
                    d = d.help("write the return type after `->`: `fn f() -> Int { ... }`");
                }
                self.err(d);
                return Err(());
            }
            Some(self.block()?)
        } else {
            self.expect_terminator("a foreign function declaration")?;
            None
        };
        Ok(FnDecl { name, generics, params, ret, effects, requires, ensures, body, is_pub, span, test: None })
    }

    /// `uses a, b.c` after a signature, or nothing.
    fn uses_clause(&mut self) -> PResult<Vec<EffectRef>> {
        let mut effects = Vec::new();
        if self.eat(&Tok::Uses) {
            loop {
                let first = self.ident()?;
                let mut path = vec![first];
                while self.eat(&Tok::Dot) {
                    path.push(self.ident()?);
                }
                let span = path[0].span.to(path.last().unwrap().span);
                effects.push(EffectRef { path, span });
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
        }
        Ok(effects)
    }

    /// `test "name" [uses effects] [panics "text"] { body }`. `test` is a keyword only here, so
    /// `test` remains usable as an ordinary name.
    fn test_decl(&mut self) -> PResult<FnDecl> {
        let lo = self.span();
        self.bump();
        let name_span = self.span();
        let name = match self.bump().tok {
            Tok::Str(s) => s,
            _ => unreachable!("checked by the caller"),
        };
        if name.trim().is_empty() {
            self.err(Diagnostic::error("E0201", name_span, "a test needs a name that says what it checks").help("for example: test \"withdraw refuses overdrafts\" { ... }"));
        }
        self.skip_newlines_before(&[Tok::Uses, Tok::Ident("panics".into())]);
        let effects = self.uses_clause()?;
        self.skip_newlines_before(&[Tok::Ident("panics".into())]);
        let mut panics = None;
        if matches!(self.peek(), Tok::Ident(w) if w == "panics") {
            self.bump();
            match self.peek().clone() {
                Tok::Str(s) => {
                    self.bump();
                    panics = Some(s);
                }
                _ => {
                    self.err(Diagnostic::error("E0201", self.span(), "`panics` needs the text that the panic message must contain").help("for example: test \"refuses negative amounts\" panics \"precondition failed\" { ... }"));
                    return Err(());
                }
            }
        }
        let span = self.from(lo);
        self.skip_newlines();
        if !self.at(&Tok::LBrace) {
            let found = describe(self.peek());
            self.err(Diagnostic::error("E0201", self.span(), format!("expected `{{` to start the test, found {}", found)));
            return Err(());
        }
        let body = self.block()?;
        let ident = Ident { name: format!("test#{}", self.tests), span: name_span };
        self.tests += 1;
        Ok(FnDecl {
            name: ident,
            generics: Vec::new(),
            params: Vec::new(),
            ret: None,
            effects,
            requires: Vec::new(),
            ensures: Vec::new(),
            body: Some(body),
            is_pub: false,
            span,
            test: Some(TestMeta { name, name_span, panics }),
        })
    }

    fn param(&mut self) -> PResult<Param> {
        let lo = self.span();
        if self.at(&Tok::Amp) && (self.peek_at(1) == &Tok::SelfValue || (self.peek_at(1) == &Tok::Mut && self.peek_at(2) == &Tok::SelfValue)) {
            // Rust's `&self` and `&mut self`
            let (amp, is_mut) = self.skip_reference().unwrap();
            let d = if is_mut {
                Diagnostic::error("E0203", amp, "Sigra has no reference types").label("not needed").help("a method that changes its value takes `mut self`").fix(amp, "mut ", "write `mut self`")
            } else {
                Diagnostic::error("E0203", amp, "Sigra has no reference types").label("not needed").help("`self` is borrowed already; a method that changes it takes `mut self`").fix(amp, "", "remove the `&`")
            };
            self.err(d);
            let id = self.new_id();
            let span = self.bump().span;
            let mode = if is_mut { ParamMode::Mut } else { ParamMode::Borrow };
            return Ok(Param { id, mode, name: Ident { name: "self".into(), span }, ty: None, span: self.from(lo) });
        }
        let mode = if self.eat(&Tok::Mut) {
            ParamMode::Mut
        } else if self.eat(&Tok::Own) {
            ParamMode::Own
        } else {
            ParamMode::Borrow
        };
        let id = self.new_id();
        if self.at(&Tok::SelfValue) {
            let span = self.bump().span;
            return Ok(Param { id, mode, name: Ident { name: "self".into(), span }, ty: None, span: self.from(lo) });
        }
        let name = self.ident()?;
        if !self.at(&Tok::Colon) {
            let d = Diagnostic::error("E0203", self.span(), format!("parameter `{}` needs a type", name.name))
                .label("expected `:` and a type")
                .help(format!("write `{}: Int` (or the type you need)", name.name));
            self.err(d);
            return Err(());
        }
        self.bump();
        let mut mode = mode;
        if let Some((amp, is_mut)) = self.skip_reference() {
            let d = if is_mut && mode == ParamMode::Borrow {
                mode = ParamMode::Mut;
                let whole = Span::new(self.file, name.span.lo, amp.hi);
                Diagnostic::error("E0203", amp, "Sigra has no reference types").label("not needed").help("a parameter that the function changes is declared `mut name: T`; the caller passes the variable as it is").fix(whole, format!("mut {}: ", name.name), "write `mut` before the parameter")
            } else {
                Diagnostic::error("E0203", amp, "Sigra has no reference types").label("not needed").help("parameters are borrowed unless they say `own`, so `T` already passes a reference").fix(amp, "", "remove the `&`")
            };
            self.err(d);
        }
        let ty = self.type_expr()?;
        Ok(Param { id, mode, name, ty: Some(ty), span: self.from(lo) })
    }

    fn type_expr(&mut self) -> PResult<TypeExpr> {
        if let Some((amp, _)) = self.skip_reference() {
            self.err(Diagnostic::error("E0203", amp, "Sigra has no reference types").label("not needed").help("values are borrowed or moved by the rules in the specification (§8); write the type itself").fix(amp, "", "remove the reference"));
        }
        let lo = self.span();
        if self.at(&Tok::Fn) && self.peek_at(1) == &Tok::LParen {
            // `fn(A, B) -> R`: a Sigra function value
            self.bump();
            self.bump();
            let mut params = Vec::new();
            while !self.at(&Tok::RParen) {
                params.push(self.type_expr()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(&Tok::RParen)?;
            let ret = if self.eat(&Tok::Arrow) { Some(Box::new(self.type_expr()?)) } else { None };
            return Ok(TypeExpr::Fn { params, ret, span: self.from(lo) });
        }
        if self.eat(&Tok::Extern) {
            // `extern "C" fn(A, B) -> R`: a C function pointer
            match self.peek().clone() {
                Tok::Str(abi) => {
                    let sp = self.bump().span;
                    if abi != "C" {
                        self.err(Diagnostic::error("E0201", sp, format!("unsupported ABI \"{}\"", abi)).help("function pointer types use the C ABI: `extern \"C\" fn(...)`"));
                    }
                }
                _ => self.unexpected("the ABI name, `\"C\"`")?,
            }
            self.expect(&Tok::Fn)?;
            self.expect(&Tok::LParen)?;
            let mut params = Vec::new();
            while !self.at(&Tok::RParen) {
                params.push(self.type_expr()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(&Tok::RParen)?;
            let ret = if self.eat(&Tok::Arrow) { Some(Box::new(self.type_expr()?)) } else { None };
            return Ok(TypeExpr::CFn { params, ret, span: self.from(lo) });
        }
        if self.eat(&Tok::LParen) {
            if !self.eat(&Tok::RParen) {
                self.err(Diagnostic::error("E0203", self.span(), "tuple types are not supported in Sigra 0.3").help("use `()` for the unit type, or define a struct"));
                return Err(());
            }
            return Ok(TypeExpr::Unit(self.from(lo)));
        }
        let mut path = Vec::new();
        if self.at(&Tok::SelfType) {
            let span = self.bump().span;
            path.push(Ident { name: "Self".into(), span });
        } else if let Tok::Ident(_) = self.peek() {
            path.push(self.ident()?);
            while self.at(&Tok::Dot) {
                self.bump();
                path.push(self.ident()?);
            }
        } else if self.at(&Tok::LBracket) {
            // Rust's slice `[T]` (after `&` was removed) and array `[T; N]`: a list
            let open = self.bump().span;
            let inner = self.type_expr()?;
            let inner_text = self.text[inner.span().lo as usize..inner.span().hi as usize].to_string();
            while !matches!(self.peek(), Tok::RBracket | Tok::Newline | Tok::Eof) {
                self.bump();
            }
            self.expect(&Tok::RBracket)?;
            let span = self.from(open);
            self.err(Diagnostic::error("E0203", span, "Sigra has no slice or array types").help("a sequence is a `List<T>`; a function that reads one takes `xs: List<T>`").fix(span, format!("List<{}>", inner_text), "use `List`"));
            let list = Ident { name: "List".into(), span: open };
            return Ok(TypeExpr::Path { path: vec![list], args: vec![inner], span });
        } else {
            let found = describe(self.peek());
            self.err(Diagnostic::error("E0203", self.span(), format!("expected a type, found {}", found)).label("expected a type such as `Int` or `List<String>`"));
            return Err(());
        }
        let mut args = Vec::new();
        if self.at(&Tok::Lt) {
            let at = self.bump().span.lo;
            self.angles.push(at);
            loop {
                args.push(self.type_expr()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect_gt()?;
        }
        Ok(TypeExpr::Path { path, args, span: self.from(lo) })
    }

    /// Items inside `{ ... }` separated by commas and/or line breaks.
    fn separated_list<T>(&mut self, mut each: impl FnMut(&mut Self) -> PResult<T>) -> PResult<Vec<T>> {
        self.expect(&Tok::LBrace)?;
        let mut out = Vec::new();
        loop {
            while self.eat(&Tok::Newline) || self.eat(&Tok::Comma) {}
            if self.eat(&Tok::RBrace) {
                break;
            }
            out.push(each(self)?);
            match self.peek() {
                Tok::Comma | Tok::Newline | Tok::RBrace => {}
                _ if self.line_ended_after_type() => {}
                _ => {
                    self.unexpected("`,` or a new line")?;
                }
            }
        }
        Ok(out)
    }

    fn struct_decl(&mut self) -> PResult<StructDecl> {
        self.expect(&Tok::Struct)?;
        let name = self.type_name()?;
        let generics = self.generics()?;
        let fields = self.separated_list(|p| {
            let is_pub = p.eat(&Tok::Pub);
            let name = p.ident()?;
            p.expect(&Tok::Colon)?;
            let ty = p.type_expr()?;
            Ok(FieldDecl { name, ty, is_pub })
        })?;
        Ok(StructDecl { name, generics, fields, c_layout: false, opaque: false })
    }

    fn enum_decl(&mut self) -> PResult<EnumDecl> {
        self.expect(&Tok::Enum)?;
        let name = self.type_name()?;
        let generics = self.generics()?;
        let variants = self.separated_list(|p| {
            let lo = p.span();
            let name = p.type_name()?;
            let mut fields = Vec::new();
            if p.eat(&Tok::LParen) {
                while !p.at(&Tok::RParen) {
                    fields.push(p.type_expr()?);
                    if !p.eat(&Tok::Comma) {
                        break;
                    }
                }
                p.expect(&Tok::RParen)?;
            }
            Ok(VariantDecl { name, fields, span: p.from(lo) })
        })?;
        Ok(EnumDecl { name, generics, variants })
    }

    fn impl_decl(&mut self) -> PResult<ImplDecl> {
        self.expect(&Tok::Impl)?;
        let generics = self.generics()?;
        let target = self.type_expr()?;
        self.skip_newlines();
        self.expect(&Tok::LBrace)?;
        let mut methods = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(&Tok::RBrace) {
                break;
            }
            let is_pub = self.eat(&Tok::Pub);
            if !self.at(&Tok::Fn) {
                self.unexpected("`fn` (an impl block contains methods)")?;
            }
            methods.push(self.fn_decl(is_pub, true)?);
        }
        Ok(ImplDecl { generics, target, methods })
    }

    fn import_decl(&mut self) -> PResult<ImportDecl> {
        self.expect(&Tok::Import)?;
        let mut path = vec![self.ident()?];
        while self.eat(&Tok::Dot) {
            path.push(self.ident()?);
        }
        let alias = if self.eat(&Tok::As) { Some(self.ident()?) } else { None };
        self.expect_terminator("an import")?;
        Ok(ImportDecl { path, alias })
    }

    fn const_decl(&mut self) -> PResult<ConstDecl> {
        self.expect(&Tok::Const)?;
        let name = self.ident()?;
        let ty = if self.eat(&Tok::Colon) { Some(self.type_expr()?) } else { None };
        self.expect(&Tok::Assign)?;
        let value = self.expr()?;
        self.expect_terminator("a constant")?;
        Ok(ConstDecl { name, ty, value })
    }

    fn extern_block(&mut self, is_pub: bool) -> PResult<ExternBlock> {
        self.expect(&Tok::Extern)?;
        let (abi, abi_span) = match self.peek().clone() {
            Tok::Str(s) => (s, self.bump().span),
            _ => {
                self.unexpected("the ABI name, `\"C\"`")?;
                unreachable!()
            }
        };
        if abi != "C" {
            self.err(Diagnostic::error("E0201", abi_span, format!("unsupported ABI \"{}\"", abi)).help("Sigra 0.3 supports `extern \"C\"`"));
        }
        self.skip_newlines();
        self.expect(&Tok::LBrace)?;
        let mut fns = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(&Tok::RBrace) {
                break;
            }
            let lo = self.span();
            let item_pub = self.eat(&Tok::Pub) || is_pub;
            if self.at(&Tok::Struct) {
                // a struct with C's layout, for foreign signatures; it becomes an ordinary item.
                // Without a body it is opaque: a C type known only by name.
                let mut s = if matches!(self.peek_at(2), Tok::LBrace | Tok::Lt) || matches!(self.peek_at(2), Tok::Newline) && matches!(self.peek_at(3), Tok::LBrace) {
                    self.struct_decl()?
                } else {
                    self.expect(&Tok::Struct)?;
                    let name = self.type_name()?;
                    StructDecl { name, generics: Vec::new(), fields: Vec::new(), c_layout: true, opaque: true }
                };
                s.c_layout = true;
                self.lifted.push(Item { kind: ItemKind::Struct(s), is_pub: item_pub, span: self.from(lo) });
                continue;
            }
            if !self.at(&Tok::Fn) {
                self.unexpected("`fn` or `struct` (an extern block declares foreign functions and C structs)")?;
            }
            fns.push(self.fn_decl(item_pub, false)?);
        }
        Ok(ExternBlock { abi, abi_span, fns })
    }

    // ----- statements ----------------------------------------------------------------------

    fn block(&mut self) -> PResult<Block> {
        let lo = self.expect(&Tok::LBrace)?;
        self.enter()?;
        let mut stmts = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(&Tok::RBrace) {
                break;
            }
            if self.at(&Tok::Eof) {
                self.err(Diagnostic::error("E0201", self.span(), "expected `}`, found end of file").secondary(lo, "this block is never closed"));
                self.leave();
                return Err(());
            }
            let s = self.stmt()?;
            stmts.push(s);
            self.expect_terminator("a statement")?;
        }
        self.leave();
        Ok(Block { stmts, span: self.from(lo) })
    }

    /// A block after the head of `if`, `while`, `for` or `match`, possibly on the next line.
    fn head_block(&mut self) -> PResult<Block> {
        if self.at(&Tok::Newline) && matches!(self.peek_at(1), Tok::LBrace) {
            self.bump();
        }
        if !self.at(&Tok::LBrace) {
            self.unexpected("`{`")?;
        }
        self.block()
    }

    fn stmt(&mut self) -> PResult<Stmt> {
        let lo = self.span();
        let js_const = self.at(&Tok::Const) && matches!(self.peek_at(1), Tok::Ident(_)) && matches!(self.peek_at(2), Tok::Assign | Tok::Colon);
        let kind = match self.peek() {
            Tok::Const if js_const => {
                // JavaScript's `const x = ...` in a function body is Sigra's `let`
                let kw = self.bump().span;
                self.err(Diagnostic::error("E0201", kw, "a variable that never changes is declared with `let`").help("`const` declares a constant at the top level of a file; inside a function, `let` names a value and `var` a variable").fix(kw, "let", "write `let`"));
                let name = self.ident()?;
                let ty = if self.eat(&Tok::Colon) { Some(self.type_expr()?) } else { None };
                self.expect(&Tok::Assign)?;
                let init = self.expr()?;
                let id = self.new_id();
                StmtKind::Let { id, name, mutable: false, ty, init }
            }
            Tok::Fn | Tok::Struct | Tok::Enum | Tok::Impl | Tok::Import | Tok::Const | Tok::Extern | Tok::Pub => {
                let found = describe(self.peek());
                self.err(
                    Diagnostic::error("E0201", self.span(), format!("items cannot be declared inside a function (found {})", found))
                        .label("not allowed here")
                        .help("move it to the top level of the file: functions, types and constants are visible in the whole file"),
                );
                return Err(());
            }
            Tok::Let | Tok::Var => {
                let kw = self.bump();
                let mut mutable = matches!(kw.tok, Tok::Var);
                if !mutable && self.at(&Tok::Mut) {
                    // Rust's `let mut x`
                    let m = self.bump().span;
                    let whole = Span::new(self.file, kw.span.lo, m.hi);
                    self.err(Diagnostic::error("E0201", whole, "Sigra declares a variable that changes with `var`").label("`let mut`").help("`let` names a value that never changes; `var` one that can be assigned again").fix(whole, "var", "write `var`"));
                    mutable = true;
                }
                let name = self.ident()?;
                let go_type = matches!(self.peek(), Tok::Ident(_)) && matches!(self.peek_at(1), Tok::Assign | Tok::Lt);
                let ty = if self.eat(&Tok::Colon) {
                    Some(self.type_expr()?)
                } else if go_type {
                    // Go's `var y int = 2`: the type follows the name without a colon
                    let at = Span::new(self.file, name.span.hi, self.span().lo);
                    self.err(Diagnostic::error("E0201", self.span(), "a variable's type follows a `:`").help("write `var y: Int = 2`").fix(at, ": ", "add the `:`"));
                    Some(self.type_expr()?)
                } else {
                    None
                };
                if !self.at(&Tok::Assign) {
                    let d = Diagnostic::error("E0201", self.span(), format!("`{}` needs an initial value", name.name))
                        .label("expected `=`")
                        .help("every variable is initialised where it is declared: `let x = 0`");
                    self.err(d);
                    return Err(());
                }
                self.bump();
                let init = self.expr()?;
                let id = self.new_id();
                StmtKind::Let { id, name, mutable, ty, init }
            }
            Tok::Return => {
                self.bump();
                if self.at_terminator() {
                    StmtKind::Return(None)
                } else {
                    StmtKind::Return(Some(self.expr()?))
                }
            }
            Tok::Break => {
                self.bump();
                StmtKind::Break
            }
            Tok::Continue => {
                self.bump();
                StmtKind::Continue
            }
            Tok::Ident(n) if n == "loop" && self.peek_at(1) == &Tok::LBrace => {
                // Rust's `loop { ... }`: reported, with a fix, and read as `while true`
                let span = self.bump().span;
                self.err(Diagnostic::error("E0207", span, "`loop` is reserved for a future version of Sigra").label("reserved word").help("an endless loop is `while true { ... }`, left with `break`").fix(span, "while true", "write `while true`"));
                let cond = self.mk(ExprKind::Bool(true), span);
                let body = self.head_block()?;
                StmtKind::While { cond, body }
            }
            Tok::While => {
                self.bump();
                if self.eat(&Tok::Let) {
                    let pat = self.pattern()?;
                    self.expect(&Tok::Assign)?;
                    let scrut = self.expr_ns()?;
                    let body = self.head_block()?;
                    StmtKind::WhileLet { pat, scrut, body }
                } else {
                    let cond = self.expr_ns()?;
                    let body = self.head_block()?;
                    StmtKind::While { cond, body }
                }
            }
            Tok::For => {
                self.bump();
                if self.at(&Tok::LParen) || (matches!(self.peek(), Tok::Ident(_)) && self.peek_at(1) == &Tok::Comma) {
                    // `for (k, v) in m`, `for i, x in enumerate(xs)`
                    let mut d = Diagnostic::error("E0201", self.span(), "a `for` loop binds one name").label("a pattern of several names").help("Sigra has no tuples: to walk a map, `for k in m.keys()` and read `m[k]`; to know the position, `for i in 0..xs.len()` and read `xs[i]`");
                    if let Some((whole, text)) = self.enumerate_loop() {
                        d = d.fix(whole, text, "loop over the positions and read each element");
                    }
                    self.err(d);
                    return Err(());
                }
                if let Some((amp, _)) = self.skip_reference() {
                    // Rust's `for &x in xs`
                    self.err(Diagnostic::error("E0201", amp, "Sigra has no reference patterns").help("the loop variable reads each element as it is").fix(amp, "", "remove the `&`"));
                }
                let var = self.ident()?;
                self.expect(&Tok::In)?;
                let first = self.expr_ns()?;
                let iter = if self.at(&Tok::DotDot) || self.at(&Tok::DotDotEq) {
                    let inclusive = matches!(self.bump().tok, Tok::DotDotEq);
                    let end = self.expr_ns()?;
                    ForIter::Range { start: first, end, inclusive }
                } else {
                    ForIter::Each(first)
                };
                let body = self.head_block()?;
                let id = self.new_id();
                StmtKind::For { id, var, iter, body }
            }
            Tok::If | Tok::Match | Tok::LBrace | Tok::Unsafe => {
                let e = self.blocklike()?;
                StmtKind::Expr(e)
            }
            _ => {
                let e = self.expr()?;
                if let Some(op) = assign_op(self.peek()) {
                    let op_span = self.bump().span;
                    if !is_place(&e) {
                        self.err(
                            Diagnostic::error("E0205", e.span, "invalid assignment target")
                                .label("this is not a variable, field or list element")
                                .secondary(op_span, "assignment here"),
                        );
                        return Err(());
                    }
                    let value = self.expr()?;
                    StmtKind::Assign { target: e, op, value }
                } else {
                    StmtKind::Expr(e)
                }
            }
        };
        Ok(Stmt { kind, span: self.from(lo) })
    }

    // ----- expressions ---------------------------------------------------------------------

    pub fn expr(&mut self) -> PResult<Expr> {
        self.expr_bp(0, true)
    }

    /// An expression in a position followed by a block (`if`, `while`, `for`, `match` heads),
    /// where `Name { ... }` must not be read as a struct literal.
    fn expr_ns(&mut self) -> PResult<Expr> {
        self.expr_bp(0, false)
    }

    fn mk(&mut self, kind: ExprKind, span: Span) -> Expr {
        Expr { id: self.new_id(), kind, span }
    }

    fn expr_bp(&mut self, min_bp: u8, structs: bool) -> PResult<Expr> {
        self.enter()?;
        let r = self.expr_bp_inner(min_bp, structs);
        self.leave();
        r
    }

    fn expr_bp_inner(&mut self, min_bp: u8, structs: bool) -> PResult<Expr> {
        let mut lhs = self.unary(structs)?;
        loop {
            if let Some(e) = self.binary_habit(&lhs, min_bp, structs)? {
                lhs = e;
                continue;
            }
            let (op, bp) = match binop(self.peek()) {
                Some(x) => x,
                None => break,
            };
            if bp < min_bp {
                break;
            }
            let op_span = self.bump().span;
            let rhs = self.expr_bp(bp + 1, structs)?;
            if op.is_comparison() {
                if let Some((op2, 3)) = binop(self.peek()) {
                    let d = Diagnostic::error("E0201", self.span(), format!("comparison operators cannot be chained: `{}` after `{}`", op2.symbol(), op.symbol()))
                        .secondary(op_span, "first comparison")
                        .help("combine comparisons with `&&`: `a < b && b < c`");
                    self.err(d);
                    return Err(());
                }
            }
            let span = lhs.span.to(rhs.span);
            lhs = self.mk(ExprKind::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) }, span);
        }
        Ok(lhs)
    }

    /// Operators other languages have and Sigra spells differently, after a left operand:
    /// Python's `and`, `or`, `x in xs`, `x not in xs` and `**`, and C's `i++` / `i--`. Each is
    /// reported with a fix and parsed as what the fix writes, so the rest of the line is checked.
    fn binary_habit(&mut self, lhs: &Expr, min_bp: u8, structs: bool) -> PResult<Option<Expr>> {
        let here = self.span();
        let word = if let Tok::Ident(w) = self.peek() { w.clone() } else { String::new() };
        if (word == "and" || word == "or") && Self::starts_expr(self.peek_at(1)) {
            let (op, bp, sym) = if word == "and" { (BinOp::And, 2, "&&") } else { (BinOp::Or, 1, "||") };
            if bp < min_bp {
                return Ok(None);
            }
            self.err(Diagnostic::error("E0201", here, format!("Sigra writes `{}` as `{}`", word, sym)).fix(here, sym, format!("use `{}`", sym)));
            self.bump();
            let rhs = self.expr_bp(bp + 1, structs)?;
            let span = lhs.span.to(rhs.span);
            return Ok(Some(self.mk(ExprKind::Binary { op, lhs: Box::new(lhs.clone()), rhs: Box::new(rhs) }, span)));
        }
        let negated = word == "not" && matches!(self.peek_at(1), Tok::In);
        if (self.at(&Tok::In) || negated) && 3 >= min_bp {
            // `x in xs` is `xs.contains(x)`
            self.bump();
            if negated {
                self.bump();
            }
            let rhs = self.expr_bp(4, structs)?;
            let span = lhs.span.to(rhs.span);
            let l = self.text[lhs.span.lo as usize..lhs.span.hi as usize].to_string();
            let r = self.text[rhs.span.lo as usize..rhs.span.hi as usize].to_string();
            let simple = matches!(rhs.kind, ExprKind::Name(_) | ExprKind::Field { .. } | ExprKind::MethodCall { .. } | ExprKind::Call { .. } | ExprKind::List(_) | ExprKind::Str(_) | ExprKind::SelfValue);
            let r = if simple { r } else { format!("({})", r) };
            let text = format!("{}{}.contains({})", if negated { "!" } else { "" }, r, l);
            self.err(Diagnostic::error("E0201", here, "Sigra tests membership with `contains`").help("`xs.contains(x)` for a list, set, map key or substring").fix(span, text.clone(), format!("write `{}`", text)));
            let method = Ident { name: "contains".into(), span: here };
            let arg = Arg { is_mut: false, expr: lhs.clone(), span: lhs.span };
            let call = self.mk(ExprKind::MethodCall { receiver: Box::new(rhs), method, args: vec![arg] }, span);
            if negated {
                return Ok(Some(self.mk(ExprKind::Unary { op: UnOp::Not, expr: Box::new(call) }, span)));
            }
            return Ok(Some(call));
        }
        let next = self.toks[(self.pos + 1).min(self.toks.len() - 1)].span;
        let doubled = |a: &Tok, b: &Tok| next.lo == here.hi && std::mem::discriminant(a) == std::mem::discriminant(b);
        if matches!(self.peek(), Tok::Star) && doubled(self.peek(), self.peek_at(1)) && 10 >= min_bp {
            // `a ** b` is `a.pow(b)`
            self.bump();
            self.bump();
            let rhs = self.expr_bp(10, structs)?;
            let span = lhs.span.to(rhs.span);
            let l = self.text[lhs.span.lo as usize..lhs.span.hi as usize].to_string();
            let r = self.text[rhs.span.lo as usize..rhs.span.hi as usize].to_string();
            let l = if matches!(lhs.kind, ExprKind::Name(_) | ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Field { .. } | ExprKind::MethodCall { .. } | ExprKind::Call { .. }) && !l.starts_with('-') || l.starts_with('(') && l.ends_with(')') { l } else { format!("({})", l) };
            let text = format!("{}.pow({})", l, r);
            self.err(Diagnostic::error("E0201", here.to(next), "Sigra has no `**` operator").help("raise to a power with `.pow(e)`").fix(span, text.clone(), format!("write `{}`", text)));
            let method = Ident { name: "pow".into(), span: here };
            let arg = Arg { is_mut: false, expr: rhs.clone(), span: rhs.span };
            return Ok(Some(self.mk(ExprKind::MethodCall { receiver: Box::new(lhs.clone()), method, args: vec![arg] }, span)));
        }
        if matches!(self.peek(), Tok::Plus | Tok::Minus) && doubled(self.peek(), self.peek_at(1)) && {
            // the lexer joins a line that ends in an operator to the next, so look at the text
            let eol = self.text[next.hi as usize..].find('\n').map_or(self.text.len(), |p| next.hi as usize + p);
            let rest = self.text[next.hi as usize..eol].trim();
            rest.is_empty() || rest == ";" || rest == "}" || rest.starts_with("//")
        } {
            // `i++` / `i--` as a statement
            let op = if matches!(self.peek(), Tok::Plus) { "+" } else { "-" };
            let text = format!(" {}= 1", op);
            self.err(Diagnostic::error("E0201", here.to(next), format!("Sigra has no `{0}{0}` operator", op)).help(format!("write `x {}= 1`", op)).fix(here.to(next), text, format!("write `{}= 1`", op)));
            self.bump();
            self.bump();
            return Err(());
        }
        Ok(None)
    }

    fn starts_expr(t: &Tok) -> bool {
        matches!(t, Tok::Ident(_) | Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::FStr(_) | Tok::LParen | Tok::LBracket | Tok::Bang | Tok::Minus | Tok::True | Tok::False | Tok::SelfValue | Tok::SelfType | Tok::If | Tok::Match)
    }

    fn unary(&mut self, structs: bool) -> PResult<Expr> {
        let lo = self.span();
        if self.at(&Tok::Star) {
            // a Rust or C dereference: `*count += 1`, `*m.entry(k).or_insert(0) += 1`
            let star = self.bump().span;
            let eol = self.text[star.hi as usize..].find('\n').map_or(self.text.len(), |n| star.hi as usize + n);
            let rest = self.text[star.hi as usize..eol].trim_end();
            let d = Diagnostic::error("E0202", star, "Sigra has no dereference `*`").help("values are used directly; a map entry is updated with `m[k] = m.get_or(k, 0) + 1`");
            if let Some(text) = entry_update(rest) {
                // the whole statement is replaced; the rest of the line is not read
                self.err(d.fix(Span::new(self.file, star.lo, star.hi + rest.len() as u32), text, "update the map entry"));
                while !matches!(self.peek(), Tok::Newline | Tok::RBrace | Tok::Eof) {
                    self.bump();
                }
                return Err(());
            }
            self.err(d.fix(star, "", "remove the `*`"));
            return self.unary(structs);
        }
        match self.peek() {
            Tok::Minus => {
                self.bump();
                self.enter()?;
                let inner = self.unary(structs);
                self.leave();
                let inner = inner?;
                let span = lo.to(inner.span);
                if let ExprKind::Int(v) = inner.kind {
                    if !matches!(self.toks[self.pos.saturating_sub(1)].tok, Tok::RParen) {
                        return Ok(self.mk(ExprKind::Int(-v), span));
                    }
                }
                Ok(self.mk(ExprKind::Unary { op: UnOp::Neg, expr: Box::new(inner) }, span))
            }
            Tok::Amp => {
                let (amp, _) = self.skip_reference().unwrap();
                self.err(Diagnostic::error("E0202", amp, "Sigra has no `&` operator").label("not needed").help("arguments are borrowed or moved as the parameter says, so pass the value itself: `f(x)`").fix(amp, "", "remove it"));
                self.unary(structs)
            }
            Tok::Bang => {
                self.bump();
                self.enter()?;
                let inner = self.unary(structs);
                self.leave();
                let inner = inner?;
                let span = lo.to(inner.span);
                Ok(self.mk(ExprKind::Unary { op: UnOp::Not, expr: Box::new(inner) }, span))
            }
            Tok::Ident(w) if w == "not" && Self::starts_expr(self.peek_at(1)) && !matches!(self.peek_at(1), Tok::Minus | Tok::LBracket) => {
                // Python's `not x`
                let next = self.toks[self.pos + 1].span;
                self.err(Diagnostic::error("E0201", lo, "Sigra writes `not` as `!`").fix(Span::new(self.file, lo.lo, next.lo), "!", "use `!`"));
                self.bump();
                self.enter()?;
                let inner = self.unary(structs);
                self.leave();
                let inner = inner?;
                let span = lo.to(inner.span);
                Ok(self.mk(ExprKind::Unary { op: UnOp::Not, expr: Box::new(inner) }, span))
            }
            Tok::Plus => {
                self.err(Diagnostic::error("E0202", lo, "expected an expression, found `+`").help("Sigra has no unary `+` or `++`; to add one, write `x += 1`"));
                Err(())
            }
            _ => {
                let e = self.primary(structs)?;
                self.postfix(e, structs)
            }
        }
    }

    fn is_path(e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Name(_) | ExprKind::SelfType => true,
            ExprKind::Field { base, .. } => Self::is_path(base),
            _ => false,
        }
    }

    fn postfix(&mut self, mut e: Expr, structs: bool) -> PResult<Expr> {
        loop {
            match self.peek() {
                Tok::Dot => {
                    self.bump();
                    let name = match self.peek() {
                        Tok::Ident(_) => self.ident()?,
                        Tok::Int(_) => {
                            self.err(Diagnostic::error("E0201", self.span(), "tuple fields are not supported in Sigra 0.3").help("use a struct with named fields"));
                            return Err(());
                        }
                        _ => {
                            self.unexpected("a field or method name after `.`")?;
                            unreachable!()
                        }
                    };
                    if self.at(&Tok::LParen) {
                        let args = self.call_args()?;
                        let span = e.span.to(self.prev_span());
                        e = self.mk(ExprKind::MethodCall { receiver: Box::new(e), method: name, args }, span);
                    } else if structs && self.at(&Tok::LBrace) && is_upper(&name.name) && Self::is_path(&e) {
                        let span = e.span.to(name.span);
                        let path = self.mk(ExprKind::Field { base: Box::new(e), name }, span);
                        e = self.struct_lit(path)?;
                    } else {
                        let span = e.span.to(name.span);
                        e = self.mk(ExprKind::Field { base: Box::new(e), name }, span);
                    }
                }
                Tok::LParen => {
                    let args = self.call_args()?;
                    let span = e.span.to(self.prev_span());
                    e = self.mk(ExprKind::Call { callee: Box::new(e), args }, span);
                }
                Tok::LBracket => {
                    self.bump();
                    let index = self.expr()?;
                    self.expect(&Tok::RBracket)?;
                    let span = e.span.to(self.prev_span());
                    e = self.mk(ExprKind::Index { base: Box::new(e), index: Box::new(index) }, span);
                }
                Tok::Question if Self::starts_expr(self.peek_at(1)) && !matches!(self.peek_at(1), Tok::If | Tok::Match) => {
                    // C's `cond ? a : b`
                    let q = self.span();
                    let line_start = self.text[..q.lo as usize].rfind('\n').map_or(0, |p| p + 1);
                    let line_end = self.text[q.lo as usize..].find('\n').map_or(self.text.len(), |p| q.lo as usize + p);
                    let mut d = Diagnostic::error("E0201", q, "Sigra has no `? :` operator").help("an `if` is an expression: `if c { a } else { b }`");
                    if let Some((from, to, text)) = ternary(&self.text[line_start..line_end], q.lo as usize - line_start) {
                        d = d.fix(Span::new(self.file, (line_start + from) as u32, (line_start + to) as u32), text, "write an `if` expression");
                    }
                    self.err(d);
                    while !matches!(self.peek(), Tok::Newline | Tok::Eof) {
                        self.bump();
                    }
                    return Err(());
                }
                Tok::Question => {
                    let q = self.bump().span;
                    let span = e.span.to(q);
                    e = self.mk(ExprKind::Try(Box::new(e)), span);
                }
                Tok::As if matches!(self.peek_at(1), Tok::Ident(_)) => {
                    // Rust's cast, `n as f64`: Sigra converts with a method
                    self.bump();
                    let target = self.ident()?;
                    let cast = Span::new(self.file, e.span.hi, target.span.hi);
                    let method = match target.name.as_str() {
                        // the same targets as the type-name fixes (`i32` and `u64` are `Int` there)
                        "f64" | "f32" | "Float" | "float" | "double" => Some("to_float"),
                        "i64" | "i32" | "u64" | "isize" | "usize" | "Int" | "int" | "long" => Some("to_int"),
                        "i8" | "Int8" => Some("to_int8"),
                        "i16" | "Int16" => Some("to_int16"),
                        "Int32" => Some("to_int32"),
                        "u8" | "UInt8" => Some("to_uint8"),
                        "u16" | "UInt16" => Some("to_uint16"),
                        "u32" | "UInt32" => Some("to_uint32"),
                        "UInt64" => Some("to_uint64"),
                        "Float32" => Some("to_float32"),
                        _ => None,
                    };
                    let mut d = Diagnostic::error("E0201", cast, "Sigra has no `as` casts").help("numbers convert with checked methods: `n.to_float()`, `x.to_int()`, `n.to_uint8()` (§3.6)");
                    if let Some(m) = method {
                        d = d.fix(cast, format!(".{}()", m), format!("use `.{}()`", m));
                    }
                    self.err(d);
                }
                _ => return Ok(e),
            }
        }
    }

    /// For `for (i, x) in xs.iter().enumerate() {` (Rust) or `for i, x in enumerate(xs) {` (Python),
    /// the text of `for i in 0..xs.len() {` followed by `let x = xs[i]` on the next line, and the
    /// span it replaces (from `for`'s pattern to the `{`). Only when `xs` is a plain name or field
    /// path, so reading it again is the same value.
    fn enumerate_loop(&self) -> Option<(Span, String)> {
        let mut k = self.pos;
        let tok = |k: usize| &self.toks[k.min(self.toks.len() - 1)].tok;
        let paren = tok(k) == &Tok::LParen;
        if paren {
            k += 1;
        }
        let (Tok::Ident(i), Tok::Comma, Tok::Ident(x)) = (tok(k), tok(k + 1), tok(k + 2)) else { return None };
        k += 3;
        if paren {
            if tok(k) != &Tok::RParen {
                return None;
            }
            k += 1;
        }
        if tok(k) != &Tok::In {
            return None;
        }
        k += 1;
        // the list: `enumerate(path)` or `path[.iter()].enumerate()`
        let python = matches!(tok(k), Tok::Ident(n) if n == "enumerate") && tok(k + 1) == &Tok::LParen;
        if python {
            k += 2;
        }
        let lo = k;
        let mut hi = k;
        while matches!(tok(hi), Tok::Ident(_) | Tok::SelfValue) {
            let is_call = matches!(tok(hi + 1), Tok::Dot) && matches!(tok(hi + 2), Tok::Ident(n) if matches!(n.as_str(), "iter" | "enumerate" | "into_iter"));
            if is_call || tok(hi + 1) != &Tok::Dot {
                hi += 1;
                break;
            }
            hi += 2;
        }
        if hi == lo {
            return None;
        }
        let mut j = hi;
        if python {
            if tok(j) != &Tok::RParen {
                return None;
            }
            j += 1;
        } else {
            for m in ["iter", "enumerate"] {
                let here = matches!(tok(j), Tok::Dot) && matches!(tok(j + 1), Tok::Ident(n) if n == m) && tok(j + 2) == &Tok::LParen && tok(j + 3) == &Tok::RParen;
                if here {
                    j += 4;
                } else if m == "enumerate" {
                    return None;
                }
            }
        }
        if tok(j) != &Tok::LBrace {
            return None;
        }
        let list = &self.text[self.toks[lo].span.lo as usize..self.toks[hi - 1].span.hi as usize];
        // the indentation of the `for` line, plus one level, for the new `let`
        let for_lo = self.toks[self.pos - 1].span.lo as usize;
        let line_start = self.text[..for_lo].rfind('\n').map_or(0, |p| p + 1);
        let indent: String = self.text[line_start..for_lo].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let whole = Span::new(self.file, self.toks[self.pos].span.lo, self.toks[j].span.hi);
        Some((whole, format!("{} in 0..{}.len() {{\n{}    let {} = {}[{}]", i, list, indent, x, list, i)))
    }

    fn call_args(&mut self) -> PResult<Vec<Arg>> {
        self.expect(&Tok::LParen)?;
        let mut args = Vec::new();
        loop {
            if self.eat(&Tok::RParen) {
                break;
            }
            let lo = self.span();
            let is_mut = self.eat(&Tok::Mut);
            let expr = self.expr()?;
            args.push(Arg { is_mut, expr, span: self.from(lo) });
            if !self.eat(&Tok::Comma) {
                self.expect(&Tok::RParen)?;
                break;
            }
        }
        Ok(args)
    }

    fn struct_lit(&mut self, path: Expr) -> PResult<Expr> {
        let lo = path.span;
        let fields = self.separated_list(|p| {
            let name = p.ident()?;
            let value = if p.eat(&Tok::Colon) {
                p.expr()?
            } else {
                // shorthand `Point { x, y }`
                let n = name.clone();
                let span = n.span;
                p.mk(ExprKind::Name(n), span)
            };
            Ok(FieldInit { name, value })
        })?;
        let span = self.from(lo);
        Ok(self.mk(ExprKind::StructLit { path: Box::new(path), fields }, span))
    }

    fn blocklike(&mut self) -> PResult<Expr> {
        match self.peek() {
            Tok::If => self.if_expr(),
            Tok::Match => self.match_expr(),
            Tok::Unsafe => {
                let lo = self.span();
                self.bump();
                let effects = self.uses_clause()?;
                self.skip_newlines();
                let block = self.block()?;
                let span = lo.to(block.span);
                Ok(self.mk(ExprKind::Unsafe { effects, block }, span))
            }
            _ => {
                let b = self.block()?;
                let span = b.span;
                Ok(self.mk(ExprKind::Block(b), span))
            }
        }
    }

    fn primary(&mut self, structs: bool) -> PResult<Expr> {
        let lo = self.span();
        match self.peek().clone() {
            Tok::If | Tok::Match | Tok::LBrace | Tok::Unsafe => self.blocklike(),
            Tok::Int(v) => {
                self.bump();
                Ok(self.mk(ExprKind::Int(v as i128), lo))
            }
            Tok::Float(v) => {
                self.bump();
                Ok(self.mk(ExprKind::Float(v), lo))
            }
            Tok::Str(s) => {
                self.bump();
                Ok(self.mk(ExprKind::Str(s), lo))
            }
            Tok::FStr(parts) => {
                self.bump();
                let mut out = Vec::new();
                for part in parts {
                    match part {
                        FPart::Lit(s) => out.push(FStrPart::Lit(s)),
                        FPart::Expr { lo: elo, hi: ehi, spec, span } => {
                            let e = self.sub_expr(elo as usize, ehi as usize, span)?;
                            out.push(FStrPart::Expr(Box::new(e), spec));
                        }
                    }
                }
                Ok(self.mk(ExprKind::FStr(out), lo))
            }
            Tok::True | Tok::False => {
                let v = matches!(self.bump().tok, Tok::True);
                Ok(self.mk(ExprKind::Bool(v), lo))
            }
            Tok::SelfValue => {
                self.bump();
                Ok(self.mk(ExprKind::SelfValue, lo))
            }
            Tok::SelfType => {
                self.bump();
                let e = self.mk(ExprKind::SelfType, lo);
                if structs && self.at(&Tok::LBrace) {
                    return self.struct_lit(e);
                }
                Ok(e)
            }
            Tok::Ident(_) => {
                let name = self.ident()?;
                let upper = is_upper(&name.name);
                let span = name.span;
                let e = self.mk(ExprKind::Name(name), span);
                if structs && upper && self.at(&Tok::LBrace) {
                    return self.struct_lit(e);
                }
                Ok(e)
            }
            Tok::LParen => {
                self.bump();
                if self.eat(&Tok::RParen) {
                    return Ok(self.mk(ExprKind::Unit, self.from(lo)));
                }
                let e = self.expr()?;
                if self.at(&Tok::Comma) {
                    self.err(Diagnostic::error("E0201", self.span(), "tuples are not supported in Sigra 0.3").help("define a struct with named fields"));
                    return Err(());
                }
                self.expect(&Tok::RParen)?;
                Ok(e)
            }
            Tok::LBracket => {
                self.bump();
                let mut items = Vec::new();
                loop {
                    if self.eat(&Tok::RBracket) {
                        break;
                    }
                    items.push(self.expr()?);
                    if !self.eat(&Tok::Comma) {
                        self.expect(&Tok::RBracket)?;
                        break;
                    }
                }
                Ok(self.mk(ExprKind::List(items), self.from(lo)))
            }
            Tok::Pipe | Tok::OrOr => {
                self.err(Diagnostic::error("E0202", lo, "Sigra has no closures").label("an anonymous function").help("write a named function and pass it: `fn before(a: T, b: T) -> Bool { ... }`, then `xs.sort_by(before)`; a function value cannot capture local variables (§3.7)"));
                Err(())
            }
            Tok::Else => {
                self.err(Diagnostic::error("E0202", lo, "expected an expression, found `else`").help("`else` must follow the closing `}` of an `if` block"));
                Err(())
            }
            _ => {
                let found = describe(self.peek());
                self.err(Diagnostic::error("E0202", lo, format!("expected an expression, found {}", found)).label("expected a value"));
                Err(())
            }
        }
    }

    /// Parse the expression inside an f-string, given its byte range in the file.
    fn sub_expr(&mut self, lo: usize, hi: usize, span: Span) -> PResult<Expr> {
        let (toks, diags) = lexer::lex_range(self.text, self.file, lo, hi, true);
        let had_lex_errors = !diags.is_empty();
        self.diags.extend(diags);
        if had_lex_errors {
            return Err(());
        }
        let saved_toks = std::mem::replace(&mut self.toks, toks);
        let saved_pos = std::mem::replace(&mut self.pos, 0);
        let saved_braces = self.braces;
        let r = self.expr();
        let leftover = !self.at(&Tok::Eof);
        let leftover_span = self.span();
        self.toks = saved_toks;
        self.pos = saved_pos;
        self.braces = saved_braces;
        let e = r?;
        if leftover {
            self.err(Diagnostic::error("E0106", leftover_span, "unexpected token in f-string expression").secondary(span, "in this interpolation"));
            return Err(());
        }
        Ok(e)
    }

    fn else_part(&mut self) -> PResult<Option<Box<Expr>>> {
        if self.at(&Tok::Newline) {
            let mut i = 0;
            while matches!(self.peek_at(i), Tok::Newline) {
                i += 1;
            }
            if matches!(self.peek_at(i), Tok::Else) || matches!(self.peek_at(i), Tok::Ident(w) if w == "elif") {
                self.skip_newlines();
            }
        }
        if matches!(self.peek(), Tok::Ident(w) if w == "elif") {
            // Python's `elif`
            let sp = self.span();
            self.err(Diagnostic::error("E0201", sp, "Sigra writes `elif` as `else if`").fix(sp, "else if", "write `else if`"));
            self.toks[self.pos].tok = Tok::If;
            return Ok(Some(Box::new(self.if_expr()?)));
        }
        if !self.eat(&Tok::Else) {
            return Ok(None);
        }
        if self.at(&Tok::If) {
            return Ok(Some(Box::new(self.if_expr()?)));
        }
        let b = self.head_block()?;
        let span = b.span;
        Ok(Some(Box::new(self.mk(ExprKind::Block(b), span))))
    }

    fn if_expr(&mut self) -> PResult<Expr> {
        let lo = self.expect(&Tok::If)?;
        if self.eat(&Tok::Let) {
            let pat = self.pattern()?;
            self.expect(&Tok::Assign)?;
            let scrut = self.expr_ns()?;
            let then = self.head_block()?;
            let els = self.else_part()?;
            let span = self.from(lo);
            return Ok(self.mk(ExprKind::IfLet { pat, scrut: Box::new(scrut), then, els }, span));
        }
        let cond = self.expr_ns()?;
        let then = self.head_block()?;
        let els = self.else_part()?;
        let span = self.from(lo);
        Ok(self.mk(ExprKind::If { cond: Box::new(cond), then, els }, span))
    }

    fn match_expr(&mut self) -> PResult<Expr> {
        let lo = self.expect(&Tok::Match)?;
        let scrut = self.expr_ns()?;
        if self.at(&Tok::Newline) {
            self.skip_newlines();
        }
        self.expect(&Tok::LBrace)?;
        let mut arms = Vec::new();
        loop {
            while self.eat(&Tok::Newline) || self.eat(&Tok::Comma) {}
            if self.eat(&Tok::RBrace) {
                break;
            }
            let alo = self.span();
            let mut pat = self.pattern()?;
            let mut range_guard = None;
            if matches!(self.peek(), Tok::DotDot | Tok::DotDotEq) && matches!(pat.kind, PatKind::Int(_)) {
                // Rust's range pattern `90..=100 =>`: a guard on the matched name
                let inclusive = matches!(self.bump().tok, Tok::DotDotEq);
                let hi = self.unary(false)?;
                let span = pat.span.to(hi.span);
                let mut d = Diagnostic::error("E0201", span, "Sigra has no range patterns").help("match any value and test the range in a guard: `_ if n >= 1 && n <= 9 =>`");
                if let ExprKind::Name(n) = &scrut.kind {
                    let lo_text = self.text[pat.span.lo as usize..pat.span.hi as usize].to_string();
                    let hi_text = self.text[hi.span.lo as usize..hi.span.hi as usize].to_string();
                    let text = format!("_ if {0} >= {1} && {0} {2} {3}", n.name, lo_text, if inclusive { "<=" } else { "<" }, hi_text);
                    d = d.fix(span, text.clone(), format!("write `{}`", text));
                    let lo_val = match pat.kind {
                        PatKind::Int(v) => v,
                        _ => unreachable!(),
                    };
                    let name = |me: &mut Self| me.mk(ExprKind::Name(n.clone()), n.span);
                    let lhs_n = name(self);
                    let lo_e = self.mk(ExprKind::Int(lo_val), pat.span);
                    let ge = self.mk(ExprKind::Binary { op: BinOp::Ge, lhs: Box::new(lhs_n), rhs: Box::new(lo_e) }, span);
                    let rhs_n = name(self);
                    let le = self.mk(ExprKind::Binary { op: if inclusive { BinOp::Le } else { BinOp::Lt }, lhs: Box::new(rhs_n), rhs: Box::new(hi) }, span);
                    range_guard = Some(self.mk(ExprKind::Binary { op: BinOp::And, lhs: Box::new(ge), rhs: Box::new(le) }, span));
                    pat = Pattern { kind: PatKind::Wild, span: pat.span, id: pat.id };
                    self.err(d);
                } else {
                    self.err(d);
                    return Err(());
                }
            }
            let guard = if range_guard.is_some() { range_guard } else if self.eat(&Tok::If) { Some(self.expr()?) } else { None };
            if !self.at(&Tok::FatArrow) {
                let mut d = Diagnostic::error("E0201", self.span(), format!("expected `=>` after the pattern, found {}", describe(self.peek())));
                if matches!(self.peek(), Tok::Pipe) {
                    d = d.help("or-patterns (`A | B`) are not supported in Sigra 0.3; write one arm per pattern");
                }
                self.err(d);
                return Err(());
            }
            self.bump();
            let body = match self.peek() {
                Tok::LBrace => self.blocklike()?,
                _ => {
                    // an expression, or a statement such as `return x`, `break` or `total += n`
                    // (wrapped in a one-statement block)
                    let s = self.stmt()?;
                    match s.kind {
                        StmtKind::Expr(e) => e,
                        _ => {
                            let span = s.span;
                            self.mk(ExprKind::Block(Block { stmts: vec![s], span }), span)
                        }
                    }
                }
            };
            arms.push(Arm { pat, guard, body, span: self.from(alo) });
            match self.peek() {
                Tok::Comma | Tok::Newline | Tok::RBrace => {}
                _ => {
                    self.unexpected("`,` or a new line after the match arm")?;
                }
            }
        }
        let span = self.from(lo);
        Ok(self.mk(ExprKind::Match { scrut: Box::new(scrut), arms }, span))
    }

    // ----- patterns ------------------------------------------------------------------------

    fn pattern(&mut self) -> PResult<Pattern> {
        self.enter()?;
        let r = self.pattern_inner();
        self.leave();
        r
    }

    fn pat_args(&mut self) -> PResult<Option<Vec<Pattern>>> {
        if !self.eat(&Tok::LParen) {
            return Ok(None);
        }
        let mut args = Vec::new();
        loop {
            if self.eat(&Tok::RParen) {
                break;
            }
            args.push(self.pattern()?);
            if !self.eat(&Tok::Comma) {
                self.expect(&Tok::RParen)?;
                break;
            }
        }
        Ok(Some(args))
    }

    fn pattern_inner(&mut self) -> PResult<Pattern> {
        // Rust's `ref x`, `ref mut x`, `mut x` in a pattern: bindings already borrow or move as
        // the matched value allows (§8), so the word is dropped
        if matches!(self.peek(), Tok::Ident(w) if w == "ref") || (self.at(&Tok::Mut) && matches!(self.peek_at(1), Tok::Ident(_))) {
            let start = self.span().lo;
            let first = self.bump();
            if first.tok != Tok::Mut {
                self.eat(&Tok::Mut);
            }
            let words = Span::new(self.file, start, self.span().lo);
            self.err(Diagnostic::error("E0201", words, "a pattern binds a plain name").label("not needed").help("a binding borrows from the matched value, or moves out of it when the value is consumed (§8); write the name alone").fix(words, "", "remove it"));
        }
        let lo = self.span();
        let kind = match self.peek().clone() {
            Tok::Underscore => {
                self.bump();
                PatKind::Wild
            }
            Tok::Int(v) => {
                self.bump();
                PatKind::Int(v as i128)
            }
            Tok::Minus => {
                self.bump();
                match self.peek().clone() {
                    Tok::Int(v) => {
                        self.bump();
                        PatKind::Int(-(v as i128))
                    }
                    _ => {
                        self.unexpected("an integer after `-` in a pattern")?;
                        unreachable!()
                    }
                }
            }
            Tok::Str(s) => {
                self.bump();
                PatKind::Str(s)
            }
            Tok::True | Tok::False => PatKind::Bool(matches!(self.bump().tok, Tok::True)),
            Tok::Dot => {
                let d = Diagnostic::error("E0201", lo, "a pattern cannot start with `.`")
                    .help("write the variant name on its own, e.g. `Circle(r)`; it is looked up in the matched enum")
                    .fix(lo, "", "remove the dot");
                self.err(d);
                return Err(());
            }
            Tok::SelfType => {
                let span = self.bump().span;
                let mut path = vec![Ident { name: "Self".into(), span }];
                while self.eat(&Tok::Dot) {
                    path.push(self.ident()?);
                }
                let args = self.pat_args()?;
                PatKind::Variant { path, dot: false, args }
            }
            Tok::Ident(name) => {
                if is_upper(&name) || matches!(self.peek_at(1), Tok::Dot) {
                    let mut path = vec![self.ident()?];
                    while self.eat(&Tok::Dot) {
                        path.push(self.ident()?);
                    }
                    let args = self.pat_args()?;
                    PatKind::Variant { path, dot: false, args }
                } else {
                    let id = self.ident()?;
                    if self.at(&Tok::LParen) {
                        self.err(Diagnostic::error("E0206", id.span, format!("variant names start with an upper-case letter: `{}`", id.name)));
                        return Err(());
                    }
                    PatKind::Bind(id)
                }
            }
            Tok::Float(_) => {
                self.err(Diagnostic::error("E0413", lo, "floating-point numbers cannot be used as patterns").help("compare with `==` in a guard: `x if x == 1.5 => ...`"));
                return Err(());
            }
            _ => {
                self.unexpected("a pattern")?;
                unreachable!()
            }
        };
        let id = self.new_id();
        Ok(Pattern { id, kind, span: self.from(lo) })
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(src: &str) -> Module {
        let mut id = 0;
        let (m, d) = parse_module(src, FileId(0), &mut id);
        assert!(d.is_empty(), "unexpected diagnostics: {:#?}", d);
        m
    }

    fn parse_codes(src: &str) -> Vec<&'static str> {
        let mut id = 0;
        let (_, d) = parse_module(src, FileId(0), &mut id);
        d.iter().map(|d| d.code).collect()
    }

    #[test]
    fn parses_a_complete_program() {
        let m = parse_ok(
            r#"
import geometry

pub struct Point<T> {
    x: T,
    pub y: T,
}

enum Shape { Circle(Float), Rect(Float, Float), Empty }

impl<T> Point<T> {
    pub fn get(self) -> T uses console { return self.x }
}

const LIMIT: Int = 10 * 2

extern "C" {
    fn cos(x: Float) -> Float
}

fn main() uses console, fs.read {
    var total = 0
    let xs: List<Int> = [1, 2, 3]
    for x in xs {
        total += x
    }
    for i in 0..=10 { total -= i }
    while total > 0 && total != 3 { total = total - 1 }
    let s = match Shape.Circle(1.0) {
        Circle(r) => r * 2.0
        Shape.Rect(w, h) if w > 0.0 => w * h,
        _ => 0.0
    }
    if let Some(v) = xs.pop() { println(v) } else if total < 0 { println("neg") }
    else { println(f"total {total:.2} {xs:?}") }
    let p = Point { x: 1, y: 2 }
    let q = geometry.Point { x: 1.0, y: -2.5 }
    println(xs
        .len())
}
"#,
        );
        assert_eq!(m.items.len(), 7);
    }

    #[test]
    fn negative_literals_fold_but_method_calls_bind_tighter() {
        let m = parse_ok("fn f() { let a = -9223372036854775808\nlet b = -5.abs() }");
        let ItemKind::Fn(f) = &m.items[0].kind else { panic!() };
        let body = f.body.as_ref().unwrap();
        let StmtKind::Let { init, .. } = &body.stmts[0].kind else { panic!() };
        assert!(matches!(init.kind, ExprKind::Int(-9223372036854775808)));
        let StmtKind::Let { init, .. } = &body.stmts[1].kind else { panic!() };
        assert!(matches!(init.kind, ExprKind::Unary { op: UnOp::Neg, .. }));
    }

    #[test]
    fn signatures_may_span_lines_with_contracts() {
        let m = parse_ok("fn transfer(amount: Int, mut balance: Int) -> Int\n    uses console\n    requires amount > 0\n    ensures result >= 0\n{\n    balance -= amount\n    return balance\n}");
        let ItemKind::Fn(f) = &m.items[0].kind else { panic!() };
        assert_eq!((f.effects.len(), f.requires.len(), f.ensures.len()), (1, 1, 1));
    }

    #[test]
    fn struct_literals_are_not_parsed_in_conditions() {
        parse_ok("fn f(x: Int) { if x == LIMIT { return } }");
    }

    #[test]
    fn syntax_errors_have_codes_and_recover_at_the_next_item() {
        assert_eq!(parse_codes("fn f() { let x = }\nfn g() { 1 < 2 < 3 }\nlet z = 1"), vec!["E0202", "E0201", "E0204"]);
        assert_eq!(parse_codes("fn f() { 3 = x }"), vec!["E0205"]);
        assert_eq!(parse_codes("fn f() { let spawn = 1 }"), vec!["E0207"]);
        assert_eq!(parse_codes("struct point { x: Int }"), vec!["E0206"]);
        assert_eq!(parse_codes("fn f() { x++ }"), vec!["E0201"]);
        assert_eq!(parse_codes("fn f() { +x }"), vec!["E0202"]);
        assert_eq!(parse_codes("fn f(x) {}"), vec!["E0203"]);
    }

    #[test]
    fn tests_after_a_syntax_error_are_still_parsed() {
        let mut id = 0;
        let src = "fn main() {\n    f(1 ?? 2)\n}\n\ntest \"one\" {\n    assert(true)\n}\n\ntest \"two\" {\n    assert(true)\n}\n";
        let (m, d) = parse_module(src, FileId(0), &mut id);
        assert_eq!(d.iter().map(|d| d.code).collect::<Vec<_>>(), vec!["E0201"]);
        let tests = m.items.iter().filter(|i| matches!(i.kind, ItemKind::Test(_))).count();
        assert_eq!(tests, 2, "both tests survive the error in `main`");
    }

    #[test]
    fn deep_nesting_is_an_error_not_a_crash() {
        let src = format!("fn f() {{ let x = {}1{} }}", "(".repeat(500), ")".repeat(500));
        let codes = std::thread::Builder::new().stack_size(64 << 20).spawn(move || parse_codes(&src)).unwrap().join().unwrap();
        assert!(codes.contains(&"E0701"));
    }
}

/// `m.entry(k).or_insert(d) += x` (the text after Rust's `*`) as `m[k] = m.get_or(k, d) + x`;
/// also `-=`. `m` must be a name or a field path.
fn entry_update(rest: &str) -> Option<String> {
    let at = rest.find(".entry(")?;
    let base = &rest[..at];
    if base.is_empty() || !base.chars().all(|c| c == '_' || c == '.' || c.is_ascii_alphanumeric()) {
        return None;
    }
    // the text inside the parentheses that open at `open`, and the index after the closing one
    let group = |open: usize| -> Option<(&str, usize)> {
        let mut depth = 0;
        let (mut in_str, mut escaped) = (false, false);
        for (i, c) in rest[open..].char_indices() {
            if in_str {
                match c {
                    _ if escaped => escaped = false,
                    '\\' => escaped = true,
                    '"' => in_str = false,
                    _ => {}
                }
                continue;
            }
            match c {
                '"' => in_str = true,
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some((&rest[open + 1..open + i], open + i + 1));
                    }
                }
                _ => {}
            }
        }
        None
    };
    let (key, after) = group(at + ".entry".len())?;
    let tail = rest[after..].strip_prefix(".or_insert")?;
    let (default, after) = group(rest.len() - tail.len())?;
    let tail = rest[after..].trim_start();
    let (op, value) = if let Some(v) = tail.strip_prefix("+=") {
        ('+', v)
    } else if let Some(v) = tail.strip_prefix("-=") {
        ('-', v)
    } else {
        return None;
    };
    let value = value.trim();
    if value.is_empty() || key.trim().is_empty() || default.trim().is_empty() {
        return None;
    }
    Some(format!("{0}[{1}] = {0}.get_or({1}, {2}) {3} {4}", base, key.trim(), default.trim(), op, value))
}

/// `cond ? a : b` on one line (`?` at byte `q`) as `if cond { a } else { b }`: the byte range of
/// the line to replace and its replacement. The condition starts after `= `, `return ` or `(`.
fn ternary(line: &str, q: usize) -> Option<(usize, usize, String)> {
    let before = &line[..q];
    let mut start = None;
    for pat in [" = ", "return ", "("] {
        if let Some(p) = before.rfind(pat) {
            let s = p + pat.len();
            if start.map_or(true, |x| s > x) {
                start = Some(s);
            }
        }
    }
    let start = start?;
    let cond = before[start..].trim();
    if cond.is_empty() {
        return None;
    }
    let after = &line[q + 1..];
    let (mut depth, mut in_str, mut colon) = (0i32, false, None);
    for (i, c) in after.char_indices() {
        match c {
            '"' => in_str = !in_str,
            '(' | '[' | '{' if !in_str => depth += 1,
            ')' | ']' | '}' if !in_str => depth -= 1,
            ':' if !in_str && depth == 0 => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let a = after[..colon].trim();
    let rest = &after[colon + 1..];
    // the else value runs to the end of the line, or to a `)` that closes a bracket opened before the condition
    let (mut depth, mut in_str, mut end) = (0i32, false, rest.len());
    for (i, c) in rest.char_indices() {
        match c {
            '"' => in_str = !in_str,
            '(' | '[' | '{' if !in_str => depth += 1,
            ')' | ']' | '}' if !in_str => {
                depth -= 1;
                if depth < 0 {
                    end = i;
                    break;
                }
            }
            _ => {}
        }
    }
    let b = rest[..end].trim_end().trim_end_matches(';').trim();
    if a.is_empty() || b.is_empty() || b.contains('?') {
        return None;
    }
    let to = q + 1 + colon + 1 + rest[..end].trim_end().trim_end_matches(';').len();
    let cond_at = start + (before[start..].len() - before[start..].trim_start().len());
    Some((cond_at, to, format!("if {} {{ {} }} else {{ {} }}", cond, a, b)))
}
