// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra repair`: find the smallest change that makes the failing tests pass, verify it, stop.
//!
//! 1. **Certain fixes.** If the program does not compile, the compiler's machine-applicable fixes
//!    for its errors are the patch, when they make it compile.
//! 2. **Nothing to do.** If every test passes, nothing is changed: that is a result too.
//! 3. **Fault localization.** The tests run with coverage, and each function of the program gets
//!    the Ochiai suspiciousness of spectrum-based fault localization: functions that the failing
//!    tests run and the passing tests do not are the likely place of the fault. The function
//!    where a failing test panicked ranks first among equals.
//! 4. **Search.** In the most suspicious functions, single-token changes are tried in order of
//!    how often each kind fixes real bugs: a comparison operator (`<` and `<=`), an integer one
//!    up or down, a range with or without its end (`..` and `..=`), `&&` and `||`, a negated
//!    condition, `min` and `max`, `+` and `-`. Tests and contracts are never changed.
//! 5. **Verification.** A change is accepted only if it compiles, every test passes (the ones
//!    that passed before too), and the program's effects and trusted foreign code are unchanged.
//!    The first accepted change is the answer; when none is found within the budget, the
//!    localization is reported for a person or an agent, and the engine stops.
//!
//! Nothing is written unless `--apply` is given.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::diag::{Diags, Span};
use crate::frontend::ast::{BinOp, Block, Expr, ExprKind, FStrPart, ForIter, StmtKind};
use crate::intel::Json;
use crate::semantic::collect::SourceLoader;
use crate::semantic::types::{FnId, FnKind};
use crate::semantic::{analyze, Program};
use crate::testing::{self, Status, TestReport};

pub struct Options {
    pub test: testing::Options,
    /// How many candidate changes to try at most.
    pub max_candidates: usize,
    /// How many of the most suspicious functions to change.
    pub max_functions: usize,
    /// How long the search may take; it stops with what it has when the time is up.
    pub time_limit: Option<Duration>,
}

impl Default for Options {
    fn default() -> Self {
        Options { test: testing::Options::default(), max_candidates: 300, max_functions: 5, time_limit: None }
    }
}

/// A function and how likely it is to hold the fault.
#[derive(Clone, Debug)]
pub struct Suspect {
    pub func: FnId,
    pub name: String,
    pub file: String,
    pub line: u32,
    pub score: f64,
    /// Failing and passing tests that run it.
    pub failing: usize,
    pub passing: usize,
    /// A failing test panicked inside it.
    pub panicked_here: bool,
}

