// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Packages: Sigra projects that use other Sigra projects.
//!
//! A project lists what it uses in `[dependencies]` of its `sigra.toml`:
//!
//! ```toml
//! [dependencies]
//! geometry = { path = "../geometry" }                                  # a directory
//! money = { git = "https://example.com/money.git", tag = "v1.2.0" }    # or rev = "...", branch = "..."
//! ```
//!
//! `import geometry` then loads the library module of that project (its `lib`, by default
//! `src/lib.sg` or `lib.sg`), and `import geometry.shapes` loads `shapes.sg` next to it. Each
//! dependency is visible to the files of the project that lists it, so a dependency's own
//! dependencies are its business.
//!
//! **Fetching is separate from building.** `sigra fetch` clones the git dependencies (those of
//! the dependencies too) into `.sigra/deps/` and writes `sigra.lock`, which pins each one to a
//! commit. Later fetches check out exactly the pinned commits until `sigra fetch --update`.
//! Building never touches the network: a dependency that is not fetched, or whose checkout is
//! not the pinned commit, is an error that says to run `sigra fetch`. Commit `sigra.lock`, and
//! everyone builds the same code.
//!
//! A dependency's code is checked like the project's own: its functions perform only the
//! effects they declare, so `sigra effects` and `sigra gate` show what a new dependency can do.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::project::{self, Value};

pub const LOCK_FILE: &str = "sigra.lock";
/// Where git dependencies are checked out, under the root project.
pub const DEPS_DIR: &str = ".sigra/deps";

#[derive(Clone, Debug, PartialEq)]
pub enum GitRef {
    /// The remote's default branch.
    Default,
    Tag(String),
    Branch(String),
    /// A commit (in full or abbreviated).
    Rev(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A directory, as written and resolved against the project.
    Path { written: String, dir: PathBuf },
    Git { url: String, at: GitRef },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dependency {
    /// The name the project imports it by.
    pub name: String,
    pub source: Source,
}

impl Source {
    /// The source as one line, as the lock file records it.
    pub fn describe(&self) -> String {
        match self {
            Source::Path { written, .. } => format!("path {}", written),
            Source::Git { url, at } => match at {
                GitRef::Default => format!("git {}", url),
                GitRef::Tag(t) => format!("git {} tag {}", url, t),
                GitRef::Branch(b) => format!("git {} branch {}", url, b),
                GitRef::Rev(r) => format!("git {} rev {}", url, r),
            },
        }
    }
}

pub fn valid_name(name: &str) -> bool {
    name.chars().next().map_or(false, |c| c.is_ascii_lowercase()) && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') && name != "std"
}

impl Dependency {
    /// A `name = { ... }` line of [dependencies]; `root` is the project's directory.
    pub fn from_toml(name: &str, v: &Value, root: &Path) -> Result<Dependency, String> {
        if !valid_name(name) {
            return Err(format!("`{}` cannot be a dependency's name: it is imported as a module, so it uses lower-case letters, digits and `_`, starts with a letter, and is not `std`", name));
        }
        let Value::Table(pairs) = v else {
            return Err(format!("`{}` in [dependencies] is a table: `{} = {{ path = \"...\" }}` or `{} = {{ git = \"...\", tag = \"...\" }}`", name, name, name));
        };
        let get = |k: &str| -> Result<Option<String>, String> {
            match pairs.iter().find(|(x, _)| x == k) {
                None => Ok(None),
                Some((_, Value::Str(s))) if !s.is_empty() => Ok(Some(s.clone())),
                Some(_) => Err(format!("`{}` of the dependency `{}` is a non-empty string", k, name)),
            }
        };
        for (k, _) in pairs {
            if !["path", "git", "tag", "branch", "rev"].contains(&k.as_str()) {
                return Err(format!("unknown key `{}` for the dependency `{}` (it has path, or git with tag, branch or rev)", k, name));
            }
        }
        let source = match (get("path")?, get("git")?) {
            (Some(p), None) => {
                if get("tag")?.is_some() || get("branch")?.is_some() || get("rev")?.is_some() {
                    return Err(format!("the dependency `{}` is a path: tag, branch and rev are for git", name));
                }
                Source::Path { dir: root.join(&p), written: p }
            }
            (None, Some(url)) => {
                if url.starts_with('-') {
                    return Err(format!("`{}` is not a git URL", url));
                }
                let at = match (get("tag")?, get("branch")?, get("rev")?) {
                    (None, None, None) => GitRef::Default,
                    (Some(t), None, None) => GitRef::Tag(t),
                    (None, Some(b), None) => GitRef::Branch(b),
                    (None, None, Some(r)) => GitRef::Rev(r),
                    _ => return Err(format!("the dependency `{}` gives more than one of tag, branch and rev", name)),
                };
                Source::Git { url, at }
            }
            (Some(_), Some(_)) => return Err(format!("the dependency `{}` has both a path and a git URL", name)),
            (None, None) => return Err(format!("the dependency `{}` needs a `path` or a `git` URL", name)),
        };
        Ok(Dependency { name: name.to_string(), source })
    }
}

// ----- the lock file ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Locked {
    pub source: String,
    pub commit: Option<String>,
}

/// `sigra.lock`: for each dependency (the dependencies' own included), its source and, for git,
/// the commit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lock(pub BTreeMap<String, Locked>);

impl Lock {
    pub fn read(root: &Path) -> Result<Lock, String> {
        let path = root.join(LOCK_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => return Ok(Lock::default()),
        };
        let mut lock = Lock::default();
        for (table, key, v, line) in project::parse_toml(&text).map_err(|e| format!("{}: {}", path.display(), e))? {
            let Value::Str(s) = v else { return Err(format!("{}:{}: `{}` is a string", path.display(), line, key)) };
            let e = lock.0.entry(table.clone()).or_default();
            match key.as_str() {
                "source" => e.source = s,
                "commit" => e.commit = Some(s),
                _ => return Err(format!("{}:{}: unknown key `{}`", path.display(), line, key)),
            }
        }
        Ok(lock)
    }

