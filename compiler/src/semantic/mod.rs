// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Semantic analysis: names, types, ownership, effects and contracts.
//!
//! [`analyze`] runs the stages in order and stops after the first stage that reports errors, so
//! later stages only ever see well-formed input.

pub mod builtins;
pub mod collect;
pub mod exhaustive;
pub mod ownership;
pub mod typeck;
pub mod types;

use std::path::Path;

use crate::diag::Diags;
use collect::{Collector, SourceLoader};
pub use types::Program;

/// Load, parse and check a program. On success the program is ready for lowering; on failure
/// `diags` holds the errors (and `Some(program)` is still returned when sources were loaded,
/// so tools can render the diagnostics against them).
pub fn analyze(entry: &Path, loader: &mut dyn SourceLoader, diags: &mut Diags) -> Result<Program, String> {
    analyze_as(entry, loader, diags, true)
}

/// `analyze`, where the entry file may be a module: with `require_main` false, a file without
/// `main` is not an error (an editor checks every file this way).
pub fn analyze_as(entry: &Path, loader: &mut dyn SourceLoader, diags: &mut Diags, require_main: bool) -> Result<Program, String> {
    let mut c = Collector::new(diags, loader);
    c.require_main = require_main;
    c.load(entry)?;
    if !c.diags.has_errors() {
        c.declare();
    }
    if !c.diags.has_errors() {
        c.resolve_signatures();
    }
    let mut prog = c.prog;
    if !diags.has_errors() {
        typeck::check_all(&mut prog, diags);
    }
    if !diags.has_errors() {
        ownership::check_all(&mut prog, diags);
    }
    Ok(prog)
}

/// Analysis for tools such as `sigra symbols` and `sigra index`, which should describe a program
/// even while it has errors. The diagnostics are exactly those `sigra check` reports. When a
/// stage fails, the later stages that build tables still run, so that symbols and calls are
/// available for code that does not compile yet, but their diagnostics are discarded because they
/// may only be consequences of the first errors. Every stage sees only complete items (the parser
/// drops an item it cannot parse). The ownership checker runs only on a well-typed program.
///
/// Returns the program and whether every stage completed without errors.
pub fn analyze_tolerant(entry: &Path, loader: &mut dyn SourceLoader, diags: &mut Diags) -> Result<(Program, bool), String> {
    analyze_tolerant_as(entry, loader, diags, true)
}

/// `analyze_tolerant`, where the entry file may be a module (see `analyze_as`).
pub fn analyze_tolerant_as(entry: &Path, loader: &mut dyn SourceLoader, diags: &mut Diags, require_main: bool) -> Result<(Program, bool), String> {
    let mut c = Collector::new(diags, loader);
    c.require_main = require_main;
    c.load(entry)?;
    let mut failed = c.diags.has_errors();
    let kept = c.diags.list.len();
    c.declare();
    if failed {
        c.diags.list.truncate(kept);
    }
    failed |= c.diags.has_errors();
    let kept = c.diags.list.len();
    c.resolve_signatures();
    if failed {
        c.diags.list.truncate(kept);
    }
    failed |= c.diags.has_errors();
    let mut prog = c.prog;
    let kept = diags.list.len();
    typeck::check_all(&mut prog, diags);
    if failed {
        diags.list.truncate(kept);
    }
    failed |= diags.has_errors();
    if !failed {
        ownership::check_all(&mut prog, diags);
        failed |= diags.has_errors();
    }
    Ok((prog, !failed))
}