/// A change to one file: replace `lo..hi` with `replacement`.
#[derive(Clone, Debug)]
pub struct Change {
    pub path: String,
    pub lo: usize,
    pub hi: usize,
    pub original: String,
    pub replacement: String,
    /// What kind of change, in words.
    pub kind: String,
    /// The function it is in (none for compiler fixes).
    pub func: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Outcome {
    /// Every test passes: nothing to repair.
    NothingToDo,
    /// The program has no tests, so nothing says what "working" means.
    NoTests,
    /// The program does not compile and the compiler has no certain fix for it.
    DoesNotCompile(Vec<String>),
    /// A verified patch: the changes, the files as they would be, and what was tried.
    Patched { changes: Vec<Change>, files: BTreeMap<String, String>, tried: usize },
    /// No change within the budget made every test pass; `out_of_time` when the time limit
    /// stopped the search.
    NotFound { tried: usize, compiled: usize, out_of_time: bool },
}

/// A test that failed before the repair.
#[derive(Clone, Debug)]
pub struct Failure {
    pub name: String,
    pub module: String,
    pub message: String,
    pub file: String,
    pub line: u32,
}

/// A change that makes some of the failing tests pass, and changes nothing else in the tests'
/// results: verified on its own.
#[derive(Clone, Debug)]
pub struct Partial {
    pub change: Change,
    /// The failing tests it makes pass, by name.
    pub fixes: Vec<String>,
}

pub struct Report {
    pub outcome: Outcome,
    /// When no change makes every failing test pass: changes that fix some of them.
    pub partial: Vec<Partial>,
    /// Tests that failed before the repair.
    pub failing: Vec<Failure>,
    pub tests: usize,
    /// Tests that passed and were skipped before the repair.
    pub passed: usize,
    pub skipped: usize,
    pub suspects: Vec<Suspect>,
}

/// Reads sources from disk, except the files given in memory.
struct Overlay {
    files: HashMap<PathBuf, String>,
}

impl SourceLoader for Overlay {
    fn load(&mut self, path: &Path) -> Result<String, String> {
        match self.files.get(path) {
            Some(t) => Ok(t.clone()),
            None => std::fs::read_to_string(path).map_err(|e| e.to_string()),
        }
    }
}

fn load(entry: &Path, files: &HashMap<PathBuf, String>) -> Result<(Program, Diags), String> {
    let mut diags = Diags::default();
    let mut loader = Overlay { files: files.clone() };
    let prog = analyze(entry, &mut loader, &mut diags)?;
    Ok((prog, diags))
}

/// The tests' verdict as a set of (test, status), to compare two runs.
fn verdicts(r: &TestReport) -> Vec<(String, Status)> {
    r.results.iter().map(|t| (format!("{}::{}", t.module, t.name), t.status)).collect()
}

pub fn repair(entry: &Path, opts: &Options) -> Result<Report, String> {
    let none = HashMap::new();
    let (prog, diags) = load(entry, &none)?;

    // 1. certain fixes for compile errors
    if diags.has_errors() {
        let (files, changes) = certain_fixes(&prog, &diags);
        let overlay: HashMap<PathBuf, String> = files.iter().map(|(p, t)| (PathBuf::from(p), t.clone())).collect();
        let messages: Vec<String> = diags.list.iter().filter(|d| d.is_error()).map(|d| crate::diag::render(&prog.sources, d)).collect();
        if changes.is_empty() {
            return Ok(Report { outcome: Outcome::DoesNotCompile(messages), failing: Vec::new(), tests: 0, passed: 0, skipped: 0, suspects: Vec::new(), partial: Vec::new() });
        }
        let (fixed, fdiags) = load(entry, &overlay)?;
        if fdiags.has_errors() {
            return Ok(Report { outcome: Outcome::DoesNotCompile(messages), failing: Vec::new(), tests: 0, passed: 0, skipped: 0, suspects: Vec::new(), partial: Vec::new() });
        }
        let tests = testing::tests_of(&fixed).len();
        if tests > 0 {
            let report = testing::run(&fixed, entry, &opts.test)?;
            if !report.passed() {
                let failing = failing_of(&report);
                let (passed, skipped) = (report.count(Status::Pass), report.count(Status::Skip));
                return Ok(Report { outcome: Outcome::DoesNotCompile(messages), failing, tests, passed, skipped, suspects: Vec::new(), partial: Vec::new() });
            }
        }
        return Ok(Report { outcome: Outcome::Patched { changes, files, tried: 1 }, failing: Vec::new(), tests, passed: tests, skipped: 0, suspects: Vec::new(), partial: Vec::new() });
    }

    // 2. run the tests, recording which functions each one runs
    if testing::tests_of(&prog).is_empty() {
        return Ok(Report { outcome: Outcome::NoTests, failing: Vec::new(), tests: 0, passed: 0, skipped: 0, suspects: Vec::new(), partial: Vec::new() });
    }
    let mut topts = opts.test.clone();
    topts.coverage = true;
    let before = testing::run(&prog, entry, &topts)?;
    let tests = before.results.len();
    let (passed, skipped) = (before.count(Status::Pass), before.count(Status::Skip));
    if before.passed() {
        return Ok(Report { outcome: Outcome::NothingToDo, failing: Vec::new(), tests, passed, skipped, suspects: Vec::new(), partial: Vec::new() });
    }
    let failing = failing_of(&before);

    // 3. fault localization
    let suspects = localize(&prog, &before);

    // 4. search, with a time limit per test that a correct program comfortably meets: a changed
    // loop condition can make a test run forever
    let longest = before.results.iter().map(|r| r.duration).max().unwrap_or_default();
    let mut sopts = opts.test.clone();
    sopts.coverage = false;
    sopts.timeout = (longest * 10).max(Duration::from_secs(2)).min(opts.test.timeout);
    let want: Vec<(String, Status)> = verdicts(&before).into_iter().map(|(n, s)| (n, if s == Status::Fail { Status::Pass } else { s })).collect();
    let footprint = crate::driver::footprint(&prog);
    let mut candidates = Vec::new();
    for s in suspects.iter().filter(|s| s.score > 0.0).take(opts.max_functions) {
        candidates.extend(changes_in(&prog, s.func));
    }
    let (mut tried, mut compiled, mut out_of_time) = (0, 0, false);
    let was = verdicts(&before);
    let mut partial: Vec<Partial> = Vec::new();
    let mut covered: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let started = std::time::Instant::now();
    for c in candidates.into_iter().take(opts.max_candidates) {
        if opts.time_limit.map_or(false, |limit| started.elapsed() >= limit) {
            out_of_time = true;
            break;
        }
        tried += 1;
        let Some(sf) = prog.sources.files.iter().find(|f| f.path == c.path) else { continue };
        let mut text = sf.text.clone();
        text.replace_range(c.lo..c.hi, &c.replacement);
        let overlay: HashMap<PathBuf, String> = [(PathBuf::from(&c.path), text.clone())].into_iter().collect();
        let Ok((patched, pdiags)) = load(entry, &overlay) else { continue };
        if pdiags.has_errors() {
            continue;
        }
        compiled += 1;
        // 5. verification: every test passes, and the program touches and trusts the same things
        if crate::driver::footprint(&patched).0 != footprint.0 || crate::driver::footprint(&patched).1.len() != footprint.1.len() {
            continue;
        }
        let Ok(after) = testing::run(&patched, entry, &sopts) else { continue };
        if verdicts(&after) == want {
            let files: BTreeMap<String, String> = [(c.path.clone(), text)].into_iter().collect();
            return Ok(Report { outcome: Outcome::Patched { changes: vec![c], files, tried }, failing, tests, passed, skipped, suspects, partial: Vec::new() });
        }
        // a partial fix: some failing tests pass now, and every other test does what it did
        if let Some(fixes) = partial_fix(&was, &after) {
            if fixes.iter().any(|f| !covered.contains(f)) {
                covered.extend(fixes.iter().cloned());
                partial.push(Partial { change: c, fixes });
                if covered.len() == failing.len() {
                    break;
                }
            }
        }
    }
    // independent faults: the partial fixes together, when they cover every failing test
    if partial.len() > 1 && covered.len() == failing.len() {
        if let Some((changes, files)) = combine(&prog, &partial) {
            let overlay: HashMap<PathBuf, String> = files.iter().map(|(p, t)| (PathBuf::from(p), t.clone())).collect();
            if let Ok((patched, pdiags)) = load(entry, &overlay) {
                let same_reach = || {
                    let fp = crate::driver::footprint(&patched);
                    fp.0 == footprint.0 && fp.1.len() == footprint.1.len()
                };
                if !pdiags.has_errors() && same_reach() {
                    if let Ok(after) = testing::run(&patched, entry, &sopts) {
                        if verdicts(&after) == want {
                            return Ok(Report { outcome: Outcome::Patched { changes, files, tried }, failing, tests, passed, skipped, suspects, partial: Vec::new() });
                        }
                    }
                }
            }
        }
    }
    Ok(Report { outcome: Outcome::NotFound { tried, compiled, out_of_time }, failing, tests, passed, skipped, suspects, partial })
}

/// The failing tests that pass after a change, when every other test does what it did before.
fn partial_fix(was: &[(String, Status)], after: &TestReport) -> Option<Vec<String>> {
    let now: HashMap<String, Status> = verdicts(after).into_iter().collect();
    let mut fixes = Vec::new();
    for (name, before) in was {
        let after = *now.get(name)?;
        match (before, after) {
            (Status::Fail, Status::Pass) => fixes.push(name.split_once("::").map_or(name.as_str(), |(_, n)| n).to_string()),
            (Status::Fail, _) => {}
            (b, a) if *b == a => {}
            _ => return None,
        }
    }
    if fixes.is_empty() {
        None
    } else {
        Some(fixes)
    }
}

/// The partial fixes applied together, when no two are on the same line: the changes and the
/// changed files.
fn combine(prog: &Program, partial: &[Partial]) -> Option<(Vec<Change>, BTreeMap<String, String>)> {
    let mut by_path: BTreeMap<&str, Vec<&Change>> = BTreeMap::new();
    for p in partial {
        by_path.entry(p.change.path.as_str()).or_default().push(&p.change);
    }
    let mut files = BTreeMap::new();
    for (path, mut cs) in by_path {
        let text = &prog.sources.files.iter().find(|f| f.path == path)?.text;
        let line = |at: usize| text[..at].matches('\n').count();
        cs.sort_by_key(|c| c.lo);
        if cs.windows(2).any(|w| line(w[0].hi) >= line(w[1].lo)) {
            return None;
        }
        let mut new = text.clone();
        for c in cs.iter().rev() {
            new.replace_range(c.lo..c.hi, &c.replacement);
        }
        files.insert(path.to_string(), new);
    }
    Some((partial.iter().map(|p| p.change.clone()).collect(), files))
}

fn failing_of(r: &TestReport) -> Vec<Failure> {
    r.results
        .iter()
        .filter(|t| t.status == Status::Fail)
        .map(|t| Failure { name: t.name.clone(), module: t.module.clone(), message: t.message.clone().unwrap_or_default(), file: t.file.clone(), line: t.line })
        .collect()
}

/// The machine-applicable fixes of the compile errors, as whole files, and the changes.
fn certain_fixes(prog: &Program, diags: &Diags) -> (BTreeMap<String, String>, Vec<Change>) {
    let mut by_file: BTreeMap<u32, Vec<(Span, String, String)>> = BTreeMap::new();
    for d in diags.list.iter().filter(|d| d.is_error()) {
        if let Some(fx) = &d.fix {
            if prog.module(0).file == fx.span.file || prog.modules.iter().any(|m| m.file == fx.span.file && m.is_library()) {
                continue; // never the prelude or the standard library
            }
            by_file.entry(fx.span.file.0).or_default().push((fx.span, fx.replacement.clone(), format!("{} ({})", fx.message, d.code)));
        }
    }
    let mut files = BTreeMap::new();
    let mut changes = Vec::new();
    for (file, mut fixes) in by_file {
        fixes.sort_by_key(|(s, _, _)| (std::cmp::Reverse(s.lo), std::cmp::Reverse(s.hi)));
        let sf = prog.sources.file(crate::diag::FileId(file));
        let mut text = sf.text.clone();
        let mut last_lo = u32::MAX;
        for (span, rep, msg) in fixes {
            if span.hi > last_lo {
                continue;
            }
            let original = text[span.lo as usize..span.hi as usize].to_string();
            text.replace_range(span.lo as usize..span.hi as usize, &rep);
            last_lo = span.lo;
            changes.push(Change { path: sf.path.clone(), lo: span.lo as usize, hi: span.hi as usize, original, replacement: rep, kind: msg, func: None });
        }
        files.insert(sf.path.clone(), text);
    }
    changes.reverse();
    (files, changes)
}

/// Ochiai suspiciousness of every function the tests ran: failing(f) / sqrt(all failing *
/// (failing(f) + passing(f))).
fn localize(prog: &Program, report: &TestReport) -> Vec<Suspect> {
    let failed: Vec<&testing::TestResult> = report.results.iter().filter(|r| r.status == Status::Fail).collect();
    let passed: Vec<&testing::TestResult> = report.results.iter().filter(|r| r.status == Status::Pass).collect();
    let total_failed = failed.len().max(1) as f64;
    let mut counts: BTreeMap<FnId, (usize, usize)> = BTreeMap::new();
    for r in &failed {
        for f in &r.covered {
            counts.entry(*f).or_default().0 += 1;
        }
    }
    for r in &passed {
        for f in &r.covered {
            counts.entry(*f).or_default().1 += 1;
        }
    }
    // where the failing tests panicked
    let panic_sites: Vec<(String, u32)> = failed
        .iter()
        .filter_map(|r| r.panic.as_ref())
        .filter_map(|(_, at)| {
            let mut parts = at.rsplitn(3, ':');
            let _col = parts.next()?;
            let line: u32 = parts.next()?.parse().ok()?;
            Some((parts.next()?.to_string(), line))
        })
        .collect();
    let mut out: Vec<Suspect> = Vec::new();
    for (f, (ef, ep)) in counts {
        let fd = prog.func(f);
        if fd.is_test || !fd.is_user() || prog.module(fd.module).is_library() {
            continue;
        }
        let Some(decl) = prog.fn_decl(f) else { continue };
        let (file, line, _) = prog.sources.location(fd.span);
        let (_, end_line, _) = prog.sources.location(Span::new(decl.span.file, decl.body.as_ref().map_or(decl.span.hi, |b| b.span.hi), 0));
        let panicked_here = panic_sites.iter().any(|(pf, pl)| (pf.ends_with(file) || file.ends_with(pf.as_str())) && *pl >= line && *pl <= end_line);
        let score = ef as f64 / (total_failed * (ef + ep) as f64).sqrt();
        out.push(Suspect { func: f, name: fd.name.clone(), file: file.to_string(), line, score, failing: ef, passing: ep, panicked_here });
    }
    out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then(b.panicked_here.cmp(&a.panicked_here)).then(a.file.cmp(&b.file)).then(a.line.cmp(&b.line)));
    out
}

