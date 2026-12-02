// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The stop protocol: `sigra task`.
//!
//! An agent working on a change has to know when to stop. Stopping too early leaves the work
//! undone. Stopping too late gold-plates, drifts away from the task, or loops on a problem the
//! agent cannot solve. `sigra task` makes the decision mechanical and the same for every agent:
//!
//! - `sigra task init` records what "done" means: the acceptance tests, the commit the change is
//!   measured against (pinned, so the agent's own commits do not move it), what the change may
//!   do without asking a person (effects, foreign code, contracts, tests, size) and how many
//!   attempts it gets. If the acceptance tests already pass, it says so: there is nothing to do.
//! - `sigra task check` answers **DONE**, **CONTINUE** or **STOP**, with the reasons, and
//!   records the attempt:
//!   - DONE when the acceptance tests pass, no other test fails and the change passes the gate.
//!     That includes the case where nothing needed to change.
//!   - CONTINUE with exactly what remains to do.
//!   - STOP when going on cannot help or is not allowed:
//!     - the change needs a person's approval;
//!     - the definition of done was edited;
//!     - the change is over its budget;
//!     - the attempts are used up;
//!     - the same problems remain attempt after attempt.
//!
//!   A check of unchanged sources does not use an attempt.
//!
//! Understand before changing, change only what is necessary, verify before declaring success,
//! stop when the objective is achieved.

use std::path::{Path, PathBuf};

use crate::gate::{self, FnFacts, Policy, Report, Snapshot};
use crate::json::Json;
use crate::testing::{self, Status, TestReport};

/// The default number of attempts a task allows.
pub const DEFAULT_ATTEMPTS: i64 = 5;

/// How many attempts in a row with the same remaining problems count as "no progress".
const NO_PROGRESS: usize = 3;

/// What a task allows and expects.
#[derive(Clone, Debug, Default)]
pub struct Task {
    pub goal: String,
    /// The entry file, relative to the top of the git repository, with `/` separators.
    pub program: String,
    /// The full hash of the commit the change is measured against.
    pub base: String,
    /// (test name, fingerprint of the test when the task began)
    pub accept: Vec<(String, String)>,
    /// Other tests that already failed when the task began: they are reported, but the task is
    /// not responsible for them.
    pub known_failures: Vec<String>,
    pub allow_effects: Vec<String>,
    pub allow_foreign: bool,
    pub allow_unsafe: bool,
    pub allow_contract_changes: bool,
    pub allow_test_changes: bool,
    /// Effects the tests may use besides `console`.
    pub test_effects: Vec<String>,
    pub max_files: Option<usize>,
    pub max_lines: Option<usize>,
    pub max_functions: Option<usize>,
    pub max_attempts: i64,
}

/// One recorded check.
#[derive(Clone, Debug)]
pub struct Attempt {
    pub attempt: i64,
    pub sources: String,
    pub verdict: String,
    pub remaining: Vec<String>,
    /// What was failing, without details that move with every edit (messages, line numbers):
    /// the basis for noticing that attempts make no progress.
    pub failing: Vec<String>,
}

fn opt_int(v: Option<usize>) -> Json {
    v.map(|n| Json::Int(n as i64)).unwrap_or(Json::Null)
}

