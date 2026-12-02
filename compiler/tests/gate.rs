// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Sigra Gate, end to end, in a temporary git repository: what a change did (files, functions,
//! types, effects with their call paths, foreign code, contracts, diagnostics) and the verdict
//! with its policy flags. The tests are skipped when `git` is not installed.

use std::path::PathBuf;
use std::process::Command;

mod common;
use common::*;

const APP: &str = r#"import ledger

struct Account {
    owner: String,
    balance: Int,
}

extern "C" {
    fn labs(x: Int) -> Int
}

impl Account {
    fn withdraw(mut self, amount: Int) -> Result<Int, String>
        requires amount > 0
        ensures self.balance >= 0
    {
        if amount > self.balance {
            return Err(f"{self.owner} has only {self.balance}")
        }
        self.balance -= amount
        Ok(self.balance)
    }
}

fn main() uses console {
    var account = Account { owner: "fox", balance: 100 }
    var book = ledger.Book.new()
    match account.withdraw(30) {
        Ok(left) => book.record(30, left)
        Err(e) => println(f"refused: {e}")
    }
    println(book.total())
}
"#;

const LEDGER: &str = r#"pub struct Entry {
    pub amount: Int,
    pub left: Int,
}

pub struct Book {
    entries: List<Entry>,
}

impl Book {
    pub fn new() -> Book {
        Book { entries: [] }
    }

    pub fn record(mut self, amount: Int, left: Int) {
        self.entries.push(Entry { amount: amount, left: left })
    }

    pub fn total(self) -> Int {
        var t = 0
        for e in self.entries {
            t += e.amount
        }
        t
    }
}
"#;