/// Candidate changes in one function's body, most promising first.
fn changes_in(prog: &Program, f: FnId) -> Vec<Change> {
    if !matches!(prog.func(f).kind, FnKind::User(_)) {
        return Vec::new();
    }
    let Some(decl) = prog.fn_decl(f) else { return Vec::new() };
    let Some(body) = &decl.body else { return Vec::new() };
    let sf = prog.sources.file(body.span.file);
    let text = sf.text.as_str();
    let name = prog.func(f).name.clone();
    // (priority, position, change)
    let found: RefCell<Vec<(u8, usize, Change)>> = RefCell::new(Vec::new());
    let add = |prio: u8, lo: usize, hi: usize, rep: String, kind: String| {
        if lo < hi && hi <= text.len() {
            let c = Change { path: sf.path.clone(), lo, hi, original: text[lo..hi].to_string(), replacement: rep, kind, func: Some(name.clone()) };
            found.borrow_mut().push((prio, lo, c));
        }
    };
    walk_block(body, &mut |e| expr_changes(e, text, &add), &mut |s| stmt_changes(s, text, &add));
    let mut found = found.into_inner();
    found.sort_by_key(|(p, at, _)| (*p, *at));
    found.into_iter().map(|(_, _, c)| c).collect()
}

type Add<'a> = dyn Fn(u8, usize, usize, String, String) + 'a;

