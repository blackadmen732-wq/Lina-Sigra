// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Sigra PR Guardian: `sigra review` reviews a change with the compiler's facts and explains
//! what is wrong with it.
//!
//! For each program the change touches, the review reports, with files and lines:
//!
//! - errors, each with the error index's explanation (ownership and borrowing errors included),
//!   and the compiler's own fix when it has one that makes the program compile;
//! - effects the program gains, each with the call path that explains it; foreign code it starts
//!   to trust; new `unsafe` code;
//! - contract clauses removed or added; tests removed or edited;
//! - the tests: which fail, and for each whether it passed before the change (a regression), is
//!   new, or was failing already. A test that failed before the change is reported but is not the
//!   change's doing;
//! - for failing tests, where the fault probably is (the repair engine's localization) and, when
//!   the engine finds one, a verified fix as a diff;
//! - what the change does: files, functions, types, constants and calls (the gate's facts).
//!
//! The verdict is "looks good" or "needs attention", with the reasons. The gate's policy flags
//! approve effects, foreign code, `unsafe` code and changes to contracts and tests. The report is
//! text, JSON, Markdown (a pull request comment, see `integrations/github`) or GitHub annotations
//! (the findings on the changed lines).
//!
//! The review reads, builds and tests; it never edits a file, commits, pushes or merges. A fix is
//! a suggestion that a person applies (`sigra repair --apply`).

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::diag::Diags;
use crate::gate::{self, Policy};
use crate::intel::Json;
use crate::repair::{self, Outcome};
use crate::semantic::types::effect_covers;
use crate::testing::{self, Status};

/// The first line of the Markdown report; the GitHub integration finds its comment by it.
pub const MARKER: &str = "<!-- sigra-review -->";

/// GitHub keeps comments of up to 65536 characters; the Markdown report stays below this.
const COMMENT_LIMIT: usize = 60_000;

/// One program to review.
pub struct Target {
    /// How the report names it: the project's name, or the entry file.
    pub name: String,
    pub entry: PathBuf,
    /// How its tests run: effects granted, link arguments, time limit.
    pub test: testing::Options,
}

pub struct Options {
    /// The git revision the change is compared with.
    pub base: String,
    pub policy: Policy,
    /// How many candidate fixes the repair engine may try for failing tests (0: only localize).
    pub max_candidates: usize,
    /// How long the search for a fix may take, per program.
    pub fix_time: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options { base: "HEAD".into(), policy: Policy::default(), max_candidates: 100, fix_time: Duration::from_secs(120) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Warning,
    Notice,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warning => "warning",
            Level::Notice => "notice",
        }
    }
}

/// A fact about the change, at a place in the code when it has one.
#[derive(Clone, Debug)]
pub struct Finding {
    pub level: Level,
    /// `error`, `test`, `fix`, `fault`, `effect`, `foreign`, `unsafe`, `contract`, `test-change`,
    /// `warning` or `unreachable`.
    pub kind: &'static str,
    /// The file, from the top of the git repository (or from the current directory).
    pub file: Option<String>,
    pub line: u32,
    pub title: String,
    pub message: String,
    /// For errors and warnings: the compiler's whole diagnostic, with its notes and help.
    pub detail: Option<String>,
}

/// What a failing test did before the change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Before {
    Passed,
    Failed,
    Skipped,
    /// The test is new.
    New,
    /// The base could not be tested.
    Unknown,
}

