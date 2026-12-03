// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The Sigra Agent Interface: the compiler's knowledge of a program, as data.
//!
//! Coding agents (and people) should not have to guess what a program means from its text.
//! These commands answer from the compiler itself:
//!
//! - `sigra inspect` lists functions with signatures, parameter modes, types, declared and used
//!   effects, contracts, callers and callees, and the program's types;
//! - `sigra effects` reports what a program can touch: its effect footprint and the foreign
//!   functions it trusts;
//! - `sigra fix` applies the machine-applicable fixes the compiler attached to its diagnostics,
//!   then checks again;
//! - unused-code warnings (`W0801`) give review tools compiler-proven evidence instead of a
//!   guess: a private function that is never reachable is reported only when the call graph
//!   proves it.
//!
//! The structure queries (`sigra symbols`, `graph`, `impact` and `index`) live in
//! [`crate::intel`]. The formats are documented in `docs/AGENT_INTERFACE.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::diag::{json_string, Diagnostic, Diags, Span};
use crate::semantic::types::*;

fn loc(prog: &Program, span: Span) -> (String, u32, u32) {
    let (f, l, c) = prog.sources.location(span);
    (f.to_string(), l, c)
}

/// Functions reachable from `main`, from every `pub` function of non-entry modules (which other
/// programs may call) and from every test.
pub fn reachable(prog: &Program) -> BTreeSet<FnId> {
    let mut seen = BTreeSet::new();
    let mut stack: Vec<FnId> = prog.main.into_iter().collect();
    for (i, f) in prog.fns.iter().enumerate() {
        if f.is_user() && ((f.is_pub && f.module != prog.entry) || f.is_test) {
            stack.push(i as FnId);
        }
    }
    while let Some(f) = stack.pop() {
        if !seen.insert(f) {
            continue;
        }
        if let Some(b) = prog.bodies.get(&f) {
            stack.extend(b.calls.iter().copied());
        }
    }
    seen
}

/// Warnings for private functions that can never run (W0801).
pub fn unused_warnings(prog: &Program) -> Vec<Diagnostic> {
    let live = reachable(prog);
    let mut out = Vec::new();
    for (i, f) in prog.fns.iter().enumerate() {
        let id = i as FnId;
        if !f.is_user() || f.is_pub || f.is_test || live.contains(&id) || prog.module(f.module).is_library() || Some(id) == prog.main {
            continue;
        }
        out.push(
            Diagnostic::warning("W0801", f.span, format!("function `{}` is never used", f.name))
                .label("not reachable from `main` or any public function")
                .help("remove it, or mark it `pub` if other modules should call it"),
        );
    }
    out
}

fn callers(prog: &Program) -> BTreeMap<FnId, BTreeSet<FnId>> {
    let mut m: BTreeMap<FnId, BTreeSet<FnId>> = BTreeMap::new();
    for (caller, b) in &prog.bodies {
        for c in &b.calls {
            m.entry(*c).or_default().insert(*caller);
        }
    }
    m
}

fn json_list(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(","))
}