/// The operator written between two expressions: its position and text, when nothing but blank
/// space surrounds it.
fn operator_between(text: &str, lo: usize, hi: usize) -> Option<(usize, &str)> {
    let gap = text.get(lo..hi)?;
    let spelled = gap.trim();
    if spelled.is_empty() || spelled.contains(char::is_whitespace) || spelled.contains("//") || spelled.contains("/*") {
        return None;
    }
    Some((lo + gap.find(spelled)?, spelled))
}

fn expr_changes(e: &Expr, text: &str, add: &Add) {
    match &e.kind {
        ExprKind::Binary { op, lhs, rhs } => {
            let Some((at, spelled)) = operator_between(text, lhs.span.hi as usize, rhs.span.lo as usize) else { return };
            // (replacement, priority): boundary mistakes first
            let swaps: &[(&str, u8)] = match op {
                BinOp::Lt => &[("<=", 0), (">", 5)],
                BinOp::Le => &[("<", 0), (">=", 5)],
                BinOp::Gt => &[(">=", 0), ("<", 5)],
                BinOp::Ge => &[(">", 0), ("<=", 5)],
                BinOp::Eq => &[("!=", 1)],
                BinOp::Ne => &[("==", 1)],
                BinOp::And => &[("||", 3)],
                BinOp::Or => &[("&&", 3)],
                BinOp::Add => &[("-", 6)],
                BinOp::Sub => &[("+", 6)],
                _ => &[],
            };
            for (rep, prio) in swaps {
                add(*prio, at, at + spelled.len(), rep.to_string(), format!("`{}` -> `{}`", spelled, rep));
            }
        }
        ExprKind::Int(v) => {
            let (lo, hi) = (e.span.lo as usize, e.span.hi as usize);
            add(1, lo, hi, (v + 1).to_string(), format!("{} -> {}", v, v + 1));
            if *v > 0 {
                add(1, lo, hi, (v - 1).to_string(), format!("{} -> {}", v, v - 1));
            }
        }
        ExprKind::If { cond, .. } => negate(cond, text, add),
        ExprKind::MethodCall { method, .. } if method.name == "min" || method.name == "max" => {
            let other = if method.name == "min" { "max" } else { "min" };
            add(4, method.span.lo as usize, method.span.hi as usize, other.to_string(), format!("`{}` -> `{}`", method.name, other));
        }
        _ => {}
    }
}