impl Before {
    pub fn as_str(self) -> &'static str {
        match self {
            Before::Passed => "passed",
            Before::Failed => "failed",
            Before::Skipped => "skipped",
            Before::New => "new",
            Before::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FailingTest {
    pub name: String,
    pub module: String,
    pub message: String,
    pub file: String,
    pub line: u32,
    pub before: Before,
}

#[derive(Clone, Debug, Default)]
pub struct Tests {
    /// Why the tests did not run, when they did not.
    pub not_run: Option<String>,
    pub total: usize,
    pub passed: usize,
    pub skipped: usize,
    pub failing: Vec<FailingTest>,
    /// Why it is unknown what the failing tests did before the change, when it is.
    pub base_unknown: Option<String>,
}

/// A function and how likely it is to hold the fault (see `repair`).
#[derive(Clone, Debug)]
pub struct Suspect {
    pub name: String,
    pub file: String,
    pub line: u32,
    pub score: f64,
    pub failing: usize,
    pub passing: usize,
    pub panicked_here: bool,
    /// The change added or changed this function.
    pub changed: bool,
}

/// A verified fix, as a suggestion.
#[derive(Clone, Debug)]
pub struct Fix {
    /// What changes, in words.
    pub kind: String,
    pub function: Option<String>,
    pub file: String,
    pub line: u32,
    /// A unified diff, with paths from the top of the repository.
    pub diff: String,
    /// The compiler's fixes for errors (rather than a change found by the repair search).
    pub compiler: bool,
    /// For a partial fix, the failing tests it makes pass; empty when it makes all of them pass.
    pub fixes: Vec<String>,
}

/// The review of one program.
pub struct Review {
    pub name: String,
    pub entry: String,
    /// The gate's facts and reasons, with the review's reasons about the tests added.
    pub gate: gate::Report,
    pub tests: Tests,
    pub suspects: Vec<Suspect>,
    /// A verified fix for every failing test, or partial fixes, each verified on its own.
    pub fixes: Vec<Fix>,
    /// When failing tests were searched for a fix and none was found: (tried, compiled, out of time).
    pub search: Option<(usize, usize, bool)>,
    pub findings: Vec<Finding>,
}

impl Review {
    pub fn looks_good(&self) -> bool {
        self.gate.reasons.is_empty()
    }
}

/// Turns the compiler's paths into paths from the top of the git repository, as GitHub shows
/// them.
struct Paths {
    cwd: PathBuf,
    top: PathBuf,
    /// The entry's directory: the gate's paths are relative to it.
    entry_dir: PathBuf,
}

impl Paths {
    fn new(entry: &Path) -> Paths {
        let cwd = std::env::current_dir().unwrap_or_default();
        let entry_dir = gate::normalize(&gate::absolute(&cwd, entry)).parent().map(Path::to_path_buf).unwrap_or_else(|| cwd.clone());
        let top = gate::git(&entry_dir, &["rev-parse", "--show-toplevel"]).map(|t| PathBuf::from(t.trim())).unwrap_or_else(|_| cwd.clone());
        let top = std::fs::canonicalize(&top).unwrap_or(top);
        Paths { cwd, top, entry_dir }
    }

    /// A path as the compiler reports it: relative to the current directory.
    fn of(&self, p: &str) -> String {
        self.show(&gate::absolute(&self.cwd, Path::new(p)))
    }

    /// A path as the gate reports it: relative to the entry's directory.
    fn of_gate(&self, p: &str) -> String {
        self.show(&self.entry_dir.join(p))
    }

    /// Program output with the absolute paths of the repository shortened, as in the report.
    fn tidy(&self, text: &str) -> String {
        let top = format!("{}/", self.top.to_string_lossy());
        text.replace(&top, "")
    }

    fn show(&self, abs: &Path) -> String {
        let abs = gate::normalize(abs);
        // git reports the top with symbolic links resolved: resolve the directory the same way
        let abs = match (abs.parent(), abs.file_name()) {
            (Some(dir), Some(name)) => std::fs::canonicalize(dir).map(|d| d.join(name)).unwrap_or_else(|_| abs.clone()),
            _ => abs.clone(),
        };
        abs.strip_prefix(&self.top).unwrap_or(&abs).to_string_lossy().replace('\\', "/")
    }
}

fn key(module: &str, name: &str) -> String {
    format!("{}::{}", module, name)
}

/// The results of the tests as the program was in revision `rev`, by test.
fn base_results(entry: &Path, rev: &str, test: &testing::Options) -> Result<HashMap<String, Status>, String> {
    let mut git = gate::GitLoader::new(rev, entry)?;
    let mut diags = Diags::default();
    let prog = crate::semantic::analyze(entry, &mut git, &mut diags).map_err(|e| format!("the program could not be loaded from {}: {}", rev, e))?;
    if diags.has_errors() {
        return Err(format!("the program does not compile in {}", rev));
    }
    let mut opts = test.clone();
    opts.coverage = false;
    opts.filter = None;
    let report = testing::run(&prog, entry, &opts).map_err(|e| format!("the tests of {} could not run: {}", rev, e))?;
    Ok(report.results.iter().map(|t| (key(&t.module, &t.name), t.status)).collect())
}

/// Review one program: compare it with the base, run its tests, explain what is wrong.
pub fn review(target: &Target, opts: &Options) -> Result<Review, String> {
    let entry = target.entry.as_path();
    let paths = Paths::new(entry);
    let shown_entry = paths.of(&entry.to_string_lossy());
    let cur = gate::current(entry)?;
    let (_, before) = gate::baseline(entry, Some(&opts.base), None)?;
    let mut policy = opts.policy.clone();
    // the review runs the tests itself, once, with coverage for the fault localization
    policy.run_tests = false;
    let mut report = gate::compare(&shown_entry, &opts.base, &before, &cur.snapshot, &policy);
    // paths from the top of the repository, in the facts and in the reasons
    rebase_report(&mut report, &paths);
    gate::redecide(&mut report, &policy);

    // the tests, through the repair engine: their results, where the fault is, a verified fix
    let mut tests = Tests::default();
    let mut rep: Option<repair::Report> = None;
    let ropts = repair::Options { test: target.test.clone(), max_candidates: opts.max_candidates, max_functions: 5, time_limit: Some(opts.fix_time) };
    if !cur.complete {
        tests.not_run = Some("the program does not compile".into());
        // the compiler's fixes, when they make the program compile and pass its tests
        rep = repair::repair(entry, &ropts).ok().filter(|r| matches!(r.outcome, Outcome::Patched { .. }));
    } else if !testing::tests_of(&cur.prog).is_empty() {
        match repair::repair(entry, &ropts) {
            Ok(r) => {
                tests.total = r.tests;
                tests.passed = r.passed;
                tests.skipped = r.skipped;
                tests.failing = r
                    .failing
                    .iter()
                    .map(|f| FailingTest { name: f.name.clone(), module: f.module.clone(), message: paths.tidy(&f.message), file: paths.of(&f.file), line: f.line, before: Before::Unknown })
                    .collect();
                rep = Some(r);
            }
            Err(e) => tests.not_run = Some(e),
        }
    }

    // what the failing tests did before the change
    if !tests.failing.is_empty() {
        if !before.exists {
            tests.failing.iter_mut().for_each(|t| t.before = Before::New);
        } else {
            match base_results(entry, &opts.base, &target.test) {
                Ok(was) => {
                    for t in &mut tests.failing {
                        t.before = match was.get(&key(&t.module, &t.name)) {
                            Some(Status::Pass) => Before::Passed,
                            Some(Status::Fail) => Before::Failed,
                            Some(Status::Skip) => Before::Skipped,
                            None => Before::New,
                        };
                    }
                }
                Err(e) => tests.base_unknown = Some(e),
            }
        }
    }

    // the test run, as a fact of the report, and the review's reasons about it
    if let Some(why) = &tests.not_run {
        report.test_run = Some(gate::TestRun { not_run: Some(why.clone()), ..gate::TestRun::default() });
        if cur.complete {
            report.reasons.push(format!("the tests could not run: {}", why));
            report.reason_kinds.push("tests-not-run");
        }
    } else if tests.total > 0 {
        report.test_run = Some(gate::TestRun {
            passed: tests.passed,
            failed: tests.failing.len(),
            skipped: tests.skipped,
            failures: tests.failing.iter().map(|t| (format!("test {:?}", t.name), t.message.clone())).collect(),
            not_run: None,
        });
    }
    let named = |ts: &[&FailingTest]| {
        let mut s = ts.iter().take(3).map(|t| format!("test {:?}", t.name)).collect::<Vec<_>>().join(", ");
        if ts.len() > 3 {
            s.push_str(", and more");
        }
        s
    };
    let regressions: Vec<&FailingTest> = tests.failing.iter().filter(|t| t.before == Before::Passed).collect();
    if !regressions.is_empty() {
        report.reasons.push(format!("{} that passed before the change {} now: {}", count(regressions.len(), "test", "tests"), fail(regressions.len()), named(&regressions)));
        report.reason_kinds.push("regression");
    }
    let other: Vec<&FailingTest> = tests.failing.iter().filter(|t| !matches!(t.before, Before::Passed | Before::Failed)).collect();
    if !other.is_empty() {
        let new = if other.iter().all(|t| t.before == Before::New) { "new " } else { "" };
        let tests = format!("{} {}{}", other.len(), new, if other.len() == 1 { "test" } else { "tests" });
        report.reasons.push(format!("{} {}: {}", tests, fail(other.len()), named(&other)));
        report.reason_kinds.push("test-failure");
    }

    // the functions the change added or changed
    let mut changed: BTreeSet<(String, u32)> = BTreeSet::new();
    let mut changed_names: BTreeSet<String> = BTreeSet::new();
    for (name, _, _, file, line) in &report.fns_added {
        changed.insert((file.clone(), *line));
        changed_names.insert(name.clone());
    }
    for c in &report.fns_changed {
        changed.insert((c.file.clone(), c.line));
        changed_names.insert(c.name.clone());
    }

    let mut suspects = Vec::new();
    let mut fixes = Vec::new();
    let mut search = None;
    if let Some(r) = &rep {
        suspects = r
            .suspects
            .iter()
            .filter(|s| s.score > 0.0)
            .take(5)
            .map(|s| {
                let file = paths.of(&s.file);
                let changed = changed.contains(&(file.clone(), s.line));
                Suspect { name: s.name.clone(), file, line: s.line, score: s.score, failing: s.failing, passing: s.passing, panicked_here: s.panicked_here, changed }
            })
            .collect();
        match &r.outcome {
            Outcome::Patched { changes, .. } => {
                if let Some(first) = changes.first() {
                    let (file, line) = change_line(first, &paths);
                    fixes.push(Fix {
                        kind: changes.iter().map(|c| c.kind.clone()).collect::<Vec<_>>().join("; "),
                        function: first.func.clone(),
                        file,
                        line,
                        diff: rebase_diff(&repair::diff(r), &paths),
                        compiler: changes.iter().all(|c| c.func.is_none()),
                        fixes: Vec::new(),
                    });
                }
            }
            Outcome::NotFound { tried, compiled, out_of_time } => {
                search = Some((*tried, *compiled, *out_of_time));
                for p in &r.partial {
                    let (file, line) = change_line(&p.change, &paths);
                    fixes.push(Fix {
                        kind: p.change.kind.clone(),
                        function: p.change.func.clone(),
                        file,
                        line,
                        diff: rebase_diff(&repair::diff_changes(std::slice::from_ref(&p.change)), &paths),
                        compiler: false,
                        fixes: p.fixes.clone(),
                    });
                }
            }
            _ => {}
        }
    }

    // the compiler's diagnostics as it prints them, by code and message
    let rendered: HashMap<(&str, &str), String> = cur.diags.list.iter().map(|d| ((d.code, d.message.as_str()), paths.tidy(&crate::diag::render(&cur.prog.sources, d)))).collect();
    let mut rv = Review { name: target.name.clone(), entry: shown_entry, gate: report, tests, suspects, fixes, search, findings: Vec::new() };
    rv.findings = findings(&rv, &cur.snapshot, &paths, &opts.policy, &changed_names, &rendered);
    Ok(rv)
}

/// The gate's paths, which are relative to the entry's directory, from the top of the repository.
fn rebase_report(r: &mut gate::Report, paths: &Paths) {
    for f in &mut r.files {
        f.path = paths.of_gate(&f.path);
    }
    for f in &mut r.fns_added {
        f.3 = paths.of_gate(&f.3);
    }
    for c in &mut r.fns_changed {
        c.file = paths.of_gate(&c.file);
    }
    for t in &mut r.types_added {
        t.1 = paths.of_gate(&t.1);
    }
    for t in &mut r.types_changed {
        t.file = paths.of_gate(&t.file);
    }
    for d in r.errors.iter_mut().chain(r.new_warnings.iter_mut()).chain(r.fixed.iter_mut()) {
        d.file = paths.of_gate(&d.file);
    }
}

/// Where a change is: its file and line.
fn change_line(c: &repair::Change, paths: &Paths) -> (String, u32) {
    let line = std::fs::read_to_string(&c.path).ok().and_then(|t| t.get(..c.lo).map(|before| before.matches('\n').count() as u32 + 1)).unwrap_or(0);
    (paths.of(&c.path), line)
}

/// The repair engine's diff, with paths from the top of the repository.
fn rebase_diff(diff: &str, paths: &Paths) -> String {
    let lines: Vec<&str> = diff.lines().collect();
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        let next = lines.get(i + 1).copied().unwrap_or("");
        let header = if i > 0 { lines[i - 1].starts_with("--- a/") } else { false };
        match (l.strip_prefix("--- a/"), l.strip_prefix("+++ b/")) {
            (Some(p), _) if next.starts_with("+++ b/") => {
                let _ = writeln!(out, "--- a/{}", paths.of(p));
            }
            (_, Some(p)) if header => {
                let _ = writeln!(out, "+++ b/{}", paths.of(p));
            }
            _ => {
                out.push_str(l);
                out.push('\n');
            }
        }
    }
    out
}

fn findings(rv: &Review, now: &gate::Snapshot, paths: &Paths, policy: &Policy, changed_names: &BTreeSet<String>, rendered: &HashMap<(&str, &str), String>) -> Vec<Finding> {
    let r = &rv.gate;
    let out = std::cell::RefCell::new(Vec::new());
    let at = |name: &str| -> (Option<String>, u32) {
        match now.functions.get(name) {
            Some(f) => (Some(paths.of_gate(&f.file)), f.line),
            None => (None, 0),
        }
    };
    let unless = |approved: bool| {
        if approved {
            Level::Notice
        } else {
            Level::Error
        }
    };
    let add = |level, kind, (file, line): (Option<String>, u32), title: String, message: String| out.borrow_mut().push(Finding { level, kind, file, line, title, message, detail: None });
    let set_detail = |detail: Option<String>| {
        if let Some(f) = out.borrow_mut().last_mut() {
            f.detail = detail;
        }
    };
    let detail = |d: &gate::DiagFacts| rendered.get(&(d.code, d.message.as_str())).cloned();

    for d in &r.errors {
        let about = crate::codes::lookup(d.code).map(|c| c.explanation.split("\n\n").next().unwrap_or("")).unwrap_or("");
        let message = if about.is_empty() { d.message.clone() } else { format!("{}\n\n{}", d.message, about) };
        add(Level::Error, "error", (Some(d.file.clone()), d.line), format!("{} {}", d.code, crate::codes::title(d.code)), message);
        set_detail(detail(d));
    }
    for t in &rv.tests.failing {
        let (level, title) = match t.before {
            Before::Passed => (Level::Error, format!("regression: test {:?} passed before the change and fails now", t.name)),
            Before::Failed => (Level::Notice, format!("test {:?} fails, as it did before the change", t.name)),
            Before::New => (Level::Error, format!("the new test {:?} fails", t.name)),
            Before::Skipped | Before::Unknown => (Level::Error, format!("test {:?} fails", t.name)),
        };
        add(level, "test", (Some(t.file.clone()), t.line), title, t.message.clone());
    }
    for f in &rv.fixes {
        let within = f.function.as_ref().map(|n| format!(" in `{}`", n)).unwrap_or_default();
        let (title, message) = if f.compiler {
            ("the compiler's fix".to_string(), format!("{}. With it the program compiles and its tests pass. Apply it with `sigra repair --apply`.", f.kind))
        } else if f.fixes.is_empty() {
            (
                format!("a verified fix{}", within),
                format!("{}. With it every test passes, and the program's effects and trusted foreign code stay the same. Apply it with `sigra repair --apply`.", f.kind),
            )
        } else {
            let names: Vec<String> = f.fixes.iter().map(|n| format!("test {:?}", n)).collect();
            (format!("a verified partial fix{}", within), format!("{}. With it {} {} and no other test's result changes.", f.kind, names.join(", "), if names.len() == 1 { "passes" } else { "pass" }))
        };
        add(Level::Warning, "fix", (Some(f.file.clone()), f.line), title, message);
    }
    // where the fault is, unless a fix for every failing test says it better
    if let (true, Some(s)) = (rv.fixes.iter().all(|f| !f.fixes.is_empty()), rv.suspects.first()) {
        let stopped = if s.panicked_here { "; a failing test stopped here" } else { "" };
        add(
            Level::Warning,
            "fault",
            (Some(s.file.clone()), s.line),
            format!("the fault is probably in `{}`", s.name),
            format!("{} of the {} failing tests run it, and {} of the passing tests (Ochiai suspiciousness {:.2}){}.", s.failing, rv.tests.failing.len(), s.passing, s.score, stopped),
        );
    }
    for (e, path) in &r.effects_added {
        let approved = policy.allow_effects.iter().any(|a| effect_covers(a, e));
        // the function that brought the effect in: the last one on the call path that the change
        // added or changed, or else the last one of the program's own
        let who = path.iter().rev().find(|n| changed_names.contains(*n)).or_else(|| path.iter().rev().find(|n| now.functions.contains_key(*n)));
        let via = if path.is_empty() { String::new() } else { format!(" ({})", path.join(" -> ")) };
        let approve = if approved { " It is approved.".to_string() } else { format!(" Approve it with --allow-effect {}.", e) };
        add(unless(approved), "effect", who.map(|n| at(n)).unwrap_or((None, 0)), format!("new effect `{}`", e), format!("The program can now use `{}`{}.{}", e, via, approve));
    }
    for f in &r.foreign_added {
        add(
            unless(policy.allow_foreign),
            "foreign",
            at(f),
            format!("newly trusted foreign function `{}`", f),
            "The compiler cannot check foreign code: its signature and effects are trusted as declared.".into(),
        );
    }
    for f in &r.unsafe_added {
        add(unless(policy.allow_unsafe), "unsafe", at(f), format!("new `unsafe` code in `{}`", f), "The compiler cannot check this code; a person should read it.".into());
    }
    for c in &r.fns_changed {
        let place = (Some(c.file.clone()), c.line);
        for x in &c.requires_removed {
            add(
                unless(policy.allow_contract_changes),
                "contract",
                place.clone(),
                format!("`{}` lost `requires {}`", c.name, x),
                "Callers may now pass what the function used to reject; check that its body handles it.".into(),
            );
        }
        for x in &c.ensures_removed {
            add(
                unless(policy.allow_contract_changes),
                "contract",
                place.clone(),
                format!("`{}` lost `ensures {}`", c.name, x),
                "The function no longer promises this, and nothing checks it any more. Deleting a failing `ensures` is not a fix.".into(),
            );
        }
        for x in &c.requires_added {
            add(Level::Notice, "contract", place.clone(), format!("`{}` now requires `{}`", c.name, x), "Every caller must meet it; a call that does not panics.".into());
        }
        for x in &c.ensures_added {
            add(Level::Notice, "contract", place.clone(), format!("`{}` now promises `ensures {}`", c.name, x), "The promise is checked when the function returns.".into());
        }
    }
    for t in &r.tests_removed {
        add(unless(policy.allow_test_changes), "test-change", (None, 0), format!("{} was removed", t), "What it checked is no longer checked.".into());
    }
    for (t, what) in &r.tests_changed {
        add(
            unless(policy.allow_test_changes),
            "test-change",
            at(t),
            format!("{} was edited ({})", t, what.join(", ")),
            "An edited test can check something else than before; a person should confirm the new expectation.".into(),
        );
    }
    for d in &r.new_warnings {
        let level = if policy.no_new_warnings { Level::Error } else { Level::Notice };
        add(level, "warning", (Some(d.file.clone()), d.line), format!("{} {}", d.code, crate::codes::title(d.code)), d.message.clone());
        set_detail(detail(d));
    }
    for n in &r.newly_unreachable {
        add(Level::Notice, "unreachable", at(n), format!("`{}` is no longer reachable", n), "Nothing calls it any more; `sigra deadcode` says whether it can be deleted.".into());
    }
    let mut out = out.into_inner();
    out.sort_by(|a, b| a.level.cmp(&b.level).then(a.file.cmp(&b.file)).then(a.line.cmp(&b.line)));
    out
}

/// The projects below the current directory that git tracks (directories with a `sigra.toml`),
/// split into those the change since `base` touches and the others.
pub fn projects(base: &str) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let here = Path::new(".");
    gate::git(here, &["rev-parse", "--verify", "--quiet", &format!("{}^{{commit}}", base)]).map_err(|_| format!("`{}` is not a commit in this repository", base))?;
    let listed = gate::git(here, &["ls-files", "--", crate::project::FILE, &format!("*/{}", crate::project::FILE)])?;
    let (mut touched, mut untouched) = (Vec::new(), Vec::new());
    for f in listed.lines().filter(|l| !l.is_empty()) {
        let file = PathBuf::from(f);
        let dir = match file.parent() {
            Some(d) if !d.as_os_str().is_empty() => d.to_string_lossy().to_string(),
            _ => ".".to_string(),
        };
        let changed = gate::git(here, &["diff", "--name-only", base, "--", &dir])?;
        let added = gate::git(here, &["ls-files", "--others", "--exclude-standard", "--", &dir])?;
        if changed.trim().is_empty() && added.trim().is_empty() {
            untouched.push(file);
        } else {
            touched.push(file);
        }
    }
    Ok((touched, untouched))
}

