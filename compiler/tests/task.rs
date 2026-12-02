// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The stop protocol, end to end, in a temporary git repository: `sigra task init`, `check` and
//! `show`, with every verdict:
//! - DONE, and DONE because nothing needed to change;
//! - CONTINUE with what remains, regressions included;
//! - STOP for each reason: an edited or deleted acceptance test, a change that needs a person's
//!   approval, an exceeded budget, exhausted attempts, no progress.
//!
//! Skipped when `git` is not installed.

use std::path::PathBuf;
use std::process::Command;

mod common;
use common::*;

const BANK: &str = r#"struct Account {
    owner: String,
    balance: Int,
}

impl Account {
    fn withdraw(mut self, amount: Int) -> Result<Int, String>
        requires amount > 0
    {
        self.balance -= amount
        Ok(self.balance)
    }
}

test "a normal withdrawal" {
    var a = Account { owner: "fox", balance: 100 }
    assert(a.withdraw(30) == Ok(70))
}

test "withdrawing more than the balance is refused" {
    var a = Account { owner: "fox", balance: 10 }
    assert(a.withdraw(20).is_err())
    assert(a.balance == 10)
}

fn main() uses console {
    var a = Account { owner: "fox", balance: 100 }
    println(a.withdraw(30))
}
"#;

const FIX: (&str, &str) = ("        self.balance -= amount\n", "        if amount > self.balance {\n            return Err(f\"{self.owner} has only {self.balance}\")\n        }\n        self.balance -= amount\n");
const ACCEPT: &str = "withdrawing more than the balance is refused";