fn negate(cond: &Expr, text: &str, add: &Add) {
    let (lo, hi) = (cond.span.lo as usize, cond.span.hi as usize);
    if let Some(c) = text.get(lo..hi) {
        add(4, lo, hi, format!("!({})", c), format!("condition `{}` negated", c));
    }
}

fn stmt_changes(s: &StmtKind, text: &str, add: &Add) {
    match s {
        StmtKind::For { iter: ForIter::Range { start, end, inclusive }, .. } => {
            if let Some((at, spelled)) = operator_between(text, start.span.hi as usize, end.span.lo as usize) {
                let (rep, kind) = if *inclusive { ("..", "the range's end left out (`..=` -> `..`)") } else { ("..=", "the range's end included (`..` -> `..=`)") };
                if spelled == ".." || spelled == "..=" {
                    add(2, at, at + spelled.len(), rep.to_string(), kind.to_string());
                }
            }
        }
        StmtKind::While { cond, .. } => negate(cond, text, add),
        _ => {}
    }
}

/// Visit every expression and statement of a block.
fn walk_block(b: &Block, e: &mut dyn FnMut(&Expr), s: &mut dyn FnMut(&StmtKind)) {
    for st in &b.stmts {
        s(&st.kind);
        match &st.kind {
            StmtKind::Let { init, .. } => walk(init, e, s),
            StmtKind::Assign { target, value, .. } => {
                walk(target, e, s);
                walk(value, e, s);
            }
            StmtKind::Expr(x) | StmtKind::Return(Some(x)) => walk(x, e, s),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body } => {
                walk(cond, e, s);
                walk_block(body, e, s);
            }
            StmtKind::WhileLet { scrut, body, .. } => {
                walk(scrut, e, s);
                walk_block(body, e, s);
            }
            StmtKind::For { iter, body, .. } => {
                match iter {
                    ForIter::Range { start, end, .. } => {
                        walk(start, e, s);
                        walk(end, e, s);
                    }
                    ForIter::Each(x) => walk(x, e, s),
                }
                walk_block(body, e, s);
            }
        }
    }
}