    pub fn text(&self) -> String {
        let mut out = String::from("# Written by `sigra fetch`. It pins each dependency; commit it with the project.\n");
        for (name, l) in &self.0 {
            out.push_str(&format!("\n[{}]\nsource = {}\n", name, toml_string(&l.source)));
            if let Some(c) = &l.commit {
                out.push_str(&format!("commit = {}\n", toml_string(c)));
            }
        }
        out
    }
}

fn toml_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ----- where a dependency's code is ---------------------------------------------------------------

/// The directory a dependency's project is in. `root` is the root project's directory, which
/// holds the git checkouts.
pub fn dep_dir(dep: &Dependency, root: &Path) -> PathBuf {
    match &dep.source {
        Source::Path { dir, .. } => dir.clone(),
        Source::Git { .. } => root.join(DEPS_DIR).join(&dep.name),
    }
}

/// The commit a git checkout is at, as `sigra fetch` recorded it.
fn marker(root: &Path, name: &str) -> PathBuf {
    root.join(DEPS_DIR).join(format!("{}.commit", name))
}

/// What `import NAME...` means for a file, given the dependencies its project lists.
pub struct Resolver {
    /// The root project's directory (git checkouts live under it).
    root: Option<PathBuf>,
    /// For each directory, the project above it (cached).
    projects: HashMap<PathBuf, Option<std::rc::Rc<(PathBuf, project::Project)>>>,
    lock: Option<Lock>,
}

impl Resolver {
    /// A resolver for the program whose entry file is `entry`.
    pub fn new(entry: &Path) -> Resolver {
        let root = entry.parent().and_then(|d| project::find(if d.as_os_str().is_empty() { Path::new(".") } else { d })).and_then(|f| f.parent().map(|p| p.to_path_buf()));
        Resolver { root, projects: HashMap::new(), lock: None }
    }

