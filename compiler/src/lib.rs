// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The Lina Sigra compiler.
//!
//! Pipeline: [`frontend`] (lexer, parser, AST) → [`semantic`] (names, types, ownership, effects,
//! contracts) → [`ir`] (Sigra IR: typed, monomorphic, explicit moves and drops) → [`optimizer`]
//! → [`backend`] (LLVM IR, compiled to native code by clang).

pub mod agent;
pub mod bind;
pub mod codes;
pub mod conformance;
pub mod deadcode;
pub mod driver;
pub mod diag;
pub mod fmt;
pub mod frontend;
pub mod gate;
pub mod hash;
pub mod intel;
pub mod semantic;
pub mod task;
pub mod testing;
pub mod ir;
pub mod json;
pub mod locale;
pub mod lsp;
pub mod optimizer;
pub mod packages;
pub mod project;
pub mod repair;
pub mod review;
pub mod backend;

pub mod verification;