fn walk(x: &Expr, e: &mut dyn FnMut(&Expr), s: &mut dyn FnMut(&StmtKind)) {
    e(x);
    match &x.kind {
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(y, _) = p {
                    walk(y, e, s);
                }
            }
        }
        ExprKind::Field { base, .. } => walk(base, e, s),
        ExprKind::Call { callee, args } => {
            walk(callee, e, s);
            for a in args {
                walk(&a.expr, e, s);
            }
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            walk(receiver, e, s);
            for a in args {
                walk(&a.expr, e, s);
            }
        }
        ExprKind::Index { base, index } => {
            walk(base, e, s);
            walk(index, e, s);
        }
        ExprKind::Unary { expr, .. } | ExprKind::Try(expr) => walk(expr, e, s),
        ExprKind::Binary { lhs, rhs, .. } => {
            walk(lhs, e, s);
            walk(rhs, e, s);
        }
        ExprKind::StructLit { fields, .. } => {
            for f in fields {
                walk(&f.value, e, s);
            }
        }
        ExprKind::List(items) => {
            for y in items {
                walk(y, e, s);
            }
        }
        ExprKind::If { cond, then, els } => {
            walk(cond, e, s);
            walk_block(then, e, s);
            if let Some(y) = els {
                walk(y, e, s);
            }
        }
        ExprKind::IfLet { scrut, then, els, .. } => {
            walk(scrut, e, s);
            walk_block(then, e, s);
            if let Some(y) = els {
                walk(y, e, s);
            }
        }
        ExprKind::Match { scrut, arms } => {
            walk(scrut, e, s);
            for a in arms {
                if let Some(g) = &a.guard {
                    walk(g, e, s);
                }
                walk(&a.body, e, s);
            }
        }
        ExprKind::Block(b) | ExprKind::Unsafe { block: b, .. } => walk_block(b, e, s),
        _ => {}
    }
}