impl Task {
    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("format", Json::str("sigra-task")),
            ("version", Json::Int(1)),
            ("goal", Json::str(&self.goal)),
            ("program", Json::str(&self.program)),
            ("base", Json::str(&self.base)),
            ("accept", Json::Arr(self.accept.iter().map(|(n, f)| Json::obj(vec![("test", Json::str(n)), ("fingerprint", Json::str(f))])).collect())),
            ("known_failures", Json::strs(self.known_failures.clone())),
            (
                "allow",
                Json::obj(vec![
                    ("effects", Json::strs(self.allow_effects.clone())),
                    ("foreign", Json::Bool(self.allow_foreign)),
                    ("unsafe", Json::Bool(self.allow_unsafe)),
                    ("contract_changes", Json::Bool(self.allow_contract_changes)),
                    ("test_changes", Json::Bool(self.allow_test_changes)),
                    ("test_effects", Json::strs(self.test_effects.clone())),
                ]),
            ),
            (
                "budget",
                Json::obj(vec![
                    ("files", opt_int(self.max_files)),
                    ("lines", opt_int(self.max_lines)),
                    ("functions", opt_int(self.max_functions)),
                    ("attempts", Json::Int(self.max_attempts)),
                ]),
            ),
        ])
    }

    pub fn from_json(v: &Json) -> Result<Task, String> {
        let field = |k: &str| v.get(k).ok_or_else(|| format!("the task file has no `{}`", k));
        if v.get("format").and_then(Json::as_str) != Some("sigra-task") {
            return Err("this is not a Sigra task file (`format` must be \"sigra-task\")".into());
        }
        if v.get("version").and_then(Json::as_i64) != Some(1) {
            return Err("this task file has a version this compiler does not know".into());
        }
        let text = |k: &str| -> Result<String, String> { field(k)?.as_str().map(str::to_string).ok_or_else(|| format!("`{}` must be a string", k)) };
        let strings = |x: Option<&Json>, what: &str| -> Result<Vec<String>, String> {
            match x {
                None | Some(Json::Null) => Ok(Vec::new()),
                Some(a) => a.as_array().ok_or_else(|| format!("`{}` must be a list", what))?.iter().map(|e| e.as_str().map(str::to_string).ok_or_else(|| format!("`{}` must hold strings", what))).collect(),
            }
        };
        let mut accept = Vec::new();
        for a in field("accept")?.as_array().ok_or("`accept` must be a list")? {
            let name = a.get("test").and_then(Json::as_str).ok_or("each acceptance test needs a `test` name")?;
            let fp = a.get("fingerprint").and_then(Json::as_str).unwrap_or("");
            accept.push((name.to_string(), fp.to_string()));
        }
        if accept.is_empty() {
            return Err("the task has no acceptance tests".into());
        }
        let allow = v.get("allow");
        let flag = |k: &str| allow.and_then(|a| a.get(k)).and_then(Json::as_bool).unwrap_or(false);
        let budget = v.get("budget");
        let limit = |k: &str| -> Result<Option<usize>, String> {
            match budget.and_then(|b| b.get(k)) {
                None | Some(Json::Null) => Ok(None),
                Some(Json::Int(n)) if *n >= 0 => Ok(Some(*n as usize)),
                Some(_) => Err(format!("`budget.{}` must be a whole number or null", k)),
            }
        };
        let max_attempts = match budget.and_then(|b| b.get("attempts")) {
            None | Some(Json::Null) => DEFAULT_ATTEMPTS,
            Some(Json::Int(n)) if *n > 0 => *n,
            Some(_) => return Err("`budget.attempts` must be a positive whole number".into()),
        };
        Ok(Task {
            goal: v.get("goal").and_then(Json::as_str).unwrap_or("").to_string(),
            program: text("program")?,
            base: text("base")?,
            accept,
            known_failures: strings(v.get("known_failures"), "known_failures")?,
            allow_effects: strings(allow.and_then(|a| a.get("effects")), "allow.effects")?,
            allow_foreign: flag("foreign"),
            allow_unsafe: flag("unsafe"),
            allow_contract_changes: flag("contract_changes"),
            allow_test_changes: flag("test_changes"),
            test_effects: strings(allow.and_then(|a| a.get("test_effects")), "allow.test_effects")?,
            max_files: limit("files")?,
            max_lines: limit("lines")?,
            max_functions: limit("functions")?,
            max_attempts,
        })
    }

    fn policy(&self) -> Policy {
        Policy {
            allow_effects: self.allow_effects.clone(),
            allow_foreign: self.allow_foreign,
            allow_unsafe: self.allow_unsafe,
            allow_contract_changes: self.allow_contract_changes,
            allow_test_changes: self.allow_test_changes,
            run_tests: true,
            test_allow: self.test_effects.clone(),
            no_api_changes: false,
            no_new_warnings: false,
            max_files: self.max_files,
            max_lines: self.max_lines,
            max_functions: self.max_functions,
        }
    }
}

/// The state file of a task: `.sigra/task.json` keeps its attempts in `.sigra/task.state.json`.
pub fn state_path(task: &Path) -> PathBuf {
    let stem = task.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "task".into());
    task.with_file_name(format!("{}.state.json", stem))
}