fn have_git() -> bool {
    Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

struct Repo {
    dir: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Repo {
        let dir = std::env::temp_dir().join(format!("sigra-task-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("bank.sg"), BANK).unwrap();
        let r = Repo { dir };
        r.commit("base");
        r
    }

    fn commit(&self, msg: &str) {
        for args in [vec!["init", "-q"], vec!["add", "-A"], vec!["-c", "user.name=Sigra tests", "-c", "user.email=tests@sigra.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", msg]] {
            if args[0] == "init" && self.dir.join(".git").exists() {
                continue;
            }
            let out = Command::new("git").args(&args).current_dir(&self.dir).output().unwrap();
            assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
        }
    }

    fn edit(&self, from: &str, to: &str) {
        let p = self.dir.join("bank.sg");
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains(from), "`{}` is not in bank.sg", from);
        std::fs::write(p, text.replacen(from, to, 1)).unwrap();
    }

    fn reset(&self) {
        std::fs::write(self.dir.join("bank.sg"), BANK).unwrap();
    }

    fn sigra(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).current_dir(&self.dir).output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }

    fn init(&self, extra: &[&str]) -> (i32, String, String) {
        let mut args = vec!["task", "init", "--accept", ACCEPT];
        args.extend_from_slice(extra);
        args.push("bank.sg");
        self.sigra(&args)
    }

    /// `sigra task check --json`: (exit status, report).
    fn check(&self) -> (i32, V) {
        let (code, out, err) = self.sigra(&["task", "check", "--json"]);
        assert!(matches!(code, 0 | 1 | 3), "task check failed to run ({}): {}", code, err);
        (code, parse(&out))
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
fn continue_until_the_acceptance_tests_pass_then_done() {
    if !have_git() {
        return;
    }
    let r = Repo::new("done");
    let (code, out, err) = r.init(&["--goal", "Refuse overdrafts"]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains("FAIL  test \"withdrawing more than the balance is refused\""), "{}", out);
    assert!(r.dir.join(".sigra/task.json").exists() && r.dir.join(".sigra/task.state.json").exists());

    let (code, v) = r.check();
    assert_eq!(code, 1);
    assert_eq!(s(get(&v, "verdict")), "continue");
    assert_eq!(num(get(&v, "attempt")), 1.0);
    assert_eq!(s(get(&arr(get(&v, "acceptance"))[0], "status")), "fail");
    assert!(reasons(&v)[0].starts_with("make test \"withdrawing more than the balance is refused\" pass"), "{:?}", reasons(&v));

    // checking again without changing anything does not use an attempt
    let (_, v) = r.check();
    assert_eq!(num(get(&v, "attempt")), 1.0);
    assert_eq!(get(&v, "unchanged_since_last_check"), &V::Bool(true));

    r.edit(FIX.0, FIX.1);
    let (code, v) = r.check();
    assert_eq!(code, 0, "{:?}", reasons(&v));
    assert_eq!(s(get(&v, "verdict")), "done");
    assert_eq!(get(&v, "no_change_needed"), &V::Bool(false));
    assert_eq!(strs(get(get(&v, "change"), "functions_changed")), vec!["Account.withdraw"]);
    assert_eq!(num(get(&v, "attempt")), 2.0);

    // the base is pinned: committing the work does not hide it
    r.commit("fix");
    let (code, v) = r.check();
    assert_eq!(code, 0);
    assert_eq!(num(get(get(&v, "change"), "files_changed")), 1.0);

    let (code, out, _) = r.sigra(&["task", "show"]);
    assert_eq!(code, 0);
    assert!(out.contains("Task: Refuse overdrafts") && out.contains("1. continue") && out.contains("2. done"), "{}", out);
}

#[test]
fn nothing_to_do_is_a_valid_result() {
    if !have_git() {
        return;
    }
    let r = Repo::new("nothing");
    let (code, out, _) = r.sigra(&["task", "init", "--accept", "a normal withdrawal", "bank.sg"]);
    assert_eq!(code, 0);
    assert!(out.contains("Nothing to do: the acceptance tests already pass"), "{}", out);
    assert!(out.contains("Already failing before the task"), "{}", out);
    let (code, v) = r.check();
    assert_eq!(code, 0, "{:?}", reasons(&v));
    assert_eq!(get(&v, "no_change_needed"), &V::Bool(true));
    assert_eq!(strs(get(get(&v, "other_tests"), "known_failures")), vec![ACCEPT], "a test that failed before the task is reported, not counted");
}

#[test]
fn the_definition_of_done_cannot_be_edited() {
    if !have_git() {
        return;
    }
    let r = Repo::new("edited");
    r.init(&[]);
    r.edit(FIX.0, FIX.1);
    r.edit("    assert(a.balance == 10)\n", "    assert(a.balance >= 0)\n");
    let (code, v) = r.check();
    assert_eq!(code, 3);
    assert_eq!(s(get(&arr(get(&v, "acceptance"))[0], "status")), "edited");
    assert!(reasons(&v).iter().any(|x| x.contains("was edited; only a person can change the definition of done")), "{:?}", reasons(&v));

    r.reset();
    r.edit("test \"withdrawing more than the balance is refused\" {", "test \"overdrafts\" {");
    let (code, v) = r.check();
    assert_eq!(code, 3);
    assert_eq!(s(get(&arr(get(&v, "acceptance"))[0], "status")), "missing");
}

#[test]
fn approvals_and_budgets_belong_to_a_person() {
    if !have_git() {
        return;
    }
    let r = Repo::new("approval");
    r.init(&[]);
    r.edit(FIX.0, FIX.1);
    r.edit("fn main() uses console {", "extern \"C\" {\n    fn send_report(code: Int) uses net.connect\n}\n\nfn main() uses console, net {\n    send_report(1)");
    let (code, v) = r.check();
    assert_eq!(code, 3);
    let why = reasons(&v);
    assert!(why.iter().any(|x| x.starts_with("needs a person's approval: the change gives the program the effect `net.connect`")), "{:?}", why);
    assert!(why.iter().any(|x| x.contains("foreign code")), "{:?}", why);
    // a person who approves creates the task with the permission
    let (code, _, _) = r.init(&["--allow-effect", "net", "--allow-foreign"]);
    assert_eq!(code, 0);
    let (code, v) = r.check();
    assert_eq!(code, 0, "{:?}", reasons(&v));

    r.reset();
    r.init(&["--max-lines", "2"]);
    r.edit(FIX.0, FIX.1);
    let (code, v) = r.check();
    assert_eq!(code, 3);
    assert!(reasons(&v).iter().any(|x| x.contains("--max-lines") && x.contains("larger than the task allows")), "{:?}", reasons(&v));
}

#[test]
fn attempts_run_out_and_lack_of_progress_stops() {
    if !have_git() {
        return;
    }
    let r = Repo::new("attempts");
    r.init(&["--attempts", "2"]);
    assert_eq!(r.check().0, 1);
    r.edit("        self.balance -= amount\n", "        // not a fix\n        self.balance -= amount\n");
    let (code, v) = r.check();
    assert_eq!(code, 3);
    assert!(reasons(&v)[0].starts_with("no success after 2 attempts"), "{:?}", reasons(&v));

    r.reset();
    r.init(&[]);
    assert_eq!(r.check().0, 1);
    r.edit("        self.balance -= amount\n", "        let before = self.balance\n        self.balance -= amount\n");
    assert_eq!(r.check().0, 1);
    r.edit("        let before = self.balance\n", "        let previous = self.balance\n");
    let (code, v) = r.check();
    assert_eq!(code, 3);
    assert!(reasons(&v)[0].starts_with("no progress: the same problems remained for the last 3 attempts"), "{:?}", reasons(&v));
}

#[test]
fn breaking_another_test_is_not_done() {
    if !have_git() {
        return;
    }
    let r = Repo::new("regression");
    r.init(&[]);
    // fixes the acceptance test, but breaks the normal withdrawal
    r.edit(FIX.0, "        if amount >= 20 {\n            return Err(\"no\")\n        }\n        self.balance -= amount\n");
    let (code, v) = r.check();
    assert_eq!(code, 1);
    assert_eq!(s(get(&arr(get(&v, "acceptance"))[0], "status")), "pass");
    assert_eq!(s(get(&arr(get(get(&v, "other_tests"), "failures"))[0], "name")), "a normal withdrawal");
    assert!(reasons(&v)[0].contains("which is not an acceptance test but now fails"), "{:?}", reasons(&v));
}

#[test]
fn starting_a_task_needs_a_real_definition_of_done() {
    if !have_git() {
        return;
    }
    let r = Repo::new("init");
    let (code, _, err) = r.sigra(&["task", "init", "bank.sg"]);
    assert_eq!(code, 2);
    assert!(err.contains("at least one acceptance test"), "{}", err);
    let (code, _, err) = r.sigra(&["task", "init", "--accept", "no such test", "bank.sg"]);
    assert_eq!(code, 2);
    assert!(err.contains("there is no test named \"no such test\"") && err.contains("\"a normal withdrawal\""), "{}", err);
    let (code, _, err) = r.sigra(&["task", "check"]);
    assert_eq!(code, 2);
    assert!(err.contains("there is no task"), "{}", err);
    let (code, _, err) = r.sigra(&["task", "init", "--accept", ACCEPT, "--base", "nope", "bank.sg"]);
    assert_eq!(code, 2);
    assert!(err.contains("not a commit"), "{}", err);
}