/// A unified diff of the verified patch, line by line.
pub fn diff(report: &Report) -> String {
    let Outcome::Patched { changes, .. } = &report.outcome else {
        return String::new();
    };
    diff_changes(changes)
}

/// A unified diff of changes to the files on disk, one hunk per change.
pub fn diff_changes(changes: &[Change]) -> String {
    let mut out = String::new();
    let mut by_path: BTreeMap<&str, Vec<&Change>> = BTreeMap::new();
    for c in changes {
        by_path.entry(c.path.as_str()).or_default().push(c);
    }
    for (path, cs) in by_path {
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        out.push_str(&format!("--- a/{}\n+++ b/{}\n", path, path));
        for c in cs {
            let start = text[..c.lo].rfind('\n').map_or(0, |i| i + 1);
            let end = text[c.hi..].find('\n').map_or(text.len(), |i| c.hi + i);
            let line = text[..c.lo].matches('\n').count() + 1;
            let old = &text[start..end];
            let new = format!("{}{}{}", &text[start..c.lo], c.replacement, &text[c.hi..end]);
            let old_lines: Vec<&str> = old.lines().collect();
            let new_lines: Vec<&str> = new.lines().collect();
            out.push_str(&format!("@@ -{},{} +{},{} @@\n", line, old_lines.len().max(1), line, new_lines.len().max(1)));
            for l in &old_lines {
                out.push_str(&format!("-{}\n", l));
            }
            for l in &new_lines {
                out.push_str(&format!("+{}\n", l));
            }
        }
    }
    out
}

impl Report {
    pub fn text(&self) -> String {
        let mut out = String::new();
        if !self.failing.is_empty() {
            out.push_str(&format!("{} of {} tests fail:\n", self.failing.len(), self.tests));
            for f in &self.failing {
                out.push_str(&format!("  {:?}: {}\n", f.name, f.message));
            }
        }
        if !self.suspects.is_empty() {
            out.push_str("where the fault probably is (Ochiai suspiciousness from the tests' coverage):\n");
            for s in self.suspects.iter().take(5) {
                let mark = if s.panicked_here { "  (a failing test stopped here)" } else { "" };
                out.push_str(&format!("  {:.2}  {}  {}:{}{}\n", s.score, s.name, s.file, s.line, mark));
            }
        }
        match &self.outcome {
            Outcome::NothingToDo => out.push_str(&format!("all {} tests pass: nothing to repair\n", self.tests)),
            Outcome::NoTests => out.push_str("the program has no tests, so nothing says what \"working\" means: write tests first\n"),
            Outcome::DoesNotCompile(msgs) => {
                out.push_str("the program does not compile, and the compiler has no certain fix that makes it compile and pass its tests:\n");
                for m in msgs {
                    out.push_str(m);
                    out.push('\n');
                }
            }
            Outcome::Patched { changes, tried, .. } => {
                let what = if changes.iter().all(|c| c.func.is_none()) { "the compiler's certain fixes" } else { "this change" };
                out.push_str(&format!("{} make{} every test pass (candidates tried: {}):\n", what, if changes.len() == 1 && what == "this change" { "s" } else { "" }, tried));
                for c in changes {
                    out.push_str(&format!("  {}{}: {}\n", c.path, c.func.as_ref().map(|f| format!(" in {}", f)).unwrap_or_default(), c.kind));
                }
                out.push_str(&diff(self));
                out.push_str("verified: it compiles, every test passes, and the program's effects and trusted foreign code are unchanged\n");
            }
            Outcome::NotFound { tried, compiled, out_of_time } => {
                let stopped = if *out_of_time { ", when the time limit stopped the search" } else { "" };
                out.push_str(&format!(
                    "no single-token change in the most suspicious functions makes every test pass ({} tried, {} compiled{}); the fault needs a person or an agent, starting with the functions above\n",
                    tried, compiled, stopped
                ));
                if !self.partial.is_empty() {
                    out.push_str("these changes each make some of the failing tests pass, and change no other test's result (verified one at a time):\n");
                    for p in &self.partial {
                        let names: Vec<String> = p.fixes.iter().map(|n| format!("{:?}", n)).collect();
                        out.push_str(&format!("  {}{}: {}; fixes {}\n", p.change.path, p.change.func.as_ref().map(|f| format!(" in {}", f)).unwrap_or_default(), p.change.kind, names.join(", ")));
                        out.push_str(&diff_changes(std::slice::from_ref(&p.change)));
                    }
                }
            }
        }
        out
    }