/// `sigra inspect`: everything the compiler knows about functions and types, as JSON, or as
/// text for people. `filter` selects one function or type by (qualified) name.
pub fn inspect(prog: &Program, filter: Option<&str>, json: bool) -> String {
    let live = reachable(prog);
    let callers = callers(prog);
    let mut fns = Vec::new();
    let mut text = String::new();
    for (i, f) in prog.fns.iter().enumerate() {
        let id = i as FnId;
        let user = matches!(f.kind, FnKind::User(_) | FnKind::Extern(..));
        if !user || prog.module(f.module).is_library() {
            continue;
        }
        if let Some(flt) = filter {
            if f.name != flt && f.ident != flt {
                continue;
            }
        }
        let g = &f.generics;
        let (file, line, col) = loc(prog, f.span);
        let body = prog.bodies.get(&id);
        let used: Vec<String> = body.map(|b| b.used_effects.clone()).unwrap_or_default();
        let calls: Vec<String> = body.map(|b| b.calls.iter().map(|c| prog.func(*c).name.clone()).collect::<BTreeSet<_>>().into_iter().collect()).unwrap_or_default();
        let called_by: Vec<String> = callers.get(&id).map(|s| s.iter().map(|c| prog.func(*c).name.clone()).collect()).unwrap_or_default();
        let decl = prog.fn_decl(id);
        let src = |e: &crate::frontend::ast::Expr| prog.sources.text(e.span).to_string();
        let requires: Vec<String> = decl.map(|d| d.requires.iter().map(src).collect()).unwrap_or_default();
        let ensures: Vec<String> = decl.map(|d| d.ensures.iter().map(src).collect()).unwrap_or_default();
        let kind = match f.kind {
            FnKind::Extern(..) => "foreign",
            _ if f.self_mode.is_some() => "method",
            _ if f.owner.is_some() => "associated function",
            _ => "function",
        };
        let mode = |m: crate::frontend::ast::ParamMode| match m {
            crate::frontend::ast::ParamMode::Borrow => "borrow",
            crate::frontend::ast::ParamMode::Mut => "mut",
            crate::frontend::ast::ParamMode::Own => "own",
        };
        if json {
            let mut params = Vec::new();
            if let Some(m) = f.self_mode {
                params.push(format!("{{\"name\":\"self\",\"mode\":\"{}\",\"type\":\"Self\"}}", mode(m)));
            }
            for p in &f.params {
                params.push(format!("{{\"name\":{},\"mode\":\"{}\",\"type\":{}}}", json_string(&p.name), mode(p.mode), json_string(&prog.display(&p.ty, g))));
            }
            fns.push(format!(
                "{{\"name\":{},\"kind\":\"{}\",\"signature\":{},\"public\":{},\"location\":{{\"file\":{},\"line\":{},\"column\":{}}},\"params\":[{}],\"returns\":{},\"effects\":{},\"effects_used\":{},\"pure\":{},\"requires\":{},\"ensures\":{},\"calls\":{},\"called_by\":{},\"reachable\":{}}}",
                json_string(&f.name),
                kind,
                json_string(&prog.signature(id)),
                f.is_pub,
                json_string(&file),
                line,
                col,
                params.join(","),
                json_string(&prog.display(&f.ret, g)),
                json_list(f.effects.iter().map(|e| json_string(e))),
                json_list(used.iter().map(|e| json_string(e))),
                f.effects.is_empty(),
                json_list(requires.iter().map(|e| json_string(e))),
                json_list(ensures.iter().map(|e| json_string(e))),
                json_list(calls.iter().map(|e| json_string(e))),
                json_list(called_by.iter().map(|e| json_string(e))),
                live.contains(&id) || f.is_pub,
            ));
        } else {
            let _ = writeln!(text, "{}  ({}, {}:{})", prog.signature(id), kind, file, line);
            for r in &requires {
                let _ = writeln!(text, "    requires {}", r);
            }
            for e in &ensures {
                let _ = writeln!(text, "    ensures {}", e);
            }
            if f.effects.is_empty() {
                let _ = writeln!(text, "    pure: no effects");
            }
            if !calls.is_empty() {
                let _ = writeln!(text, "    calls: {}", calls.join(", "));
            }
            if !called_by.is_empty() {
                let _ = writeln!(text, "    called by: {}", called_by.join(", "));
            }
        }
    }
    let mut types = Vec::new();
    for a in &prog.adts {
        if prog.module(a.module).is_library() {
            continue;
        }
        if let Some(flt) = filter {
            if a.name != flt {
                continue;
            }
        }
        let g = &a.generics;
        let params: Vec<String> = a.generics.iter().map(|x| x.name.clone()).collect();
        let full = if params.is_empty() { a.name.clone() } else { format!("{}<{}>", a.name, params.join(", ")) };
        let args: Vec<Ty> = (0..a.generics.len() as u32).map(Ty::Param).collect();
        let copy = prog.is_copy(&Ty::Adt(prog.adts.iter().position(|x| std::ptr::eq(x, a)).unwrap() as AdtId, args), g);
        let (file, line, _) = loc(prog, a.span);
        match &a.kind {
            AdtKind::Struct(fields) => {
                if json {
                    let fs: Vec<String> = fields.iter().map(|f| format!("{{\"name\":{},\"type\":{},\"public\":{}}}", json_string(&f.name), json_string(&prog.display(&f.ty, g)), f.is_pub)).collect();
                    types.push(format!(
                        "{{\"name\":{},\"kind\":\"struct\",\"copy\":{},\"public\":{},\"location\":{{\"file\":{},\"line\":{}}},\"fields\":[{}]}}",
                        json_string(&full),
                        copy,
                        a.is_pub,
                        json_string(&file),
                        line,
                        fs.join(",")
                    ));
                } else {
                    let fs: Vec<String> = fields.iter().map(|f| format!("{}: {}", f.name, prog.display(&f.ty, g))).collect();
                    let _ = writeln!(text, "struct {} {{ {} }}  ({}, {}:{})", full, fs.join(", "), if copy { "copy" } else { "move" }, file, line);
                }
            }
            AdtKind::Enum(vs) => {
                if json {
                    let v: Vec<String> =
                        vs.iter().map(|v| format!("{{\"name\":{},\"fields\":{}}}", json_string(&v.name), json_list(v.fields.iter().map(|t| json_string(&prog.display(t, g)))))).collect();
                    types.push(format!(
                        "{{\"name\":{},\"kind\":\"enum\",\"copy\":{},\"public\":{},\"location\":{{\"file\":{},\"line\":{}}},\"variants\":[{}]}}",
                        json_string(&full),
                        copy,
                        a.is_pub,
                        json_string(&file),
                        line,
                        v.join(",")
                    ));
                } else {
                    let v: Vec<String> = vs
                        .iter()
                        .map(|v| if v.fields.is_empty() { v.name.clone() } else { format!("{}({})", v.name, v.fields.iter().map(|t| prog.display(t, g)).collect::<Vec<_>>().join(", ")) })
                        .collect();
                    let _ = writeln!(text, "enum {} {{ {} }}  ({}, {}:{})", full, v.join(", "), if copy { "copy" } else { "move" }, file, line);
                }
            }
        }
    }
    if json {
        format!("{{\"functions\":[{}],\"types\":[{}]}}", fns.join(",\n"), types.join(",\n"))
    } else {
        text
    }
}