// ----- reporting -----------------------------------------------------------------------------

/// The reviews of one change.
pub struct Summary {
    pub base: String,
    /// Each program, by name: its review, or why it could not be reviewed.
    pub items: Vec<(String, Result<Review, String>)>,
    /// Projects the change does not touch, which were not reviewed.
    pub unchanged: Vec<String>,
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", n, if n == 1 { one } else { many })
}

fn fail(n: usize) -> &'static str {
    if n == 1 {
        "fails"
    } else {
        "fail"
    }
}

fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

fn longest_run(s: &str, c: char) -> usize {
    let (mut best, mut run) = (0, 0);
    for x in s.chars() {
        run = if x == c { run + 1 } else { 0 };
        best = best.max(run);
    }
    best
}

/// Inline code that shows `s` as it is, whatever it contains: Markdown, mentions and HTML in it
/// are not interpreted.
fn code(s: &str) -> String {
    let s: String = s.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect();
    if s.trim().is_empty() {
        return "(empty)".into();
    }
    let ticks = "`".repeat(longest_run(&s, '`') + 1);
    let pad = if s.starts_with('`') || s.ends_with('`') || s.starts_with(' ') || s.ends_with(' ') { " " } else { "" };
    format!("{}{}{}{}{}", ticks, pad, s, pad, ticks)
}