    fn project_of(&mut self, dir: &Path) -> Option<std::rc::Rc<(PathBuf, project::Project)>> {
        if let Some(p) = self.projects.get(dir) {
            return p.clone();
        }
        let p = project::find(if dir.as_os_str().is_empty() { Path::new(".") } else { dir }).and_then(|f| project::load(&f).ok().map(|p| std::rc::Rc::new((f.parent().unwrap_or(Path::new(".")).to_path_buf(), p))));
        self.projects.insert(dir.to_path_buf(), p.clone());
        p
    }

    /// The file `import path` loads from a file in `dir`, when `path[0]` is a dependency of the
    /// project `dir` belongs to: `Ok(None)` when it is not a dependency.
    pub fn resolve(&mut self, dir: &Path, path: &[String]) -> Result<Option<PathBuf>, String> {
        let Some(first) = path.first() else { return Ok(None) };
        let Some(proj) = self.project_of(dir) else { return Ok(None) };
        let Some(dep) = proj.1.dependencies.iter().find(|d| &d.name == first) else { return Ok(None) };
        let root = self.root.clone().unwrap_or_else(|| proj.0.clone());
        let ddir = dep_dir(dep, &root);
        if let Source::Git { .. } = dep.source {
            if self.lock.is_none() {
                self.lock = Some(Lock::read(&root).unwrap_or_default());
            }
            let pinned = self.lock.as_ref().and_then(|l| l.0.get(&dep.name)).filter(|l| l.source == dep.source.describe()).and_then(|l| l.commit.clone());
            let have = std::fs::read_to_string(marker(&root, &dep.name)).ok().map(|s| s.trim().to_string());
            match (pinned, have) {
                (Some(p), Some(h)) if p == h && ddir.is_dir() => {}
                (None, _) => return Err(format!("the dependency `{}` is not in {}; run `sigra fetch`", dep.name, LOCK_FILE)),
                _ => return Err(format!("the dependency `{}` is not fetched at the commit {} pins; run `sigra fetch`", dep.name, LOCK_FILE)),
            }
        }
        let toml = ddir.join(project::FILE);
        let dp = project::load(&toml).map_err(|e| format!("the dependency `{}` is not a Sigra project: {}", dep.name, e))?;
        let lib = dp.lib.ok_or_else(|| format!("the dependency `{}` has no library module: give `lib` in its [package], or add src/lib.sg", dep.name))?;
        if path.len() == 1 {
            return Ok(Some(lib));
        }
        let mut p = lib.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        for seg in &path[1..] {
            p.push(seg);
        }
        p.set_extension("sg");
        Ok(Some(p))
    }
}

// ----- fetching -----------------------------------------------------------------------------------

/// What `sigra fetch` did for one dependency.
#[derive(Debug)]
pub struct Fetched {
    pub name: String,
    pub source: String,
    pub commit: Option<String>,
    /// `true` when the checkout changed.
    pub changed: bool,
}

fn git(args: &[&str], dir: Option<&Path>) -> Result<String, String> {
    let mut c = Command::new("git");
    // never run another program on behalf of a URL
    c.args(["-c", "protocol.ext.allow=never", "-c", "advice.detachedHead=false"]);
    if let Some(d) = dir {
        c.arg("-C").arg(d);
    }
    c.args(args).env("GIT_TERMINAL_PROMPT", "0");
    let out = c.output().map_err(|e| format!("cannot run git: {}", e))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Fetch every git dependency of the project at `root` (and of its dependencies) and write the
/// lock file. With `update`, branches and tags are looked up again instead of using the pins.
pub fn fetch(root: &Path, update: bool) -> Result<Vec<Fetched>, String> {
    let proj = project::load(&root.join(project::FILE))?;
    let old = Lock::read(root)?;
    let mut lock = Lock::default();
    let mut done: Vec<Fetched> = Vec::new();
    // breadth first over the dependency graph; a name always means one source
    let mut queue: Vec<(Dependency, String)> = proj.dependencies.iter().map(|d| (d.clone(), proj.name.clone())).collect();
    let mut i = 0;
    while i < queue.len() {
        let (dep, by) = queue[i].clone();
        i += 1;
        let source = dep.source.describe();
        if let Some(prev) = lock.0.get(&dep.name) {
            if prev.source != source {
                return Err(format!("two dependencies are named `{}`: {} and {} (the second is used by `{}`)", dep.name, prev.source, source, by));
            }
            continue;
        }
        let mut entry = Locked { source: source.clone(), commit: None };
        let mut changed = false;
        if let Source::Git { url, at } = &dep.source {
            let pinned = if update { None } else { old.0.get(&dep.name).filter(|l| l.source == source).and_then(|l| l.commit.clone()) };
            let (commit, ch) = checkout(root, &dep.name, url, at, pinned.as_deref())?;
            entry.commit = Some(commit);
            changed = ch;
        }
        let dir = dep_dir(&dep, root);
        let dp = project::load(&dir.join(project::FILE)).map_err(|e| format!("the dependency `{}` is not a Sigra project: {}", dep.name, e))?;
        if dp.lib.is_none() {
            return Err(format!("the dependency `{}` has no library module: give `lib` in its [package], or add src/lib.sg", dep.name));
        }
        for d in dp.dependencies {
            queue.push((d, dep.name.clone()));
        }
        done.push(Fetched { name: dep.name.clone(), source, commit: entry.commit.clone(), changed });
        lock.0.insert(dep.name.clone(), entry);
    }
    if lock != old || !root.join(LOCK_FILE).exists() {
        std::fs::write(root.join(LOCK_FILE), lock.text()).map_err(|e| format!("cannot write {}: {}", LOCK_FILE, e))?;
    }
    Ok(done)
}

/// Check out a git dependency at its pinned commit, or at the commit its reference names now.
/// Returns the commit and whether the checkout changed.
fn checkout(root: &Path, name: &str, url: &str, at: &GitRef, pinned: Option<&str>) -> Result<(String, bool), String> {
    let dir = root.join(DEPS_DIR).join(name);
    let fail = |what: &str, e: String| format!("the dependency `{}` ({}): {}: {}", name, url, what, e);
    if !dir.join(".git").exists() {
        std::fs::create_dir_all(&dir).map_err(|e| fail("cannot create its directory", e.to_string()))?;
        git(&["init", "-q"], Some(&dir)).map_err(|e| fail("git init failed", e))?;
    }
    let has = |c: &str| git(&["rev-parse", "--verify", "-q", &format!("{}^{{commit}}", c)], Some(&dir)).ok().filter(|s| !s.is_empty());
    let fetch_all = || git(&["fetch", "-q", "--", url, "+refs/heads/*:refs/remotes/dep/*", "+refs/tags/*:refs/tags/*"], Some(&dir)).map_err(|e| fail("cannot fetch", e));
    let want = match pinned {
        Some(c) => match has(c) {
            Some(full) => full,
            None => {
                fetch_all()?;
                has(c).ok_or_else(|| format!("the dependency `{}` is pinned to {} in {}, which {} no longer has; run `sigra fetch --update` to pin it again", name, c, LOCK_FILE, url))?
            }
        },
        None => {
            let refspec = match at {
                GitRef::Default => Some("HEAD".to_string()),
                GitRef::Tag(t) => Some(format!("refs/tags/{}", t)),
                GitRef::Branch(b) => Some(format!("refs/heads/{}", b)),
                GitRef::Rev(_) => None,
            };
            match (refspec, at) {
                (Some(r), _) => {
                    git(&["fetch", "-q", "--", url, &r], Some(&dir)).map_err(|e| fail(&format!("cannot fetch {}", r), e))?;
                    has("FETCH_HEAD").ok_or_else(|| fail("the fetched reference is not a commit", String::new()))?
                }
                (None, GitRef::Rev(r)) => {
                    if has(r).is_none() {
                        fetch_all()?;
                    }
                    has(r).ok_or_else(|| format!("the dependency `{}`: {} has no commit {}", name, url, r))?
                }
                _ => unreachable!(),
            }
        }
    };
    let now = git(&["rev-parse", "-q", "--verify", "HEAD"], Some(&dir)).ok();
    let changed = now.as_deref() != Some(want.as_str());
    if changed {
        git(&["checkout", "-q", "--force", "--detach", &want], Some(&dir)).map_err(|e| fail("cannot check out", e))?;
    }
    std::fs::write(marker(root, name), format!("{}\n", want)).map_err(|e| fail("cannot record the commit", e.to_string()))?;
    Ok((want, changed))
}

// ----- sigra add ----------------------------------------------------------------------------------

/// Add a dependency line to the project file at `toml`, in [dependencies] (created if needed).
pub fn add_to_project(toml: &Path, name: &str, fields: &[(&str, String)]) -> Result<(), String> {
    let text = std::fs::read_to_string(toml).map_err(|e| format!("cannot read {}: {}", toml.display(), e))?;
    let line = format!("{} = {{ {} }}", name, fields.iter().map(|(k, v)| format!("{} = {}", k, toml_string(v))).collect::<Vec<_>>().join(", "));
    // check the line before writing it
    let root = toml.parent().unwrap_or(Path::new("."));
    let entries = project::parse_toml(&format!("[dependencies]\n{}\n", line))?;
    Dependency::from_toml(name, &entries[0].2, root)?;
    if project::load(toml)?.dependencies.iter().any(|d| d.name == name) {
        return Err(format!("`{}` is already a dependency; change it in {}", name, toml.display()));
    }
    let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
    match lines.iter().position(|l| l.trim() == "[dependencies]") {
        Some(i) => {
            // after the table's last entry
            let mut at = i + 1;
            let mut j = i + 1;
            while j < lines.len() && !lines[j].trim_start().starts_with('[') {
                if !lines[j].trim().is_empty() {
                    at = j + 1;
                }
                j += 1;
            }
            lines.insert(at, line);
        }
        None => {
            if lines.last().map_or(false, |l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push("[dependencies]".into());
            lines.push(line);
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    std::fs::write(toml, out).map_err(|e| format!("cannot write {}: {}", toml.display(), e))?;
    // the file must still load
    project::load(toml).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dep(line: &str) -> Result<Dependency, String> {
        let e = project::parse_toml(&format!("[dependencies]\n{}\n", line))?;
        Dependency::from_toml(&e[0].1, &e[0].2, Path::new("/p"))
    }

    #[test]
    fn dependency_lines() {
        assert_eq!(dep("geo = { path = \"../geo\" }").unwrap().source, Source::Path { written: "../geo".into(), dir: PathBuf::from("/p/../geo") });
        assert_eq!(dep("m = { git = \"https://x/m.git\", tag = \"v1\" }").unwrap().source, Source::Git { url: "https://x/m.git".into(), at: GitRef::Tag("v1".into()) });
        assert_eq!(dep("m = { git = \"https://x/m.git\" }").unwrap().source.describe(), "git https://x/m.git");
        assert!(dep("m = { git = \"u\", tag = \"a\", rev = \"b\" }").unwrap_err().contains("more than one"));
        assert!(dep("m = { path = \"a\", git = \"u\" }").unwrap_err().contains("both"));
        assert!(dep("m = { }").unwrap_err().contains("needs a `path`"));
        assert!(dep("m = { path = \"a\", tag = \"x\" }").unwrap_err().contains("for git"));
        assert!(dep("m = { url = \"a\" }").unwrap_err().contains("unknown key `url`"));
        assert!(dep("m = \"1.0\"").unwrap_err().contains("is a table"));
        assert!(dep("Geo = { path = \"a\" }").unwrap_err().contains("lower-case"));
        assert!(dep("std = { path = \"a\" }").is_err());
        assert!(dep("m = { git = \"--upload-pack=x\" }").unwrap_err().contains("not a git URL"));
    }

    #[test]
    fn the_lock_file_reads_back() {
        let mut l = Lock::default();
        l.0.insert("geo".into(), Locked { source: "path ../geo".into(), commit: None });
        l.0.insert("money".into(), Locked { source: "git https://x/\"m\".git tag v1".into(), commit: Some("0123abcd".into()) });
        let dir = std::env::temp_dir().join(format!("sigra-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(LOCK_FILE), l.text()).unwrap();
        assert_eq!(Lock::read(&dir).unwrap(), l);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
