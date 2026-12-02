// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra review` on changes in real git repositories: a regression is found, explained and
//! fixed; new effects, lost contracts and ownership errors are reported where they are; a test
//! that failed before the change is not blamed on it; only the projects a change touches are
//! reviewed; the Markdown and annotation reports are well formed.

use std::path::{Path, PathBuf};
use std::process::Command;

use sigra::json::Json;

fn have_tools() -> bool {
    let ok = |cmd: &str| Command::new(cmd).arg("--version").output().map(|o| o.status.success()).unwrap_or(false);
    ok("clang") && ok("git")
}

fn run(dir: &Path, cmd: &str, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(cmd).args(args).current_dir(dir).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
}

fn sigra(dir: &Path, args: &[&str]) -> (i32, String, String) {
    run(dir, env!("CARGO_BIN_EXE_sigra"), args)
}

fn git(dir: &Path, args: &[&str]) {
    let (code, out, err) = run(dir, "git", args);
    assert_eq!(code, 0, "git {:?}: {}{}", args, out, err);
}

/// A git repository with the projects given as (directory, main.sg), committed.
fn repo(name: &str, projects: &[(&str, &str)]) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sigra-review-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    git(&d, &["init", "-q"]);
    git(&d, &["config", "user.email", "review@example.com"]);
    git(&d, &["config", "user.name", "review"]);
    for (dir, main) in projects {
        let (code, _, err) = sigra(&d, &["new", dir]);
        assert_eq!(code, 0, "{}", err);
        std::fs::write(d.join(dir).join("src/main.sg"), main).unwrap();
    }
    git(&d, &["add", "-A"]);
    git(&d, &["commit", "-q", "-m", "base"]);
    d
}

fn edit(d: &Path, file: &str, from: &str, to: &str) {
    let p = d.join(file);
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains(from), "{} does not contain {:?}", file, from);
    std::fs::write(&p, text.replacen(from, to, 1)).unwrap();
}

fn review_json(d: &Path, args: &[&str]) -> (i32, Json) {
    let mut all = vec!["review", "--json"];
    all.extend_from_slice(args);
    let (code, out, err) = sigra(d, &all);
    let json = Json::parse(&out).unwrap_or_else(|e| panic!("not JSON ({}): {}{}", e, out, err));
    (code, json)
}

fn program(j: &Json) -> &Json {
    &j.get("programs").and_then(|p| p.as_array()).expect("programs")[0]
}

fn strs<'a>(j: &'a Json, path: &[&str]) -> Vec<&'a str> {
    let mut cur = j;
    for (i, k) in path.iter().enumerate() {
        if i + 1 == path.len() {
            return cur.get(k).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
        }
        cur = cur.get(k).unwrap();
    }
    Vec::new()
}

fn s<'a>(j: &'a Json, key: &str) -> &'a str {
    j.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

const BILLING: &str = r#"fn fee(amount: Int) -> Int {
    if amount >= 100 {
        0
    } else {
        5
    }
}

fn discount(price: Int, percent: Int) -> Int
    requires percent >= 0 && percent <= 100
{
    price * percent / 100
}

fn main() uses console {
    println(fee(120))
    println(discount(200, 10))
}

test "large orders ship free" {
    assert(fee(100) == 0)
}

test "small orders pay" {
    assert(fee(20) == 5)
}

test "ten percent off" {
    assert(discount(200, 10) == 20)
}
"#;