/// Inline code for a table cell.
fn cell(s: &str) -> String {
    code(s).replace('|', "\\|")
}

/// Text from the compiler that contains names from the program: no mentions and no HTML tags.
fn md_text(s: &str) -> String {
    s.replace('@', "@\u{2060}").replace('<', "<\u{2060}")
}

fn indent(text: &str, by: &str) -> String {
    text.lines().map(|l| if l.is_empty() { "\n".to_string() } else { format!("{}{}\n", by, l) }).collect()
}

/// A fenced code block that no line of `body` can close.
fn fenced(lang: &str, body: &str) -> String {
    let fence = "`".repeat(longest_run(body, '`').max(2) + 1);
    let mut out = format!("{}{}\n{}", fence, lang, body);
    if !body.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&fence);
    out.push('\n');
    out
}

fn tests_line(t: &Tests) -> String {
    match &t.not_run {
        Some(why) => format!("tests not run: {}", why),
        None if t.total == 0 => "no tests".into(),
        None => {
            let mut s = format!("tests: {} passed, {} failed", t.passed, t.failing.len());
            if t.skipped > 0 {
                let _ = write!(s, ", {} skipped", t.skipped);
            }
            s
        }
    }
}

fn change_line_summary(r: &gate::Report) -> String {
    if r.unchanged() {
        "unchanged".into()
    } else {
        format!("{} changed, +{} -{} lines", count(r.files.len(), "file", "files"), r.lines_added, r.lines_removed)
    }
}

