// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Packages: path and git dependencies, the lock file, and builds that never fetch. The git
//! dependencies are local repositories made by the test.

use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sigra-packages-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn sigra(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).current_dir(dir).env_remove("SIGRA_LANG").output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into(), String::from_utf8_lossy(&out.stderr).into())
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"]).args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn app(dir: &Path, deps: &str, main: &str) {
    write(&dir.join("sigra.toml"), &format!("[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.sg\"\n\n[run]\nallow = []\n{}", deps));
    write(&dir.join("src/main.sg"), main);
}

#[test]
fn a_path_dependency_is_imported_by_name() {
    let root = scratch("path");
    let geo = root.join("geometry");
    write(&geo.join("sigra.toml"), "[package]\nname = \"geometry\"\nversion = \"1.0.0\"\n");
    write(&geo.join("src/lib.sg"), "pub fn area(w: Int, h: Int) -> Int {\n    w * h\n}\n");
    write(&geo.join("src/shapes.sg"), "pub struct Square {\n    pub side: Int,\n}\n\npub fn square(side: Int) -> Square {\n    Square { side: side }\n}\n");
    let a = root.join("app");
    app(&a, "", "import geometry\nimport geometry.shapes\n\nfn main() uses console {\n    let s = shapes.square(3)\n    println(geometry.area(s.side, 4))\n}\n");

    // `sigra add` writes the path relative to the project and records it in the lock
    let (code, out, err) = sigra(&a, &["add", "geometry", "--path", "../geometry"]);
    assert_eq!(code, 0, "{}{}", out, err);
    let toml = std::fs::read_to_string(a.join("sigra.toml")).unwrap();
    assert!(toml.ends_with("[dependencies]\ngeometry = { path = \"../geometry\" }\n"), "{}", toml);
    let lock = std::fs::read_to_string(a.join("sigra.lock")).unwrap();
    assert!(lock.contains("[geometry]\nsource = \"path ../geometry\"\n"), "{}", lock);

    let (code, out, err) = sigra(&a, &["run"]);
    assert_eq!((code, out.as_str()), (0, "12\n"), "{}", err);

    // adding it again is refused; so is a name that cannot be a module
    let (code, _, err) = sigra(&a, &["add", "geometry", "--path", "../geometry"]);
    assert_eq!(code, 1);
    assert!(err.contains("already a dependency"), "{}", err);
    let (code, _, err) = sigra(&a, &["add", "Geo", "--path", "../geometry"]);
    assert_eq!(code, 1);
    assert!(err.contains("lower-case"), "{}", err);

    // a module next to the importing file with the same name is ambiguous
    write(&a.join("src/geometry.sg"), "pub fn area(w: Int, h: Int) -> Int {\n    0\n}\n");
    let (code, _, err) = sigra(&a, &["check"]);
    assert_eq!(code, 1);
    assert!(err.contains("error[E0308]: `geometry` is both a dependency in sigra.toml and a module next to this file"), "{}", err);
    std::fs::remove_file(a.join("src/geometry.sg")).unwrap();

    // a project without a library module cannot be a dependency
    std::fs::rename(geo.join("src/lib.sg"), geo.join("src/main.sg")).unwrap();
    let (code, _, err) = sigra(&a, &["check"]);
    assert_eq!(code, 1);
    assert!(err.contains("has no library module"), "{}", err);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn git_dependencies_are_pinned_and_builds_never_fetch() {
    let root = scratch("git");
    // a library in a git repository, with a dependency of its own inside it
    let repo = root.join("money");
    write(&repo.join("sigra.toml"), "[package]\nname = \"money\"\nversion = \"1.0.0\"\nlib = \"money.sg\"\n\n[dependencies]\ncents = { path = \"cents\" }\n");
    write(&repo.join("money.sg"), "import cents\n\npub fn show(c: Int) -> String {\n    f\"${c / 100}.{cents.two(c % 100)}\"\n}\n");
    write(&repo.join("cents/sigra.toml"), "[package]\nname = \"cents\"\nversion = \"1.0.0\"\n");
    write(&repo.join("cents/lib.sg"), "pub fn two(n: Int) -> String {\n    if n < 10 { f\"0{n}\" } else { f\"{n}\" }\n}\n");
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "one"]);
    git(&repo, &["tag", "v1"]);
    let v1 = git(&repo, &["rev-parse", "HEAD"]);

    let a = root.join("app");
    app(&a, "", "import money\n\nfn main() uses console {\n    println(money.show(1205))\n}\n");
    let url = repo.display().to_string();
    let (code, out, err) = sigra(&a, &["add", "money", "--git", &url, "--branch", "main"]);
    assert_eq!(code, 0, "{}{}", out, err);
    assert!(out.contains(&v1[..12]), "{}", out);
    let lock = std::fs::read_to_string(a.join("sigra.lock")).unwrap();
    assert!(lock.contains(&format!("[money]\nsource = \"git {} branch main\"\ncommit = \"{}\"\n", url, v1)), "{}", lock);
    // the dependency's own dependency is in the lock too
    assert!(lock.contains("[cents]\nsource = \"path cents\"\n"), "{}", lock);
    let (code, out, err) = sigra(&a, &["run"]);
    assert_eq!((code, out.as_str()), (0, "$12.05\n"), "{}", err);

    // the library changes upstream; the lock keeps the project where it was
    write(&repo.join("money.sg"), "import cents\n\npub fn show(c: Int) -> String {\n    f\"{c / 100}.{cents.two(c % 100)} USD\"\n}\n");
    git(&repo, &["commit", "-q", "-am", "two"]);
    let v2 = git(&repo, &["rev-parse", "HEAD"]);
    let (code, _, err) = sigra(&a, &["fetch"]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(sigra(&a, &["run"]).1, "$12.05\n");
    // until the project asks for the update
    let (code, out, err) = sigra(&a, &["fetch", "--update"]);
    assert_eq!(code, 0, "{}", err);
    assert!(out.contains(&v2[..12]) && out.contains("(checked out)"), "{}", out);
    assert!(std::fs::read_to_string(a.join("sigra.lock")).unwrap().contains(&v2));
    assert_eq!(sigra(&a, &["run"]).1, "12.05 USD\n");

    // a copy of the project with the lock but without the checkouts: building says to fetch,
    // and fetching gives exactly the pinned commit
    let b = root.join("copy");
    app(&b, "", "");
    std::fs::copy(a.join("sigra.toml"), b.join("sigra.toml")).unwrap();
    std::fs::copy(a.join("sigra.lock"), b.join("sigra.lock")).unwrap();
    std::fs::copy(a.join("src/main.sg"), b.join("src/main.sg")).unwrap();
    let (code, _, err) = sigra(&b, &["check"]);
    assert_eq!(code, 1);
    assert!(err.contains("error[E0308]: the dependency `money` is not fetched at the commit sigra.lock pins; run `sigra fetch`"), "{}", err);
    // even when upstream has moved on
    write(&repo.join("money.sg"), "pub fn show(c: Int) -> String {\n    \"three\"\n}\n");
    git(&repo, &["commit", "-q", "-am", "three"]);
    let (code, _, err) = sigra(&b, &["fetch"]);
    assert_eq!(code, 0, "{}", err);
    assert_eq!(sigra(&b, &["run"]).1, "12.05 USD\n");

    // pinning to a tag
    let c = root.join("tagged");
    app(&c, &format!("\n[dependencies]\nmoney = {{ git = \"{}\", tag = \"v1\" }}\n", url), "import money\n\nfn main() uses console {\n    println(money.show(7))\n}\n");
    let (code, _, err) = sigra(&c, &["check"]);
    assert_eq!(code, 1);
    assert!(err.contains("is not in sigra.lock; run `sigra fetch`"), "{}", err);
    assert_eq!(sigra(&c, &["fetch"]).0, 0);
    assert_eq!(sigra(&c, &["run"]).1, "$0.07\n");

    // a tag that does not exist
    let d = root.join("bad");
    app(&d, &format!("\n[dependencies]\nmoney = {{ git = \"{}\", tag = \"v9\" }}\n", url), "fn main() {}\n");
    let (code, _, err) = sigra(&d, &["fetch"]);
    assert_eq!(code, 1);
    assert!(err.contains("the dependency `money`") && err.contains("refs/tags/v9"), "{}", err);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_dependency_is_checked_like_the_project() {
    // what a dependency does shows in the effects of the functions that call it
    let root = scratch("effects");
    let lib = root.join("clockwork");
    write(&lib.join("sigra.toml"), "[package]\nname = \"clockwork\"\nversion = \"1.0.0\"\n");
    write(&lib.join("lib.sg"), "pub fn tick() -> Int uses clock {\n    clock_ns()\n}\n");
    let a = root.join("app");
    app(&a, "\n[dependencies]\nclockwork = { path = \"../clockwork\" }\n", "import clockwork\n\nfn main() uses console {\n    println(clockwork.tick())\n}\n");
    let (code, _, err) = sigra(&a, &["check"]);
    assert_eq!(code, 1);
    assert!(err.contains("error[E0601]: `main` performs the effect `clock`"), "{}", err);
    let _ = std::fs::remove_dir_all(&root);
}
