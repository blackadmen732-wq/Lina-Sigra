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
    let mut c = Collector::new(diags, loader);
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