#[test]
fn a_regression_is_found_explained_and_fixed() {
    if !have_tools() {
        eprintln!("skipping: clang and git are needed");
        return;
    }
    let d = repo("regression", &[("billing", BILLING)]);
    let main = "billing/src/main.sg";
    // a boundary mistake, a new effect, and a weakened contract
    edit(&d, main, "if amount >= 100", "if amount > 100");
    edit(&d, main, "    requires percent >= 0 && percent <= 100\n", "");
    edit(&d, main, "fn main() uses console {\n", "fn main() uses console, fs.read {\n    match read_file(\"rates.txt\") {\n        Ok(t) => println(t),\n        Err(e) => println(e),\n    }\n");
    let (code, j) = review_json(&d, &["--all"]);
    assert_eq!(code, 1);
    assert_eq!(s(&j, "verdict"), "needs_attention");
    let p = program(&j);
    assert_eq!(s(p, "name"), "billing");
    let kinds: Vec<&str> = p.get("reasons").and_then(|r| r.as_array()).unwrap().iter().map(|r| s(r, "kind")).collect();
    for k in ["regression", "effect", "contract"] {
        assert!(kinds.contains(&k), "no `{}` reason in {:?}", k, kinds);
    }
    // the failing test, and what it did before the change
    let failing = p.get("tests").and_then(|t| t.get("failing")).and_then(|f| f.as_array()).unwrap();
    assert_eq!(failing.len(), 1);
    assert_eq!(s(&failing[0], "name"), "large orders ship free");
    assert_eq!(s(&failing[0], "before"), "passed");
    assert_eq!(s(&failing[0], "file"), main);
    // the verified fix
    let fixes = p.get("fixes").and_then(|f| f.as_array()).unwrap();
    assert_eq!(fixes.len(), 1, "{}", j.to_pretty());
    assert_eq!(fixes[0].get("complete").and_then(|c| c.as_bool()), Some(true));
    assert!(s(&fixes[0], "diff").contains("+    if amount >= 100 {"), "{}", s(&fixes[0], "diff"));
    // the new effect is reported at `main`, with its call path
    let findings = p.get("findings").and_then(|f| f.as_array()).unwrap();
    let effect = findings.iter().find(|f| s(f, "kind") == "effect").expect("an effect finding");
    assert_eq!((s(effect, "file"), effect.get("line").and_then(|l| l.as_i64())), (main, Some(14)));
    assert!(s(effect, "message").contains("main -> read_file"), "{}", s(effect, "message"));
    let contract = findings.iter().find(|f| s(f, "kind") == "contract").expect("a contract finding");
    assert_eq!(s(contract, "level"), "error");
    assert!(s(contract, "title").contains("lost `requires percent >= 0 && percent <= 100`"), "{}", s(contract, "title"));
    // nothing was written
    assert!(std::fs::read_to_string(d.join(main)).unwrap().contains("if amount > 100"));

    // the same review as a pull request comment and as annotations
    let (code, md, _) = sigra(&d, &["review", "--all", "--markdown"]);
    assert_eq!(code, 1);
    assert!(md.starts_with("<!-- sigra-review -->\n## Sigra review: needs attention"), "{}", md);
    for part in ["| `large orders ship free` |", "passed: **a regression**", "**A verified fix**", "```diff", "Nothing has been changed"] {
        assert!(md.contains(part), "no {:?} in:\n{}", part, md);
    }
    let (_, notes, _) = sigra(&d, &["review", "--all", "--annotations"]);
    assert!(!notes.is_empty());
    for line in notes.lines() {
        assert!(line.starts_with("::error ") || line.starts_with("::warning ") || line.starts_with("::notice "), "{}", line);
    }
    assert!(notes.contains("::error file=billing/src/main.sg,line=23,title=Sigra%3A regression%3A"), "{}", notes);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_clean_change_looks_good() {
    if !have_tools() {
        eprintln!("skipping: clang and git are needed");
        return;
    }
    let d = repo("clean", &[("billing", BILLING)]);
    let main = d.join("billing/src/main.sg");
    let mut text = std::fs::read_to_string(&main).unwrap();
    text.push_str("\nfn is_free(amount: Int) -> Bool {\n    fee(amount) == 0\n}\n\ntest \"free above the threshold\" {\n    assert(is_free(150))\n}\n");
    std::fs::write(&main, text).unwrap();
    let (code, j) = review_json(&d, &["--all"]);
    assert_eq!(code, 0, "{}", j.to_pretty());
    assert_eq!(s(&j, "verdict"), "looks_good");
    let p = program(&j);
    assert_eq!(p.get("tests").and_then(|t| t.get("passed")).and_then(|n| n.as_i64()), Some(4));
    assert!(p.get("findings").and_then(|f| f.as_array()).unwrap().iter().all(|f| s(f, "level") != "error"));
    // the text report says so too
    let (code, out, _) = sigra(&d.join("billing"), &["review"]);
    assert_eq!(code, 0);
    assert!(out.contains("billing (billing/src/main.sg): looks good"), "{}", out);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn ownership_errors_are_explained_where_they_are() {
    if !have_tools() {
        eprintln!("skipping: clang and git are needed");
        return;
    }
    let src = "struct Order {\n    items: List<String>,\n}\n\nfn archive(own o: Order) -> Int {\n    o.items.len()\n}\n\nfn count(o: Order) -> Int {\n    o.items.len()\n}\n\nfn main() uses console {\n    let o = Order { items: [\"a\"] }\n    println(count(o))\n}\n";
    let d = repo("ownership", &[("orders", src)]);
    edit(&d, "orders/src/main.sg", "    println(count(o))\n", "    println(archive(o))\n    println(count(o))\n");
    let (code, j) = review_json(&d, &["--all"]);
    assert_eq!(code, 1);
    let p = program(&j);
    assert_eq!(s(p.get("tests").unwrap(), "not_run"), "the program does not compile");
    let error = p.get("findings").and_then(|f| f.as_array()).unwrap().iter().find(|f| s(f, "kind") == "error").expect("an error finding").clone();
    assert!(s(&error, "title").starts_with("E0501 use of moved value"), "{}", s(&error, "title"));
    assert_eq!((s(&error, "file"), error.get("line").and_then(|l| l.as_i64())), ("orders/src/main.sg", Some(16)));
    // the compiler's diagnostic, with where the value moved, and what the error means
    assert!(s(&error, "detail").contains("value moved here"), "{}", s(&error, "detail"));
    assert!(s(&error, "message").contains("a moved-from variable can no longer be used"), "{}", s(&error, "message"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_test_that_failed_before_the_change_is_not_blamed_on_it() {
    if !have_tools() {
        eprintln!("skipping: clang and git are needed");
        return;
    }
    let src = "fn add(a: Int, b: Int) -> Int {\n    a + b\n}\n\nfn main() uses console {\n    println(add(1, 2))\n}\n\ntest \"a wrong expectation\" {\n    assert(add(2, 2) == 5)\n}\n";
    let d = repo("already", &[("calc", src)]);
    let main = d.join("calc/src/main.sg");
    let mut text = std::fs::read_to_string(&main).unwrap();
    text.push_str("\nfn twice(x: Int) -> Int {\n    add(x, x)\n}\n\ntest \"twice\" {\n    assert(twice(3) == 6)\n}\n");
    std::fs::write(&main, text).unwrap();
    let (code, j) = review_json(&d, &["--all", "--max", "0"]);
    let p = program(&j);
    let failing = p.get("tests").and_then(|t| t.get("failing")).and_then(|f| f.as_array()).unwrap();
    assert_eq!(failing.len(), 1);
    assert_eq!(s(&failing[0], "before"), "failed");
    assert_eq!(code, 0, "only the change's own faults need attention: {}", j.to_pretty());
    let finding = p.get("findings").and_then(|f| f.as_array()).unwrap().iter().find(|f| s(f, "kind") == "test").unwrap().clone();
    assert_eq!(s(&finding, "level"), "notice");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn only_the_projects_a_change_touches_are_reviewed() {
    if !have_tools() {
        eprintln!("skipping: clang and git are needed");
        return;
    }
    let other = "fn main() uses console {\n    println(\"report\")\n}\n";
    let d = repo("projects", &[("billing", BILLING), ("reports", other)]);
    // nothing changed: nothing to review
    let (code, j) = review_json(&d, &["--all"]);
    assert_eq!(code, 0);
    assert!(j.get("programs").and_then(|p| p.as_array()).unwrap().is_empty());
    assert_eq!(strs(&j, &["unchanged"]), vec!["billing", "reports"]);
    // one project changed, and one is new and not yet committed
    edit(&d, "billing/src/main.sg", "println(fee(120))", "println(fee(150))");
    let (code, _, err) = sigra(&d, &["new", "audit"]);
    assert_eq!(code, 0, "{}", err);
    let (code, j) = review_json(&d, &["--all"]);
    assert_eq!(code, 0, "{}", j.to_pretty());
    let names: Vec<&str> = j.get("programs").and_then(|p| p.as_array()).unwrap().iter().map(|p| s(p, "name")).collect();
    assert_eq!(names, vec!["billing"], "an untracked project is not a project of the repository yet");
    assert_eq!(strs(&j, &["unchanged"]), vec!["reports"]);
    // a project given by its directory is reviewed whatever the change touches
    let (code, j) = review_json(&d, &["reports"]);
    assert_eq!(code, 0);
    assert_eq!(s(program(&j), "name"), "reports");
    // a base that is not a commit is an error
    let (code, _, err) = sigra(&d, &["review", "--all", "--base", "no-such-branch"]);
    assert_eq!(code, 2);
    assert!(err.contains("`no-such-branch` is not a commit"), "{}", err);
    let _ = std::fs::remove_dir_all(&d);
}