fn have_git() -> bool {
    Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

struct Repo {
    dir: PathBuf,
}

impl Repo {
    /// A git repository with the two files committed.
    fn new(name: &str) -> Repo {
        let dir = std::env::temp_dir().join(format!("sigra-gate-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo { dir };
        r.write("app.sg", APP);
        r.write("ledger.sg", LEDGER);
        r.git(&["init", "-q"]);
        r.git(&["add", "-A"]);
        r.git(&["-c", "user.name=Sigra tests", "-c", "user.email=tests@sigra.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "base"]);
        r
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git").args(args).current_dir(&self.dir).output().unwrap();
        assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
    }

    fn write(&self, name: &str, text: &str) {
        let p = self.dir.join(name);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(p, text).unwrap();
    }

    fn edit(&self, name: &str, from: &str, to: &str) {
        let p = self.dir.join(name);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains(from), "`{}` is not in {}", from, name);
        std::fs::write(p, text.replacen(from, to, 1)).unwrap();
    }

    fn sigra(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).current_dir(&self.dir).output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }

    /// `sigra gate --json ARGS app.sg`: (exit status, report).
    fn gate(&self, args: &[&str]) -> (i32, V) {
        self.gate_on("app.sg", args)
    }

    /// `sigra gate --json ARGS ENTRY`.
    fn gate_on(&self, entry: &str, args: &[&str]) -> (i32, V) {
        let mut all = vec!["gate", "--json"];
        all.extend_from_slice(args);
        all.push(entry);
        let (code, out, err) = self.sigra(&all);
        assert!(code == 0 || code == 1, "sigra gate failed to run ({}): {}", code, err);
        (code, parse(&out))
    }

    /// The change most of the tests look at: a new network effect through a new foreign
    /// function, a deleted postcondition, a new field in a public type, a comment.
    fn risky_change(&self) {
        self.edit("app.sg", "    fn labs(x: Int) -> Int\n", "    fn labs(x: Int) -> Int\n    fn net_send(code: Int) uses net.connect\n");
        self.edit("app.sg", "        ensures self.balance >= 0\n", "");
        self.edit("app.sg", "fn main() uses console {", "fn report(n: Int) uses net.connect {\n    net_send(n)\n}\n\nfn main() uses console, net {");
        self.edit("app.sg", "    println(book.total())\n", "    println(book.total())\n    report(1)\n");
        self.edit("ledger.sg", "    pub left: Int,\n", "    pub left: Int,\n    pub note: String,\n");
        self.edit("ledger.sg", "Entry { amount: amount, left: left }", "Entry { amount: amount, left: left, note: \"\" }");
        self.edit("ledger.sg", "        var t = 0\n", "        // add up every entry\n        var t = 0\n");
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn reasons(v: &V) -> Vec<String> {
    strs(get(v, "reasons"))
}

#[test]
fn an_unchanged_program_passes() {
    if !have_git() {
        return;
    }
    let r = Repo::new("unchanged");
    let (code, v) = r.gate(&[]);
    assert_eq!(code, 0);
    assert_eq!(s(get(&v, "verdict")), "pass");
    assert_eq!(num(get(get(&v, "summary"), "files_changed")), 0.0);
    let (_, text, _) = r.sigra(&["gate", "app.sg"]);
    assert!(text.contains("No changes to the program.") && text.contains("Verdict: PASS"), "{}", text);
}

#[test]
fn the_gate_reports_what_a_change_did() {
    if !have_git() {
        return;
    }
    let r = Repo::new("report");
    r.risky_change();
    let (code, v) = r.gate(&[]);
    assert_eq!(code, 1);
    assert_eq!(s(get(&v, "verdict")), "fail");
    assert_eq!(s(get(&v, "base")), "HEAD");

    let files = get(&v, "files");
    assert_eq!(s(get(find(files, "path", "app.sg"), "status")), "modified");
    assert_eq!(num(get(find(files, "path", "ledger.sg"), "lines_added")), 3.0);
    assert_eq!(num(get(find(files, "path", "ledger.sg"), "lines_removed")), 1.0);

    let added: Vec<&str> = arr(get(&v, "functions_added")).iter().map(|f| s(get(f, "name"))).collect();
    assert_eq!(added, vec!["net_send", "report"]);
    let changed = get(&v, "functions_changed");
    assert_eq!(strs(get(find(changed, "name", "Account.withdraw"), "changed")), vec!["contract"]);
    assert_eq!(strs(get(get(find(changed, "name", "Account.withdraw"), "ensures"), "removed")), vec!["self.balance >= 0"]);
    assert_eq!(strs(get(find(changed, "name", "main"), "changed")), vec!["effects", "body"]);
    assert_eq!(strs(get(find(changed, "name", "ledger.Book.record"), "changed")), vec!["body"]);
    assert!(!arr(changed).iter().any(|c| s(get(c, "name")) == "ledger.Book.total"), "a new comment is not a change");

    let entry = find(get(&v, "types_changed"), "name", "ledger.Entry");
    assert_eq!(strs(get(get(entry, "fields"), "added")), vec!["pub note: String"]);
    assert_eq!(get(get(entry, "copy"), "after"), &V::Bool(false));
    assert_eq!(get(entry, "api"), &V::Bool(true));

    let effect = &arr(get(get(&v, "effects"), "added"))[0];
    assert_eq!(s(get(effect, "effect")), "net.connect");
    assert_eq!(strs(get(effect, "via")), vec!["main", "report", "net_send"]);
    assert_eq!(strs(get(get(&v, "foreign"), "added")), vec!["net_send"]);

    let why = reasons(&v);
    assert_eq!(why.len(), 3, "{:?}", why);
    assert!(why[0].contains("`net.connect`") && why[0].contains("--allow-effect net.connect"), "{:?}", why);
    assert!(why[1].contains("net_send") && why[1].contains("--allow-foreign"), "{:?}", why);
    assert!(why[2].contains("`Account.withdraw` lost `ensures self.balance >= 0`") && why[2].contains("--allow-contract-changes"), "{:?}", why);

    let (code, text, _) = r.sigra(&["gate", "app.sg"]);
    assert_eq!(code, 1);
    assert!(text.contains("effects    new net.connect (main -> report -> net_send)"), "{}", text);
    assert!(text.contains("Verdict: FAIL"), "{}", text);
}

#[test]
fn approvals_and_rules_change_the_verdict() {
    if !have_git() {
        return;
    }
    let r = Repo::new("policy");
    r.risky_change();
    let approve = ["--allow-effect", "net", "--allow-foreign", "--allow-contract-changes"];
    let (code, v) = r.gate(&approve);
    assert_eq!(code, 0, "{:?}", reasons(&v));
    // a parent effect covers its children; a child does not cover its parent
    let (code, _) = r.gate(&["--allow-effect", "net.listen", "--allow-foreign", "--allow-contract-changes"]);
    assert_eq!(code, 1);

    let mut strict = approve.to_vec();
    strict.push("--no-api-changes");
    let (code, v) = r.gate(&strict);
    assert_eq!(code, 1);
    assert!(reasons(&v).iter().any(|x| x.contains("public API changed") && x.contains("ledger.Entry")), "{:?}", reasons(&v));

    let mut budget = approve.to_vec();
    budget.extend_from_slice(&["--max-files", "1", "--max-lines", "5", "--max-functions", "10"]);
    let (code, v) = r.gate(&budget);
    assert_eq!(code, 1);
    let why = reasons(&v);
    assert!(why.iter().any(|x| x.contains("touches 2 files")), "{:?}", why);
    assert!(why.iter().any(|x| x.contains("--max-lines")), "{:?}", why);
    assert!(!why.iter().any(|x| x.contains("--max-functions")), "{:?}", why);

    let (code, _, err) = r.sigra(&["gate", "--allow-effect", "nett", "app.sg"]);
    assert_eq!(code, 2);
    assert!(err.contains("unknown effect `nett`"), "{}", err);
}

#[test]
fn the_baseline_can_be_a_branch_or_an_older_copy() {
    if !have_git() {
        return;
    }
    let r = Repo::new("baseline");
    r.write("old/app.sg", APP);
    r.write("old/ledger.sg", LEDGER);
    r.risky_change();
    let (_, from_git) = r.gate(&[]);
    let (_, from_copy) = r.gate(&["--base-file", "old/app.sg"]);
    assert_eq!(s(get(&from_copy, "base")), "old/app.sg");
    for key in ["summary", "files", "functions_changed", "types_changed", "effects", "reasons"] {
        assert_eq!(get(&from_git, key), get(&from_copy, key), "`{}` differs between the two baselines", key);
    }

    // commit the change: the gate against HEAD sees nothing, against HEAD~1 everything
    r.git(&["add", "app.sg", "ledger.sg"]);
    r.git(&["-c", "user.name=Sigra tests", "-c", "user.email=tests@sigra.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "change"]);
    assert_eq!(r.gate(&[]).0, 0);
    let (code, v) = r.gate(&["--base", "HEAD~1"]);
    assert_eq!(code, 1);
    assert_eq!(get(&v, "summary"), get(&from_git, "summary"));

    let (code, _, err) = r.sigra(&["gate", "--base", "no-such-branch", "app.sg"]);
    assert_eq!(code, 2);
    assert!(err.contains("not a commit"), "{}", err);
}

#[test]
fn layout_and_comments_are_not_changes() {
    if !have_git() {
        return;
    }
    let r = Repo::new("layout");
    r.edit("app.sg", "        self.balance -= amount\n", "        // pay out\n        self.balance   -=   amount\n\n");
    r.edit("app.sg", "f\"{self.owner} has only {self.balance}\"", "f\"{ self.owner } has only { self.balance }\"");
    let (code, v) = r.gate(&[]);
    assert_eq!(code, 0);
    assert_eq!(num(get(get(&v, "summary"), "files_changed")), 1.0, "the file did change");
    assert!(arr(get(&v, "functions_changed")).is_empty(), "{:?}", get(&v, "functions_changed"));
}

#[test]
fn new_programs_errors_and_warnings() {
    if !have_git() {
        return;
    }
    let r = Repo::new("errors");
    r.write("fresh.sg", "fn main() uses console {\n    println(\"hi\")\n}\n");
    let (code, v) = r.gate_on("fresh.sg", &[]);
    assert_eq!(code, 1);
    assert_eq!(get(&v, "base_exists"), &V::Bool(false));
    assert_eq!(strs(get(&arr(get(get(&v, "effects"), "added"))[0], "via")), vec!["main", "println"]);
    assert_eq!(r.gate_on("fresh.sg", &["--allow-effect", "console"]).0, 0);

    r.edit("app.sg", "    println(book.total())\n", "    let n: String = book.total()\n    println(n)\n");
    let (code, v) = r.gate(&[]);
    assert_eq!(code, 1);
    assert!(reasons(&v)[0].contains("1 error") && reasons(&v)[0].contains("E0401"), "{:?}", reasons(&v));
    assert_eq!(get(&v, "complete"), &V::Bool(false));

    let r = Repo::new("warnings");
    r.edit("app.sg", "fn main() uses console {", "fn spare() -> Int {\n    1\n}\n\nfn main() uses console {");
    let (code, v) = r.gate(&[]);
    assert_eq!(code, 0, "new warnings are reported, not failed, by default");
    assert_eq!(s(get(&arr(get(get(&v, "diagnostics"), "new_warnings"))[0], "code")), "W0801");
    assert_eq!(r.gate(&["--no-new-warnings"]).0, 1);
}

#[test]
fn outside_git_the_gate_asks_for_a_baseline_file() {
    let dir = std::env::temp_dir().join(format!("sigra-gate-{}-nogit", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("app.sg"), "fn main() {\n}\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sigra")).args(["gate", "app.sg"]).current_dir(&dir).env("GIT_CEILING_DIRECTORIES", std::env::temp_dir()).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--base-file"));
}

const FEES: &str = r#"fn fee(amount: Int) -> Int
    requires amount >= 0
{
    amount / 100
}

test "the fee is one percent" {
    assert(fee(1000) == 10)
}

test "small amounts pay no fee" {
    assert(fee(50) == 0)
}
"#;

#[test]
fn editing_or_deleting_tests_needs_approval_and_tests_can_run() {
    if !have_git() {
        return;
    }
    let r = Repo::new("tests");
    r.write("fees.sg", FEES);
    r.git(&["add", "fees.sg"]);
    r.git(&["-c", "user.name=Sigra tests", "-c", "user.email=tests@sigra.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "fees"]);

    // a bug, with the test changed to agree with it
    r.edit("fees.sg", "amount / 100", "amount / 50");
    r.edit("fees.sg", "fee(1000) == 10", "fee(1000) == 20");
    let (code, v) = r.gate_on("fees.sg", &[]);
    assert_eq!(code, 1);
    let changed = &arr(get(get(&v, "tests"), "changed"))[0];
    assert_eq!(s(get(changed, "name")), "test \"the fee is one percent\"");
    assert_eq!(strs(get(changed, "changed")), vec!["body"]);
    assert!(reasons(&v)[0].contains("--allow-test-changes"), "{:?}", reasons(&v));
    // approved, the edited test passes, but the untouched one shows the bug
    let (code, v) = r.gate_on("fees.sg", &["--allow-test-changes", "--test"]);
    assert_eq!(code, 1);
    let run = get(get(&v, "tests"), "run");
    assert_eq!(num(get(run, "failed")), 1.0);
    assert_eq!(s(get(&arr(get(run, "failures"))[0], "name")), "test \"small amounts pay no fee\"");

    // deleting a test
    r.write("fees.sg", &FEES.replace("test \"small amounts pay no fee\" {\n    assert(fee(50) == 0)\n}\n", ""));
    let (code, v) = r.gate_on("fees.sg", &[]);
    assert_eq!(code, 1);
    assert_eq!(strs(get(get(&v, "tests"), "removed")), vec!["test \"small amounts pay no fee\""]);

    // adding a test is fine, and passing tests pass the gate
    r.write("fees.sg", &format!("{}\ntest \"large amounts\" {{\n    assert(fee(100000) == 1000)\n}}\n", FEES));
    let (code, v) = r.gate_on("fees.sg", &["--test"]);
    assert_eq!(code, 0, "{:?}", reasons(&v));
    assert_eq!(strs(get(get(&v, "tests"), "added")), vec!["test \"large amounts\""]);
    assert_eq!(num(get(get(get(&v, "tests"), "run"), "passed")), 3.0);
}

#[test]
fn new_unsafe_code_needs_approval() {
    if !have_git() {
        return;
    }
    let r = Repo::new("unsafe");
    // a raw pointer read: code the compiler cannot check
    r.edit(
        "app.sg",
        "fn main() uses console {",
        "fn first(p: Ptr<Int>) -> Int {\n    unsafe {\n        p.read()\n    }\n}\n\nfn main() uses console {\n    let p: Ptr<Int> = Ptr.null()\n    if !p.is_null() {\n        println(first(p))\n    }",
    );
    let (code, v) = r.gate(&[]);
    assert_eq!(code, 1);
    assert_eq!(strs(get(&v, "unsafe_added")), vec!["first"]);
    assert!(reasons(&v).iter().any(|x| x.contains("adds `unsafe` code") && x.contains("--allow-unsafe")), "{:?}", reasons(&v));
    assert_eq!(r.gate(&["--allow-unsafe"]).0, 0);
}