    pub fn json(&self) -> Json {
        let outcome = match &self.outcome {
            Outcome::NothingToDo => "nothing_to_do",
            Outcome::NoTests => "no_tests",
            Outcome::DoesNotCompile(_) => "does_not_compile",
            Outcome::Patched { .. } => "patched",
            Outcome::NotFound { .. } => "not_found",
        };
        let mut fields = vec![
            ("format", Json::Int(crate::intel::FORMAT_VERSION as i64)),
            ("outcome", Json::str(outcome)),
            ("tests", Json::Int(self.tests as i64)),
            (
                "failing",
                Json::Arr(
                    self.failing
                        .iter()
                        .map(|f| Json::obj(vec![("name", Json::str(&f.name)), ("message", Json::str(&f.message)), ("file", Json::str(&f.file)), ("line", Json::Int(f.line as i64))]))
                        .collect(),
                ),
            ),
            (
                "suspects",
                Json::Arr(
                    self.suspects
                        .iter()
                        .map(|s| {
                            Json::obj(vec![
                                ("function", Json::str(&s.name)),
                                ("file", Json::str(&s.file)),
                                ("line", Json::Int(s.line as i64)),
                                ("score", Json::str(&format!("{:.3}", s.score))),
                                ("failing_tests", Json::Int(s.failing as i64)),
                                ("passing_tests", Json::Int(s.passing as i64)),
                                ("panicked_here", Json::Bool(s.panicked_here)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ];
        match &self.outcome {
            Outcome::Patched { changes, tried, .. } => {
                fields.push(("tried", Json::Int(*tried as i64)));
                fields.push((
                    "changes",
                    Json::Arr(
                        changes
                            .iter()
                            .map(|c| {
                                Json::obj(vec![
                                    ("file", Json::str(&c.path)),
                                    ("start", Json::Int(c.lo as i64)),
                                    ("end", Json::Int(c.hi as i64)),
                                    ("original", Json::str(&c.original)),
                                    ("replacement", Json::str(&c.replacement)),
                                    ("kind", Json::str(&c.kind)),
                                ])
                            })
                            .collect(),
                    ),
                ));
                fields.push(("diff", Json::str(&diff(self))));
            }
            Outcome::NotFound { tried, compiled, out_of_time } => {
                fields.push(("tried", Json::Int(*tried as i64)));
                fields.push(("compiled", Json::Int(*compiled as i64)));
                fields.push(("out_of_time", Json::Bool(*out_of_time)));
                fields.push((
                    "partial",
                    Json::Arr(
                        self.partial
                            .iter()
                            .map(|p| {
                                Json::obj(vec![
                                    ("file", Json::str(&p.change.path)),
                                    ("start", Json::Int(p.change.lo as i64)),
                                    ("end", Json::Int(p.change.hi as i64)),
                                    ("original", Json::str(&p.change.original)),
                                    ("replacement", Json::str(&p.change.replacement)),
                                    ("kind", Json::str(&p.change.kind)),
                                    ("fixes", Json::strs(p.fixes.iter().cloned())),
                                    ("diff", Json::str(diff_changes(std::slice::from_ref(&p.change)))),
                                ])
                            })
                            .collect(),
                    ),
                ));
            }
            Outcome::DoesNotCompile(m) => fields.push(("errors", Json::Arr(m.iter().map(|x| Json::str(x)).collect()))),
            _ => {}
        }
        Json::obj(fields)
    }
}