fn before_words(b: Before) -> &'static str {
    match b {
        Before::Passed => "passed: a regression",
        Before::Failed => "failed too",
        Before::Skipped => "skipped",
        Before::New => "a new test",
        Before::Unknown => "unknown",
    }
}

fn suspect_note(s: &Suspect) -> String {
    let mut notes = Vec::new();
    if s.changed {
        notes.push("changed by this change");
    }
    if s.panicked_here {
        notes.push("a failing test stopped here");
    }
    notes.join("; ")
}

/// The kinds of findings that have their own section in the reports.
fn shown_apart(kind: &str) -> bool {
    matches!(kind, "error" | "test" | "fix" | "fault")
}

impl Summary {
    pub fn looks_good(&self) -> bool {
        self.items.iter().all(|(_, r)| matches!(r, Ok(rv) if rv.looks_good()))
    }

    fn verdict(&self) -> &'static str {
        if self.looks_good() {
            "looks good"
        } else {
            "needs attention"
        }
    }

    /// One sentence on all the programs.
    fn overview(&self) -> String {
        let good = self.items.iter().filter(|(_, r)| matches!(r, Ok(rv) if rv.looks_good())).count();
        let attention = self.items.iter().filter(|(_, r)| matches!(r, Ok(rv) if !rv.looks_good())).count();
        let broken = self.items.len() - good - attention;
        let mut parts = Vec::new();
        if attention > 0 {
            parts.push(format!("{} {}", count(attention, "program", "programs"), if attention == 1 { "needs attention" } else { "need attention" }));
        }
        if broken > 0 {
            parts.push(format!("{} could not be reviewed", count(broken, "program", "programs")));
        }
        if good > 0 {
            let n = if parts.is_empty() { count(good, "program", "programs") } else { good.to_string() };
            parts.push(format!("{} {}", n, if good == 1 { "looks good" } else { "look good" }));
        }
        if parts.is_empty() {
            return "the change touches no Sigra program".into();
        }
        parts.join(", ")
    }

    pub fn text(&self) -> String {
        let mut out = format!("sigra review: compared with {}\n", self.base);
        for (name, item) in &self.items {
            out.push('\n');
            let rv = match item {
                Ok(rv) => rv,
                Err(e) => {
                    let _ = writeln!(out, "{}: could not be reviewed: {}", name, e);
                    continue;
                }
            };
            let _ = writeln!(out, "{} ({}): {}", rv.name, rv.entry, if rv.looks_good() { "looks good" } else { "needs attention" });
            let _ = writeln!(out, "  {}; {}", change_line_summary(&rv.gate), tests_line(&rv.tests));
            for r in &rv.gate.reasons {
                let _ = writeln!(out, "  - {}", r);
            }
            if !rv.tests.failing.is_empty() {
                out.push_str("  failing tests:\n");
                for t in &rv.tests.failing {
                    let _ = writeln!(out, "    test {:?} at {}:{} (before the change: {})\n      {}", t.name, t.file, t.line, before_words(t.before), clip(&t.message, 500));
                }
                if let Some(why) = &rv.tests.base_unknown {
                    let _ = writeln!(out, "    what they did before the change is unknown: {}", why);
                }
            }
            if !rv.suspects.is_empty() {
                out.push_str("  where the fault probably is (Ochiai suspiciousness from the tests' coverage):\n");
                for s in &rv.suspects {
                    let note = suspect_note(s);
                    let _ = writeln!(out, "    {:.2}  {}  {}:{}{}", s.score, s.name, s.file, s.line, if note.is_empty() { String::new() } else { format!("  ({})", note) });
                }
            }
            if let Some((tried, _, out_of_time)) = rv.search {
                let _ =
                    writeln!(out, "  no single-token change in the most suspicious functions makes every test pass ({} tried{})", tried, if out_of_time { ", stopped by the time limit" } else { "" });
            }
            for f in &rv.fixes {
                let what = if f.compiler {
                    format!("the compiler's fix: {} (apply it with `sigra repair --apply {}`)", f.kind, rv.entry)
                } else if f.fixes.is_empty() {
                    format!("a verified fix: {} (apply it with `sigra repair --apply {}`)", f.kind, rv.entry)
                } else {
                    let names: Vec<String> = f.fixes.iter().map(|n| format!("test {:?}", n)).collect();
                    format!("a verified partial fix: {}; with it {} {}, and no other test's result changes", f.kind, names.join(", "), if names.len() == 1 { "passes" } else { "pass" })
                };
                let _ = writeln!(out, "  {}:", what);
                for l in f.diff.lines() {
                    let _ = writeln!(out, "    {}", l);
                }
            }
            for f in &rv.findings {
                if f.kind == "test" || f.kind == "fix" || f.kind == "fault" {
                    continue;
                }
                let place = f.file.as_ref().map(|p| if f.line > 0 { format!(" {}:{}", p, f.line) } else { format!(" {}", p) }).unwrap_or_default();
                let _ = writeln!(out, "  {}{}: {}", f.level.as_str(), place, f.title);
                let text = f.detail.as_deref().unwrap_or(&f.message);
                out.push_str(&indent(text.trim_end(), "      "));
            }
        }
        if !self.unchanged.is_empty() {
            let _ = writeln!(out, "\nnot reviewed, because the change does not touch them: {}", self.unchanged.join(", "));
        }
        let _ = writeln!(out, "\n{}: {}", self.verdict(), self.overview());
        out
    }

    /// The report as a pull request comment, at most `COMMENT_LIMIT` characters long.
    pub fn markdown(&self) -> String {
        let full = self.markdown_with(true);
        if full.len() <= COMMENT_LIMIT {
            return full;
        }
        let short = self.markdown_with(false);
        if short.len() <= COMMENT_LIMIT {
            return short;
        }
        cut(&short, COMMENT_LIMIT)
    }

    fn markdown_with(&self, full: bool) -> String {
        let rows = if full { 50 } else { 10 };
        let mut out = String::new();
        let _ = writeln!(out, "{}\n## Sigra review: {}\n", MARKER, self.verdict());
        let _ = writeln!(out, "Compared with {}: {}.\n", code(&self.base), self.overview());
        for (name, item) in &self.items {
            let rv = match item {
                Ok(rv) => rv,
                Err(e) => {
                    let _ = writeln!(out, "### {}: could not be reviewed\n\n{}\n", md_text(name), code(e));
                    continue;
                }
            };
            let _ = writeln!(out, "### {}: {}\n", md_text(&rv.name), if rv.looks_good() { "looks good" } else { "needs attention" });
            let _ = writeln!(out, "{} · {} · {}\n", code(&rv.entry), change_line_summary(&rv.gate), md_text(&tests_line(&rv.tests)));
            for r in &rv.gate.reasons {
                let _ = writeln!(out, "- {}", md_text(r));
            }
            if !rv.gate.reasons.is_empty() {
                out.push('\n');
            }

            if !rv.tests.failing.is_empty() {
                out.push_str("**Failing tests**\n\n| Test | Where | Before the change | Why it fails |\n| --- | --- | --- | --- |\n");
                for t in rv.tests.failing.iter().take(rows) {
                    let before = if t.before == Before::Passed { "passed: **a regression**" } else { before_words(t.before) };
                    let _ = writeln!(out, "| {} | {} | {} | {} |", cell(&t.name), cell(&format!("{}:{}", t.file, t.line)), before, cell(&clip(&t.message, 300)));
                }
                if rv.tests.failing.len() > rows {
                    let _ = writeln!(out, "\nand {} more.", rv.tests.failing.len() - rows);
                }
                out.push('\n');
                if let Some(why) = &rv.tests.base_unknown {
                    let _ = writeln!(out, "What these tests did before the change is unknown: {}.\n", md_text(why));
                }
            }
            if !rv.suspects.is_empty() {
                out.push_str("**Where the fault probably is**: the functions that the failing tests run and the passing tests do not (Ochiai suspiciousness, from the tests' coverage).\n\n");
                out.push_str("| Function | Where | Score | Failing tests that run it | Passing tests that run it | Note |\n| --- | --- | --- | --- | --- | --- |\n");
                for s in &rv.suspects {
                    let _ = writeln!(
                        out,
                        "| {} | {} | {:.2} | {} of {} | {} | {} |",
                        cell(&s.name),
                        cell(&format!("{}:{}", s.file, s.line)),
                        s.score,
                        s.failing,
                        rv.tests.failing.len(),
                        s.passing,
                        suspect_note(s)
                    );
                }
                out.push('\n');
            }
            let complete = rv.fixes.iter().find(|f| f.fixes.is_empty());
            if let Some((tried, _, out_of_time)) = rv.search {
                let why = if tried == 0 { " (the search was turned off)".to_string() } else { format!(" ({} tried{})", tried, if out_of_time { ", stopped by the time limit" } else { "" }) };
                if rv.fixes.is_empty() {
                    let start = rv.suspects.first().map(|s| format!(", starting with {}", code(&s.name))).unwrap_or_default();
                    let _ = writeln!(out, "No single-token change in the most suspicious functions makes every test pass{}. The fault needs a person{}.\n", why, start);
                } else {
                    let _ = writeln!(
                        out,
                        "No single-token change makes every failing test pass{}, but each of these makes some of them pass and changes no other test's result. They were verified one at a time.\n",
                        why
                    );
                }
            }
            for f in &rv.fixes {
                let within = f.function.as_ref().map(|n| format!(" in {}", code(n))).unwrap_or_default();
                if f.compiler {
                    let _ = writeln!(out, "**The compiler's fix**: {}. With it the program compiles and its tests pass.\n", md_text(&f.kind));
                } else if f.fixes.is_empty() {
                    let _ = writeln!(out, "**A verified fix**: {}{}. With it every test passes, and the program's effects and trusted foreign code stay the same.\n", md_text(&f.kind), within);
                } else {
                    let names: Vec<String> = f.fixes.iter().map(|n| code(n)).collect();
                    let _ = writeln!(
                        out,
                        "**A verified partial fix**: {}{}. With it the {} {} {}.\n",
                        md_text(&f.kind),
                        within,
                        if names.len() == 1 { "test" } else { "tests" },
                        names.join(", "),
                        if names.len() == 1 { "passes" } else { "pass" }
                    );
                }
                let diff: String = if full { f.diff.clone() } else { f.diff.lines().take(80).map(|l| format!("{}\n", l)).collect() };
                out.push_str(&fenced("diff", &diff));
                out.push('\n');
            }
            if complete.is_some() {
                let _ = writeln!(out, "Nothing has been changed: a person applies the fix, with {} or by hand.\n", code(&format!("sigra repair --apply {}", rv.entry)));
            } else if !rv.fixes.is_empty() {
                let _ = writeln!(out, "Nothing has been changed: a person applies these fixes by hand.\n");
            }

            let errors: Vec<&Finding> = rv.findings.iter().filter(|f| f.kind == "error").collect();
            if !errors.is_empty() {
                out.push_str("**Errors**\n\n");
                for f in errors.iter().take(rows) {
                    let place = f.file.as_ref().map(|p| format!(" at {}", code(&format!("{}:{}", p, f.line)))).unwrap_or_default();
                    let mut lines = f.message.splitn(2, "\n\n");
                    let message = lines.next().unwrap_or("");
                    let _ = writeln!(out, "- **{}**{}: {}", md_text(&f.title), place, md_text(message));
                    if let Some(d) = &f.detail {
                        out.push('\n');
                        out.push_str(&indent(&fenced("text", d), "  "));
                    }
                    if let (true, Some(code_name)) = (full, f.title.split_whitespace().next()) {
                        if let Some(c) = crate::codes::lookup(code_name) {
                            let _ = writeln!(out, "  <details><summary>About {}</summary>\n", c.code);
                            for l in c.explanation.lines() {
                                if l.is_empty() {
                                    out.push('\n');
                                } else {
                                    let _ = writeln!(out, "  {}", l);
                                }
                            }
                            out.push_str("\n  </details>\n");
                        }
                    }
                }
                out.push('\n');
            }

            let others: Vec<&Finding> = rv.findings.iter().filter(|f| !shown_apart(f.kind) || (f.kind == "test" && f.level == Level::Notice)).collect();
            if !others.is_empty() {
                out.push_str("**Findings**\n\n");
                for f in others.iter().take(rows) {
                    let place = f.file.as_ref().map(|p| if f.line > 0 { format!(" {}", code(&format!("{}:{}", p, f.line))) } else { format!(" {}", code(p)) }).unwrap_or_default();
                    let message = if f.kind == "test" { code(&clip(&f.message, 300)) } else { md_text(&f.message) };
                    let _ = writeln!(out, "- {}{}: {}. {}", f.level.as_str(), place, md_text(&f.title), message);
                }
                if others.len() > rows {
                    let _ = writeln!(out, "- and {} more.", others.len() - rows);
                }
                out.push('\n');
            }

            if full && !rv.gate.unchanged() {
                out.push_str("<details><summary>What the change does</summary>\n\n");
                // a code block: nothing in it is interpreted
                out.push_str(&fenced("text", &rv.gate.facts_text()));
                out.push_str("\n</details>\n\n");
            }
        }
        if !self.unchanged.is_empty() {
            let names: Vec<String> = self.unchanged.iter().map(|n| code(n)).collect();
            let _ = writeln!(out, "Not reviewed, because the change does not touch them: {}.\n", names.join(", "));
        }
        let _ = writeln!(
            out,
            "---\n<sub>Reviewed by `sigra review` {}: it read the change, built it and ran its tests. It never edits, commits, pushes or merges; a fix above is a suggestion for a person to apply.</sub>",
            crate::driver::VERSION
        );
        out
    }

    pub fn json(&self) -> Json {
        let programs = self
            .items
            .iter()
            .map(|(name, item)| match item {
                Err(e) => Json::obj(vec![("name", Json::str(name)), ("verdict", Json::str("error")), ("error", Json::str(e))]),
                Ok(rv) => {
                    let t = &rv.tests;
                    let tests = Json::obj(vec![
                        ("ran", Json::Bool(t.not_run.is_none() && t.total > 0)),
                        ("not_run", t.not_run.as_ref().map_or(Json::Null, |w| Json::str(w))),
                        ("total", Json::Int(t.total as i64)),
                        ("passed", Json::Int(t.passed as i64)),
                        ("failed", Json::Int(t.failing.len() as i64)),
                        ("skipped", Json::Int(t.skipped as i64)),
                        ("base_unknown", t.base_unknown.as_ref().map_or(Json::Null, |w| Json::str(w))),
                        (
                            "failing",
                            Json::Arr(
                                t.failing
                                    .iter()
                                    .map(|f| {
                                        Json::obj(vec![
                                            ("name", Json::str(&f.name)),
                                            ("module", Json::str(&f.module)),
                                            ("file", Json::str(&f.file)),
                                            ("line", Json::Int(f.line as i64)),
                                            ("message", Json::str(&f.message)),
                                            ("before", Json::str(f.before.as_str())),
                                        ])
                                    })
                                    .collect(),
                            ),
                        ),
                    ]);
                    let suspects = Json::Arr(
                        rv.suspects
                            .iter()
                            .map(|s| {
                                Json::obj(vec![
                                    ("function", Json::str(&s.name)),
                                    ("file", Json::str(&s.file)),
                                    ("line", Json::Int(s.line as i64)),
                                    ("score", Json::str(format!("{:.3}", s.score))),
                                    ("failing_tests", Json::Int(s.failing as i64)),
                                    ("passing_tests", Json::Int(s.passing as i64)),
                                    ("panicked_here", Json::Bool(s.panicked_here)),
                                    ("changed", Json::Bool(s.changed)),
                                ])
                            })
                            .collect(),
                    );
                    let fixes = Json::Arr(
                        rv.fixes
                            .iter()
                            .map(|f| {
                                Json::obj(vec![
                                    ("kind", Json::str(&f.kind)),
                                    ("function", f.function.as_ref().map_or(Json::Null, |n| Json::str(n))),
                                    ("file", Json::str(&f.file)),
                                    ("line", Json::Int(f.line as i64)),
                                    ("compiler", Json::Bool(f.compiler)),
                                    ("complete", Json::Bool(f.fixes.is_empty())),
                                    ("fixes", Json::strs(f.fixes.iter().cloned())),
                                    ("diff", Json::str(&f.diff)),
                                ])
                            })
                            .collect(),
                    );
                    let search = rv.search.map_or(Json::Null, |(tried, compiled, out_of_time)| {
                        Json::obj(vec![("tried", Json::Int(tried as i64)), ("compiled", Json::Int(compiled as i64)), ("out_of_time", Json::Bool(out_of_time))])
                    });
                    let findings = Json::Arr(
                        rv.findings
                            .iter()
                            .map(|f| {
                                Json::obj(vec![
                                    ("level", Json::str(f.level.as_str())),
                                    ("kind", Json::str(f.kind)),
                                    ("file", f.file.as_ref().map_or(Json::Null, |p| Json::str(p))),
                                    ("line", Json::Int(f.line as i64)),
                                    ("title", Json::str(&f.title)),
                                    ("message", Json::str(&f.message)),
                                    ("detail", f.detail.as_ref().map_or(Json::Null, |d| Json::str(d))),
                                ])
                            })
                            .collect(),
                    );
                    let reasons = Json::Arr(rv.gate.reasons.iter().zip(&rv.gate.reason_kinds).map(|(r, k)| Json::obj(vec![("kind", Json::str(*k)), ("text", Json::str(r))])).collect());
                    Json::obj(vec![
                        ("name", Json::str(&rv.name)),
                        ("entry", Json::str(&rv.entry)),
                        ("verdict", Json::str(if rv.looks_good() { "looks_good" } else { "needs_attention" })),
                        ("reasons", reasons),
                        ("tests", tests),
                        ("suspects", suspects),
                        ("fixes", fixes),
                        ("search", search),
                        ("findings", findings),
                        ("facts", rv.gate.json()),
                    ])
                }
            })
            .collect();
        Json::obj(vec![
            ("format", Json::Int(crate::intel::FORMAT_VERSION as i64)),
            ("base", Json::str(&self.base)),
            ("verdict", Json::str(if self.looks_good() { "looks_good" } else { "needs_attention" })),
            ("programs", Json::Arr(programs)),
            ("unchanged", Json::strs(self.unchanged.iter().cloned())),
        ])
    }

    /// The findings as GitHub workflow commands: in a GitHub Actions job they become annotations
    /// on the lines of the pull request.
    pub fn annotations(&self) -> String {
        fn data(s: &str) -> String {
            s.replace('%', "%25").replace('\r', "%0D").replace('\n', "%0A")
        }
        fn prop(s: &str) -> String {
            data(s).replace(':', "%3A").replace(',', "%2C")
        }
        let mut out = String::new();
        for (name, item) in &self.items {
            match item {
                Err(e) => {
                    let _ = writeln!(out, "::error title={}::{}", prop(&format!("Sigra review: {}", name)), data(&format!("could not be reviewed: {}", e)));
                }
                Ok(rv) => {
                    for f in &rv.findings {
                        let mut props = Vec::new();
                        if let Some(file) = &f.file {
                            props.push(format!("file={}", prop(file)));
                            if f.line > 0 {
                                props.push(format!("line={}", f.line));
                            }
                        }
                        props.push(format!("title={}", prop(&format!("Sigra: {}", f.title))));
                        let diff = rv.fixes.iter().find(|x| f.kind == "fix" && Some(&x.file) == f.file.as_ref() && x.line == f.line).map(|x| x.diff.as_str());
                        let message = match (diff, &f.detail) {
                            (Some(d), _) => format!("{}\n\n{}", f.message, d),
                            // the compiler's diagnostic, then what the error means
                            (None, Some(detail)) => match f.message.split_once("\n\n") {
                                Some((_, about)) => format!("{}\n\n{}", detail.trim_end(), about),
                                None => detail.clone(),
                            },
                            (None, None) => f.message.clone(),
                        };
                        let _ = writeln!(out, "::{} {}::{}", f.level.as_str(), props.join(","), data(message.trim_end()));
                    }
                }
            }
        }
        out
    }
}