/// `sigra effects`: what the program can touch.
pub fn effects_report(prog: &Program, json: bool) -> String {
    let (footprint, foreign) = crate::driver::footprint(prog);
    let main_declared: Vec<String> = prog.main.map(|m| prog.func(m).effects.clone()).unwrap_or_default();
    let unused: Vec<&String> = main_declared.iter().filter(|d| !footprint.iter().any(|e| effect_covers(d, e))).collect();
    let mut per_fn: Vec<(String, Vec<String>)> = Vec::new();
    for (i, f) in prog.fns.iter().enumerate() {
        if f.is_user() && !prog.module(f.module).is_library() && !f.effects.is_empty() {
            let _ = i;
            per_fn.push((f.name.clone(), f.effects.clone()));
        }
    }
    let foreign_names: Vec<String> = foreign.iter().map(|f| prog.func(*f).name.clone()).collect();
    if json {
        return format!(
            "{{\"footprint\":{},\"declared_by_main\":{},\"declared_but_unused\":{},\"trusted_foreign_functions\":{},\"functions\":[{}]}}",
            json_list(footprint.iter().map(|e| json_string(e))),
            json_list(main_declared.iter().map(|e| json_string(e))),
            json_list(unused.iter().map(|e| json_string(e))),
            json_list(foreign_names.iter().map(|e| json_string(e))),
            per_fn.iter().map(|(n, e)| format!("{{\"name\":{},\"effects\":{}}}", json_string(n), json_list(e.iter().map(|x| json_string(x))))).collect::<Vec<_>>().join(",")
        );
    }
    let mut s = String::new();
    if footprint.is_empty() {
        let _ = writeln!(s, "This program is pure: it cannot print, read files, use the network, the clock or anything else.");
    } else {
        let _ = writeln!(s, "This program can use: {}", footprint.iter().cloned().collect::<Vec<_>>().join(", "));
    }
    if !unused.is_empty() {
        let _ = writeln!(s, "Declared by main but never used: {}", unused.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "));
    }
    if !foreign_names.is_empty() {
        let _ = writeln!(s, "It trusts these foreign functions (unchecked code behind `extern \"C\"`): {}", foreign_names.join(", "));
    }
    for (n, e) in per_fn {
        let _ = writeln!(s, "  {}: {}", n, e.join(", "));
    }
    s
}

/// Apply non-overlapping machine-applicable fixes to source texts. Returns the new texts by
/// file path and the descriptions of the fixes applied.
pub fn apply_fixes(prog: &Program, diags: &Diags) -> (BTreeMap<String, String>, Vec<String>) {
    let mut by_file: BTreeMap<u32, Vec<(Span, String, String)>> = BTreeMap::new();
    for d in &diags.list {
        if let Some(fx) = &d.fix {
            if prog.module(0).file == fx.span.file {
                continue; // never edit the prelude
            }
            by_file.entry(fx.span.file.0).or_default().push((fx.span, fx.replacement.clone(), format!("{} ({})", fx.message, d.code)));
        }
    }
    let mut out = BTreeMap::new();
    let mut applied = Vec::new();
    for (file, fixes) in by_file {
        // a fix inside the span of a larger one is dropped: the larger one rewrites that text
        // (a C-style `for` header and the semicolons in it); the next run finds what remains
        let inside = |s: &Span, o: &Span| o.lo <= s.lo && s.hi <= o.hi && (o.lo, o.hi) != (s.lo, s.hi);
        let mut fixes: Vec<_> = fixes.iter().filter(|(s, _, _)| !fixes.iter().any(|(o, _, _)| inside(s, o))).cloned().collect();
        fixes.sort_by_key(|(s, _, _)| (std::cmp::Reverse(s.lo), std::cmp::Reverse(s.hi)));
        let sf = prog.sources.file(crate::diag::FileId(file));
        let mut text = sf.text.clone();
        let mut last_lo = u32::MAX;
        for (span, rep, msg) in fixes {
            if span.hi > last_lo {
                continue; // overlaps a fix already applied
            }
            text.replace_range(span.lo as usize..span.hi as usize, &rep);
            last_lo = span.lo;
            let (l, c) = sf.line_col(span.lo);
            applied.push(format!("{}:{}:{}: {}", sf.path, l, c, msg));
        }
        out.insert(sf.path.clone(), text);
    }
    applied.reverse();
    (out, applied)
}