fn read_state(path: &Path) -> Vec<Attempt> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let Ok(v) = Json::parse(&text) else { return Vec::new() };
    v.get("attempts")
        .and_then(Json::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    Some(Attempt {
                        attempt: a.get("attempt")?.as_i64()?,
                        sources: a.get("sources")?.as_str()?.to_string(),
                        verdict: a.get("verdict")?.as_str()?.to_string(),
                        remaining: a.get("remaining").and_then(Json::as_array).map(|r| r.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                        failing: a.get("failing").and_then(Json::as_array).map(|r| r.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn write_state(path: &Path, attempts: &[Attempt]) -> Result<(), String> {
    let doc = Json::obj(vec![
        ("format", Json::str("sigra-task-state")),
        ("version", Json::Int(1)),
        (
            "attempts",
            Json::Arr(
                attempts
                    .iter()
                    .map(|a| {
                        Json::obj(vec![
                            ("attempt", Json::Int(a.attempt)),
                            ("sources", Json::str(&a.sources)),
                            ("verdict", Json::str(&a.verdict)),
                            ("remaining", Json::strs(a.remaining.clone())),
                            ("failing", Json::strs(a.failing.clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]);
    std::fs::write(path, doc.to_pretty()).map_err(|e| format!("cannot write {}: {}", path.display(), e))
}

/// The top of the git repository that contains `dir`, with symlinks resolved.
fn git_top(dir: &Path) -> Result<PathBuf, String> {
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let top = gate::git(dir, &["rev-parse", "--show-toplevel"]).map_err(|_| "the stop protocol needs git: a task measures its change against a commit".to_string())?;
    let top = PathBuf::from(top.trim());
    Ok(std::fs::canonicalize(&top).unwrap_or(top))
}

/// A path relative to the current directory when it is inside it, for shorter messages.
fn near(abs: &Path) -> PathBuf {
    match std::env::current_dir().ok().and_then(|cwd| std::fs::canonicalize(cwd).ok()).and_then(|cwd| abs.strip_prefix(&cwd).ok().map(Path::to_path_buf)) {
        Some(rel) if !rel.as_os_str().is_empty() => rel,
        _ => abs.to_path_buf(),
    }
}

/// The key of a test in a snapshot.
fn test_key(name: &str) -> String {
    format!("test {:?}", name)
}

/// What identifies the content of a test: its expected panic, effects and body tokens.
fn fingerprint(f: &FnFacts) -> String {
    let text = format!("{}\u{1f}{}\u{1f}{}", f.signature, f.effects.join(","), f.body.join("\u{1e}"));
    format!("fnv1a64:{:016x}", crate::backend::toolchain::fnv1a(text.as_bytes()))
}

fn sources_hash(s: &Snapshot) -> String {
    let mut text = String::new();
    for (path, body) in &s.files {
        text.push_str(path);
        text.push('\u{0}');
        text.push_str(body);
        text.push('\u{0}');
    }
    format!("fnv1a64:{:016x}", crate::backend::toolchain::fnv1a(text.as_bytes()))
}

fn test_names(s: &Snapshot) -> Vec<String> {
    s.fn_order.iter().filter(|n| s.functions.get(*n).map_or(false, |f| f.kind == "test")).map(|n| n.trim_start_matches("test ").to_string()).collect()
}

/// Options of `sigra task init`.
#[derive(Clone, Debug, Default)]
pub struct InitOptions {
    pub goal: String,
    pub accept: Vec<String>,
    pub base: Option<String>,
    pub task: Task,
}

/// The result of `sigra task init`, for printing.
pub struct Started {
    pub task: Task,
    pub path: PathBuf,
    /// (acceptance test, status, message) when the tests could run.
    pub acceptance: Option<Vec<(String, Status, Option<String>)>>,
    /// Why the acceptance tests could not run, if they could not.
    pub not_run: Option<String>,
    pub dirty: bool,
}

impl Started {
    pub fn nothing_to_do(&self) -> bool {
        self.acceptance.as_ref().map_or(false, |a| a.iter().all(|(_, s, _)| *s == Status::Pass))
    }

    pub fn text(&self) -> String {
        let mut out = format!("Task created: {}\n", self.path.display());
        if !self.task.goal.is_empty() {
            out.push_str(&format!("  goal: {}\n", self.task.goal));
        }
        out.push_str(&format!("  program {}, measured against {}\n", self.task.program, short(&self.task.base)));
        out.push_str(&format!("  at most {} attempts\n", self.task.max_attempts));
        if self.dirty {
            out.push_str("  note: the working tree has uncommitted changes; they count as part of the task's change\n");
        }
        out.push_str("\nAcceptance tests (the definition of done)\n");
        match (&self.acceptance, &self.not_run) {
            (Some(list), _) => {
                for (name, status, msg) in list {
                    let tag = match status {
                        Status::Pass => "pass",
                        Status::Fail => "FAIL",
                        Status::Skip => "skip",
                    };
                    out.push_str(&format!("  {:<5} test {:?}{}\n", tag, name, msg.as_ref().map(|m| format!(": {}", m)).unwrap_or_default()));
                }
            }
            (None, Some(why)) => {
                for (name, _) in &self.task.accept {
                    out.push_str(&format!("  -     test {:?}\n", name));
                }
                out.push_str(&format!("  (not run: {})\n", why));
            }
            _ => {}
        }
        if !self.task.known_failures.is_empty() {
            out.push_str(&format!(
                "\nAlready failing before the task, and not counted against it: {}\n",
                self.task.known_failures.iter().map(|n| format!("test {:?}", n)).collect::<Vec<_>>().join(", ")
            ));
        }
        if self.nothing_to_do() {
            out.push_str("\nNothing to do: the acceptance tests already pass. The right result is to change nothing.\n");
            out.push_str("If the task does need a change, add a test that fails until the change is made, and start again.\n");
        } else {
            out.push_str(&format!("\nWork on the task, then run `sigra task check{}` to know whether to continue or stop.\n", if self.path == Path::new(".sigra/task.json") { String::new() } else { format!(" --task {}", self.path.display()) }));
        }
        out
    }
}

fn short(hash: &str) -> &str {
    &hash[..hash.len().min(12)]
}

/// `sigra task init`: define the task and look at the starting point.
pub fn init(entry: &Path, task_path: &Path, opts: InitOptions) -> Result<Started, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let entry_abs = gate::normalize(&gate::absolute(&cwd, entry));
    let dir = entry_abs.parent().map(Path::to_path_buf).unwrap_or_else(|| cwd.clone());
    let top = git_top(&dir)?;
    let entry_abs = match (entry_abs.parent().and_then(|d| std::fs::canonicalize(d).ok()), entry_abs.file_name()) {
        (Some(d), Some(n)) => d.join(n),
        _ => entry_abs.clone(),
    };
    let program = entry_abs.strip_prefix(&top).map_err(|_| format!("{} is outside the git repository", entry.display()))?.to_string_lossy().replace('\\', "/");
    let rev = opts.base.clone().unwrap_or_else(|| "HEAD".into());
    let base = gate::git(&top, &["rev-parse", "--verify", "--quiet", &format!("{}^{{commit}}", rev)]).map_err(|_| format!("`{}` is not a commit in this repository", rev))?.trim().to_string();
    if opts.accept.is_empty() {
        return Err("a task needs at least one acceptance test (--accept NAME): the tests that pass when the task is done".into());
    }
    let cur = gate::current(entry)?;
    let mut accept = Vec::new();
    for name in &opts.accept {
        let name = name.strip_prefix("test ").map(|n| n.trim_matches('"').to_string()).unwrap_or_else(|| name.clone());
        match cur.snapshot.functions.get(&test_key(&name)) {
            Some(f) if f.kind == "test" => accept.push((name.clone(), fingerprint(f))),
            _ => {
                let names = test_names(&cur.snapshot);
                let list = if names.is_empty() { "the program has no tests yet; write the acceptance tests first".to_string() } else { format!("the tests are: {}", names.join(", ")) };
                return Err(format!("there is no test named {:?}; {}", name, list));
            }
        }
    }
    let mut task = opts.task.clone();
    task.goal = opts.goal.clone();
    task.program = program;
    task.base = base;
    task.accept = accept;
    if task.max_attempts <= 0 {
        task.max_attempts = DEFAULT_ATTEMPTS;
    }
    // the starting point: which acceptance tests pass, and which other tests already fail
    let (acceptance, not_run) = if cur.complete {
        let topts = testing::Options { allow: task.test_effects.clone(), ..testing::Options::default() };
        match testing::run(&cur.prog, entry, &topts) {
            Ok(t) => {
                task.known_failures = t.results.iter().filter(|r| r.status == Status::Fail && !task.accept.iter().any(|(n, _)| *n == r.name)).map(|r| r.name.clone()).collect();
                (Some(task.accept.iter().map(|(n, _)| status_of(&t, n)).collect()), None)
            }
            Err(e) => (None, Some(e)),
        }
    } else {
        (None, Some("the program does not compile yet".to_string()))
    };
    if let Some(d) = task_path.parent() {
        if !d.as_os_str().is_empty() {
            std::fs::create_dir_all(d).map_err(|e| format!("cannot create {}: {}", d.display(), e))?;
        }
    }
    std::fs::write(task_path, task.to_json().to_pretty()).map_err(|e| format!("cannot write {}: {}", task_path.display(), e))?;
    write_state(&state_path(task_path), &[])?;
    let dirty = gate::git(&top, &["status", "--porcelain", "--untracked-files=no"]).map(|s| !s.trim().is_empty()).unwrap_or(false);
    Ok(Started { task, path: task_path.to_path_buf(), acceptance, not_run, dirty })
}

fn status_of(t: &TestReport, name: &str) -> (String, Status, Option<String>) {
    match t.results.iter().find(|r| r.name == name) {
        Some(r) => (name.to_string(), r.status, r.message.clone()),
        None => (name.to_string(), Status::Fail, Some("did not run".into())),
    }
}

/// The three answers of the stop protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Done,
    Continue,
    Stop,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Done => "done",
            Verdict::Continue => "continue",
            Verdict::Stop => "stop",
        }
    }

    /// The exit status of `sigra task check`.
    pub fn exit_code(self) -> i32 {
        match self {
            Verdict::Done => 0,
            Verdict::Continue => 1,
            Verdict::Stop => 3,
        }
    }
}

/// The state of one acceptance test at a check.
#[derive(Clone, Debug)]
pub struct AcceptState {
    pub name: String,
    /// `pass`, `fail`, `skip`, `not run`, `missing` or `edited`.
    pub status: &'static str,
    pub message: Option<String>,
}

/// The result of `sigra task check`.
pub struct Checked {
    pub task: Task,
    pub verdict: Verdict,
    pub no_change_needed: bool,
    pub reasons: Vec<String>,
    pub attempt: i64,
    pub unchanged: bool,
    pub acceptance: Vec<AcceptState>,
    /// Failing tests that are not acceptance tests and passed when the task began: (name, message).
    pub regressions: Vec<(String, String)>,
    /// Tests that already failed when the task began and still fail.
    pub known_failures: Vec<String>,
    pub other_passed: usize,
    pub errors: Vec<gate::DiagFacts>,
    pub report: Report,
}

/// `sigra task check`: decide whether to continue or stop, and record the attempt.
pub fn check(task_path: &Path) -> Result<Checked, String> {
    let text = std::fs::read_to_string(task_path).map_err(|_| format!("there is no task at {}; create one with `sigra task init`", task_path.display()))?;
    let task = Task::from_json(&Json::parse(&text).map_err(|e| format!("{}: {}", task_path.display(), e))?)?;
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let dir = gate::absolute(&cwd, task_path).parent().map(Path::to_path_buf).unwrap_or(cwd);
    let top = git_top(&dir)?;
    let entry = near(&top.join(&task.program));
    let policy = task.policy();
    let cur = gate::current(&entry)?;
    let (_, before) = gate::baseline(&entry, Some(&task.base), None)?;
    let mut report = gate::compare(&task.program, short(&task.base), &before, &cur.snapshot, &policy);

    let tests = if cur.complete {
        let topts = testing::Options { allow: task.test_effects.clone(), ..testing::Options::default() };
        Some(testing::run(&cur.prog, &entry, &topts)?)
    } else {
        None
    };
    report.test_run = Some(match &tests {
        Some(t) => gate::test_run_of(t),
        None => gate::TestRun { not_run: Some("the program does not compile".into()), ..gate::TestRun::default() },
    });
    gate::redecide(&mut report, &policy);

    let accepted: Vec<&str> = task.accept.iter().map(|(n, _)| n.as_str()).collect();
    let mut acceptance = Vec::new();
    for (name, fp) in &task.accept {
        let state = match cur.snapshot.functions.get(&test_key(name)) {
            None => AcceptState { name: name.clone(), status: "missing", message: Some("the test no longer exists".into()) },
            Some(f) if !fp.is_empty() && fingerprint(f) != *fp => AcceptState { name: name.clone(), status: "edited", message: Some("the test was changed after the task began".into()) },
            Some(_) => match &tests {
                None => AcceptState { name: name.clone(), status: "not run", message: Some("the program does not compile".into()) },
                Some(t) => {
                    let (_, s, m) = status_of(t, name);
                    AcceptState { name: name.clone(), status: s.as_str(), message: m }
                }
            },
        };
        acceptance.push(state);
    }
    let known = |n: &str| task.known_failures.iter().any(|k| k == n);
    let regressions: Vec<(String, String)> = tests
        .as_ref()
        .map(|t| t.results.iter().filter(|r| r.status == Status::Fail && !accepted.contains(&r.name.as_str()) && !known(&r.name)).map(|r| (r.name.clone(), r.message.clone().unwrap_or_default())).collect())
        .unwrap_or_default();
    let still_known: Vec<String> = tests.as_ref().map(|t| t.results.iter().filter(|r| r.status == Status::Fail && known(&r.name)).map(|r| r.name.clone()).collect()).unwrap_or_default();
    let other_passed = tests.as_ref().map(|t| t.results.iter().filter(|r| r.status == Status::Pass && !accepted.contains(&r.name.as_str())).count()).unwrap_or(0);
    let errors = report.errors.clone();

    // what remains, in a stable form (also used to notice a lack of progress)
    let mut remaining: Vec<String> = Vec::new();
    for e in errors.iter().take(5) {
        remaining.push(format!("fix error {} at {}:{}: {}", e.code, e.file, e.line, e.message));
    }
    if errors.len() > 5 {
        remaining.push(format!("fix the other {} errors (`sigra check`)", errors.len() - 5));
    }
    for a in &acceptance {
        if matches!(a.status, "fail" | "not run") {
            remaining.push(format!("make test {:?} pass{}", a.name, a.message.as_ref().filter(|_| a.status == "fail").map(|m| format!(": {}", m)).unwrap_or_default()));
        }
    }
    for (name, msg) in &regressions {
        remaining.push(format!("fix test {:?}, which is not an acceptance test but now fails: {}", name, msg));
    }
    let mut failing: Vec<String> = errors.iter().map(|e| format!("error {} in {}", e.code, e.file)).collect();
    failing.extend(acceptance.iter().filter(|a| matches!(a.status, "fail" | "not run")).map(|a| format!("test {:?}", a.name)));
    failing.extend(regressions.iter().map(|(n, _)| format!("test {:?}", n)));
    failing.sort();
    failing.dedup();

    // reasons to stop: what only a person can decide
    let mut stop: Vec<String> = Vec::new();
    for a in &acceptance {
        match a.status {
            "missing" => stop.push(format!("the acceptance test {:?} was deleted; only a person can change the definition of done (`sigra task init`)", a.name)),
            "edited" => stop.push(format!("the acceptance test {:?} was edited; only a person can change the definition of done (`sigra task init`)", a.name)),
            "skip" => stop.push(format!("the acceptance test {:?} is skipped: {}; a person must grant that when creating the task (--test-allow)", a.name, a.message.clone().unwrap_or_default())),
            _ => {}
        }
    }
    for (reason, kind) in report.reasons.iter().zip(report.reason_kinds.iter()) {
        match *kind {
            "effect" | "foreign" | "contract" | "test-change" | "api" => stop.push(format!("needs a person's approval: {}", reason.split("; approve it with").next().unwrap_or(reason))),
            "budget" => stop.push(format!("{}: the change is larger than the task allows", reason)),
            "tests-not-run" => stop.push(reason.clone()),
            _ => {}
        }
    }

    // the attempt number: a check of unchanged sources is not a new attempt
    let state_file = state_path(task_path);
    let mut history = read_state(&state_file);
    let sources = sources_hash(&cur.snapshot);
    let unchanged = history.last().map_or(false, |a| a.sources == sources);
    let attempt = match history.last() {
        Some(a) if unchanged => a.attempt,
        Some(a) => a.attempt + 1,
        None => 1,
    };

    // The gate's test rule counts every failing test. The task judges tests itself (acceptance
    // tests must pass, failures that predate the task are excused), so that rule is set aside
    // here; every other gate reason already led to STOP above.
    let gate_ok = report.reason_kinds.iter().all(|k| *k == "test-failure");
    let passed_all = acceptance.iter().all(|a| a.status == "pass") && regressions.is_empty() && errors.is_empty() && gate_ok;
    let (verdict, reasons) = if !stop.is_empty() {
        (Verdict::Stop, stop)
    } else if passed_all {
        (Verdict::Done, Vec::new())
    } else if attempt >= task.max_attempts {
        let mut r = vec![format!("no success after {} attempt{}, the most this task allows; what remains:", attempt, if attempt == 1 { "" } else { "s" })];
        r.extend(remaining.iter().cloned());
        (Verdict::Stop, r)
    } else if !unchanged && history.len() + 1 >= NO_PROGRESS && history.iter().rev().take(NO_PROGRESS - 1).all(|a| a.failing == failing && a.verdict == "continue") {
        let mut r = vec![format!("no progress: the same problems remained for the last {} attempts:", NO_PROGRESS)];
        r.extend(remaining.iter().cloned());
        (Verdict::Stop, r)
    } else {
        (Verdict::Continue, remaining.clone())
    };
    let no_change_needed = verdict == Verdict::Done && report.files.is_empty();
    if !unchanged {
        history.push(Attempt { attempt, sources, verdict: verdict.as_str().to_string(), remaining, failing });
        write_state(&state_file, &history)?;
    }
    Ok(Checked { task, verdict, no_change_needed, reasons, attempt, unchanged, acceptance, regressions, known_failures: still_known, other_passed, errors, report })
}

impl Checked {
    pub fn summary(&self) -> String {
        match self.verdict {
            Verdict::Done if self.no_change_needed => "Done: the acceptance tests already pass without any change, so the right result is to change nothing. Stop here.".into(),
            Verdict::Done => "Done: the acceptance tests pass, no other test fails and the change passes the gate. Stop here and report the change.".into(),
            Verdict::Continue => "Not done yet: keep working on what remains, then check again.".into(),
            Verdict::Stop => "Stop: going on cannot help or is not allowed. Report to a person with the reasons below.".into(),
        }
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        if !self.task.goal.is_empty() {
            out.push_str(&format!("Task: {}\n", self.task.goal));
        }
        out.push_str(&format!(
            "  program {}, measured against {}; attempt {} of {}{}\n",
            self.task.program,
            short(&self.task.base),
            self.attempt,
            self.task.max_attempts,
            if self.unchanged { " (nothing changed since the last check)" } else { "" }
        ));
        out.push_str("\nAcceptance tests\n");
        for a in &self.acceptance {
            let tag = if a.status == "pass" { "pass".to_string() } else { a.status.to_uppercase() };
            out.push_str(&format!("  {:<8} test {:?}{}\n", tag, a.name, a.message.as_ref().filter(|_| a.status != "pass").map(|m| format!(": {}", m)).unwrap_or_default()));
        }
        if !self.errors.is_empty() {
            out.push_str(&format!("\nThe program does not compile: {} error{}\n", self.errors.len(), if self.errors.len() == 1 { "" } else { "s" }));
        } else {
            out.push_str(&format!("\nOther tests: {} passed, {} failed", self.other_passed, self.regressions.len()));
            if !self.known_failures.is_empty() {
                out.push_str(&format!(", {} already failing before the task (not counted)", self.known_failures.len()));
            }
            out.push('\n');
        }
        let r = &self.report;
        if r.files.is_empty() {
            out.push_str("Change so far: none\n");
        } else {
            let files: Vec<String> = r.files.iter().map(|f| format!("{} (+{} -{})", f.path, f.lines_added, f.lines_removed)).collect();
            out.push_str(&format!("Change so far: {}", files.join(", ")));
            let changed: Vec<&str> = r.fns_changed.iter().map(|c| c.name.as_str()).chain(r.fns_added.iter().map(|f| f.0.as_str())).collect();
            if !changed.is_empty() {
                out.push_str(&format!("; functions touched: {}", changed.join(", ")));
            }
            out.push('\n');
        }
        out.push_str(&format!("\nVerdict: {}\n  {}\n", self.verdict.as_str().to_uppercase(), self.summary()));
        for reason in &self.reasons {
            out.push_str(&format!("  - {}\n", reason));
        }
        out
    }

    pub fn json(&self) -> Json {
        let r = &self.report;
        Json::obj(vec![
            ("version", Json::Int(1)),
            ("verdict", Json::str(self.verdict.as_str())),
            ("no_change_needed", Json::Bool(self.no_change_needed)),
            ("summary", Json::str(self.summary())),
            ("reasons", Json::strs(self.reasons.clone())),
            ("attempt", Json::Int(self.attempt)),
            ("max_attempts", Json::Int(self.task.max_attempts)),
            ("unchanged_since_last_check", Json::Bool(self.unchanged)),
            (
                "task",
                Json::obj(vec![
                    ("goal", Json::str(&self.task.goal)),
                    ("program", Json::str(&self.task.program)),
                    ("base", Json::str(&self.task.base)),
                    ("accept", Json::strs(self.task.accept.iter().map(|(n, _)| n.clone()))),
                ]),
            ),
            (
                "acceptance",
                Json::Arr(
                    self.acceptance
                        .iter()
                        .map(|a| {
                            let mut p = vec![("name", Json::str(&a.name)), ("status", Json::str(a.status))];
                            if let Some(m) = &a.message {
                                p.push(("message", Json::str(m)));
                            }
                            Json::obj(p)
                        })
                        .collect(),
                ),
            ),
            (
                "other_tests",
                Json::obj(vec![
                    ("passed", Json::Int(self.other_passed as i64)),
                    ("failed", Json::Int(self.regressions.len() as i64)),
                    ("failures", Json::Arr(self.regressions.iter().map(|(n, m)| Json::obj(vec![("name", Json::str(n)), ("message", Json::str(m))])).collect())),
                    ("known_failures", Json::strs(self.known_failures.clone())),
                ]),
            ),
            (
                "errors",
                Json::Arr(
                    self.errors
                        .iter()
                        .map(|e| Json::obj(vec![("code", Json::str(e.code)), ("message", Json::str(&e.message)), ("file", Json::str(&e.file)), ("line", Json::Int(e.line as i64))]))
                        .collect(),
                ),
            ),
            (
                "change",
                Json::obj(vec![
                    ("files_changed", Json::Int(r.files.len() as i64)),
                    ("lines_added", Json::Int(r.lines_added as i64)),
                    ("lines_removed", Json::Int(r.lines_removed as i64)),
                    ("functions_changed", Json::strs(r.fns_changed.iter().map(|c| c.name.clone()))),
                    ("functions_added", Json::strs(r.fns_added.iter().map(|f| f.0.clone()))),
                    ("functions_removed", Json::strs(r.fns_removed.iter().map(|f| f.0.clone()))),
                ]),
            ),
            ("gate", Json::obj(vec![("verdict", Json::str(if r.passed() { "pass" } else { "fail" })), ("reasons", Json::strs(r.reasons.clone())), ("reason_kinds", Json::strs(r.reason_kinds.iter().copied()))])),
        ])
    }
}

/// `sigra task show`: the task and its attempts.
pub fn show(task_path: &Path, json: bool) -> Result<String, String> {
    let text = std::fs::read_to_string(task_path).map_err(|_| format!("there is no task at {}; create one with `sigra task init`", task_path.display()))?;
    let task = Task::from_json(&Json::parse(&text).map_err(|e| format!("{}: {}", task_path.display(), e))?)?;
    let history = read_state(&state_path(task_path));
    if json {
        let attempts = Json::Arr(
            history
                .iter()
                .map(|a| Json::obj(vec![("attempt", Json::Int(a.attempt)), ("verdict", Json::str(&a.verdict)), ("remaining", Json::strs(a.remaining.clone()))]))
                .collect(),
        );
        let mut doc = task.to_json();
        if let Json::Obj(pairs) = &mut doc {
            pairs.push(("attempts".into(), attempts));
        }
        return Ok(doc.to_pretty());
    }
    let mut out = String::new();
    if !task.goal.is_empty() {
        out.push_str(&format!("Task: {}\n", task.goal));
    }
    out.push_str(&format!("  program {}, measured against {}\n", task.program, short(&task.base)));
    out.push_str("  done when these tests pass:\n");
    for (n, _) in &task.accept {
        out.push_str(&format!("    test {:?}\n", n));
    }
    let mut allowed = Vec::new();
    if !task.allow_effects.is_empty() {
        allowed.push(format!("new effects {}", task.allow_effects.join(", ")));
    }
    if task.allow_foreign {
        allowed.push("new foreign functions".into());
    }
    if task.allow_unsafe {
        allowed.push("new unsafe code".into());
    }
    if task.allow_contract_changes {
        allowed.push("contract changes".into());
    }
    if task.allow_test_changes {
        allowed.push("changes to existing tests".into());
    }
    out.push_str(&format!("  allowed without asking: {}\n", if allowed.is_empty() { "nothing beyond ordinary code changes".to_string() } else { allowed.join(", ") }));
    let mut budget = vec![format!("{} attempts", task.max_attempts)];
    if let Some(n) = task.max_files {
        budget.push(format!("{} files", n));
    }
    if let Some(n) = task.max_lines {
        budget.push(format!("{} lines", n));
    }
    if let Some(n) = task.max_functions {
        budget.push(format!("{} functions", n));
    }
    out.push_str(&format!("  budget: {}\n", budget.join(", ")));
    if history.is_empty() {
        out.push_str("\nNo checks yet.\n");
    } else {
        out.push_str("\nAttempts\n");
        for a in &history {
            out.push_str(&format!("  {}. {}{}\n", a.attempt, a.verdict, if a.remaining.is_empty() { String::new() } else { format!(": {}", a.remaining.join("; ")) }));
        }
    }
    Ok(out)
}