/// Cut a Markdown report to at most `limit` characters at a line, closing what is open.
fn cut(md: &str, limit: usize) -> String {
    let note = "\n_The review is longer than a comment can hold; the rest is in the job's log._\n";
    let mut out = String::new();
    let mut fence: Option<String> = None;
    let mut details = 0usize;
    for line in md.lines() {
        if out.len() + line.len() + 1 + note.len() + 64 > limit {
            break;
        }
        out.push_str(line);
        out.push('\n');
        let t = line.trim();
        match &fence {
            Some(f) => {
                if t == f.as_str() {
                    fence = None;
                }
            }
            None => {
                if t.starts_with("```") {
                    fence = Some(t.chars().take_while(|c| *c == '`').collect());
                } else {
                    details += t.matches("<details>").count();
                    details = details.saturating_sub(t.matches("</details>").count());
                }
            }
        }
    }
    if let Some(f) = fence {
        out.push_str(&f);
        out.push('\n');
    }
    for _ in 0..details {
        out.push_str("\n</details>\n");
    }
    out.push_str(note);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_code_shows_any_text() {
        assert_eq!(code("x"), "`x`");
        assert_eq!(code("a `b` c"), "``a `b` c``");
        assert_eq!(code("`edge`"), "`` `edge` ``");
        assert_eq!(code("two\nlines"), "`two lines`");
        assert_eq!(code(""), "(empty)");
        assert_eq!(cell("a || b"), "`a \\|\\| b`");
    }

    #[test]
    fn fences_are_longer_than_any_backticks_inside() {
        assert_eq!(fenced("diff", "+x\n"), "```diff\n+x\n```\n");
        assert_eq!(fenced("", "a ```` b"), "`````\na ```` b\n`````\n");
    }

    #[test]
    fn mentions_and_tags_are_not_interpreted() {
        assert!(!md_text("thanks @someone").contains("@s"));
        assert!(!md_text("<img src=x>").contains("<i"));
    }

    #[test]
    fn a_cut_report_closes_its_fences_and_details() {
        let mut md = String::from("<details><summary>s</summary>\n\n```text\n");
        for i in 0..1000 {
            md.push_str(&format!("line {}\n", i));
        }
        md.push_str("```\n\n</details>\n");
        let c = cut(&md, 2000);
        assert!(c.len() <= 2000, "{}", c.len());
        assert_eq!(c.matches("```").count(), 2, "{}", c);
        assert!(c.contains("</details>"));
    }
}
