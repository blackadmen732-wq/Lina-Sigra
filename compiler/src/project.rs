// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Projects: a `sigra.toml` file next to the sources.
//!
//! ```toml
//! [package]
//! name = "ledger"
//! version = "0.1.0"
//! main = "src/main.sg"          # the entry module (default: src/main.sg, or main.sg)
//!
//! [build]
//! output = "build/ledger"       # where `sigra build` writes the program
//! link = ["c/rates.o", "-lm"]   # extra linker arguments; paths are relative to the project
//!
//! [run]
//! allow = ["fs.read", "clock"]  # effects `sigra run` grants (console always is)
//!
//! [test]
//! allow = ["fs.read"]           # effects `sigra test` grants
//! timeout = 10                  # seconds per test
//!
//! [dependencies]                # other Sigra projects, imported by name (see `packages`)
//! geometry = { path = "../geometry" }
//! money = { git = "https://example.com/money.git", tag = "v1.2.0" }
//! ```
//!
//! A project that others import names its library module with `lib` in [package] (default:
//! `src/lib.sg`, or `lib.sg`).
//!
//! Commands given no source file use the project found in the current directory or above it;
//! given a file inside a project, they use that project's settings. Options on the command line
//! add to the project's (`--link`, `--allow`) or replace them (`-o`, `--timeout`).
//!
//! The file is read by a small reader for the part of TOML a project needs: tables, strings,
//! integers, floats, booleans, arrays (over several lines too), inline tables and comments. Unknown tables and
//! keys are errors, so a misspelt setting never passes silently.

use std::path::{Path, PathBuf};

use crate::semantic::collect::suggest_name;
use crate::semantic::types::KNOWN_EFFECTS;

pub const FILE: &str = "sigra.toml";

#[derive(Clone, Debug, Default)]
pub struct Project {
    /// The directory that holds `sigra.toml`.
    pub root: PathBuf,
    pub name: String,
    pub version: String,
    /// The entry module.
    pub main: PathBuf,
    pub output: Option<PathBuf>,
    pub link: Vec<String>,
    pub run_allow: Vec<String>,
    pub test_allow: Vec<String>,
    pub test_timeout: Option<f64>,
    /// The module other projects import, when it exists.
    pub lib: Option<PathBuf>,
    pub dependencies: Vec<crate::packages::Dependency>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Arr(Vec<Value>),
    /// An inline table: `{ key = value, ... }`.
    Table(Vec<(String, Value)>),
}

impl Value {
    fn kind(&self) -> &'static str {
        match self {
            Value::Str(_) => "a string",
            Value::Int(_) => "an integer",
            Value::Float(_) => "a number",
            Value::Bool(_) => "a boolean",
            Value::Arr(_) => "an array",
            Value::Table(_) => "a table",
        }
    }
}

/// One `key = value` line: its table, key, value and line number.
pub type Entry = (String, String, Value, usize);

/// Read the TOML subset a project file uses.
pub fn parse_toml(text: &str) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    let mut table = String::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let n = i + 1;
        let line = strip_comment(lines[i]).trim().to_string();
        i += 1;
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            if rest.starts_with('[') {
                return Err(format!("line {}: arrays of tables (`[[...]]`) are not used in sigra.toml", n));
            }
            let name = rest.strip_suffix(']').ok_or_else(|| format!("line {}: a table header ends with `]`", n))?.trim();
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                return Err(format!("line {}: `{}` is not a table name sigra.toml uses", n, name));
            }
            table = name.to_string();
            continue;
        }
        let eq = line.find('=').ok_or_else(|| format!("line {}: expected `key = value`", n))?;
        let key = line[..eq].trim();
        let key = key.strip_prefix('"').and_then(|k| k.strip_suffix('"')).unwrap_or(key);
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err(format!("line {}: `{}` is not a key sigra.toml uses (dotted keys are not read)", n, key));
        }
        // an array may go on over the following lines
        let mut value_text = line[eq + 1..].trim().to_string();
        if value_text.starts_with('[') {
            while !brackets_closed(&value_text) {
                if i >= lines.len() {
                    return Err(format!("line {}: the array is never closed with `]`", n));
                }
                value_text.push(' ');
                value_text.push_str(strip_comment(lines[i]).trim());
                i += 1;
            }
        }
        let (v, rest) = value(&value_text).map_err(|e| format!("line {}: {}", n, e))?;
        if !rest.trim().is_empty() {
            return Err(format!("line {}: unexpected `{}` after the value", n, rest.trim()));
        }
        if out.iter().any(|(t, k, _, _): &Entry| *t == table && k == key) {
            return Err(format!("line {}: `{}` is set twice in [{}]", n, key, table));
        }
        out.push((table.clone(), key.to_string(), v, n));
    }
    Ok(out)
}

/// The line without a `#` comment (a `#` inside a string is kept).
fn strip_comment(line: &str) -> &str {
    let (mut in_str, mut quote, mut escaped) = (false, '"', false);
    for (i, c) in line.char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' && quote == '"' {
                escaped = true;
            } else if c == quote {
                in_str = false;
            }
        } else if c == '"' || c == '\'' {
            in_str = true;
            quote = c;
        } else if c == '#' {
            return &line[..i];
        }
    }
    line
}

fn brackets_closed(s: &str) -> bool {
    let (mut depth, mut in_str, mut quote, mut escaped) = (0i32, false, '"', false);
    for c in s.chars() {
        if in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' && quote == '"' {
                escaped = true;
            } else if c == quote {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                in_str = true;
                quote = c;
            }
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
    }
    depth <= 0
}

/// A value at the start of `s`, and the text after it.
fn value(s: &str) -> Result<(Value, &str), String> {
    let s = s.trim_start();
    if let Some(rest) = s.strip_prefix('"') {
        if rest.starts_with("\"\"") {
            return Err("multi-line strings are not used in sigra.toml".into());
        }
        let mut out = String::new();
        let mut chars = rest.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => return Ok((Value::Str(out), &rest[i + 1..])),
                '\\' => match chars.next() {
                    Some((_, 'n')) => out.push('\n'),
                    Some((_, 't')) => out.push('\t'),
                    Some((_, 'r')) => out.push('\r'),
                    Some((_, '\\')) => out.push('\\'),
                    Some((_, '"')) => out.push('"'),
                    Some((j, 'u')) => {
                        let hex = rest.get(j + 1..j + 5).ok_or("`\\u` needs four hexadecimal digits")?;
                        let code = u32::from_str_radix(hex, 16).map_err(|_| "`\\u` needs four hexadecimal digits")?;
                        out.push(char::from_u32(code).ok_or("`\\u` names no character")?);
                        for _ in 0..4 {
                            chars.next();
                        }
                    }
                    _ => return Err("unknown escape in a string".into()),
                },
                c => out.push(c),
            }
        }
        return Err("the string is never closed".into());
    }
    if let Some(rest) = s.strip_prefix('\'') {
        let end = rest.find('\'').ok_or("the string is never closed")?;
        return Ok((Value::Str(rest[..end].to_string()), &rest[end + 1..]));
    }
    if let Some(mut rest) = s.strip_prefix('[') {
        let mut items = Vec::new();
        loop {
            rest = rest.trim_start();
            if let Some(r) = rest.strip_prefix(']') {
                return Ok((Value::Arr(items), r));
            }
            let (v, r) = value(rest)?;
            items.push(v);
            rest = r.trim_start();
            if let Some(r) = rest.strip_prefix(',') {
                rest = r;
            } else if !rest.starts_with(']') {
                return Err("expected `,` or `]` in the array".into());
            }
        }
    }
    if let Some(mut rest) = s.strip_prefix('{') {
        let mut pairs: Vec<(String, Value)> = Vec::new();
        loop {
            rest = rest.trim_start();
            if let Some(r) = rest.strip_prefix('}') {
                return Ok((Value::Table(pairs), r));
            }
            let eq = rest.find('=').ok_or("expected `key = value` in the inline table")?;
            let key = rest[..eq].trim();
            let key = key.strip_prefix('"').and_then(|k| k.strip_suffix('"')).unwrap_or(key);
            if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                return Err(format!("`{}` is not a key sigra.toml uses", key));
            }
            if pairs.iter().any(|(k, _)| k == key) {
                return Err(format!("`{}` is given twice in the inline table", key));
            }
            let (v, r) = value(&rest[eq + 1..])?;
            pairs.push((key.to_string(), v));
            rest = r.trim_start();
            if let Some(r) = rest.strip_prefix(',') {
                rest = r;
            } else if !rest.starts_with('}') {
                return Err("expected `,` or `}` in the inline table".into());
            }
        }
    }
    let end = s.find(|c: char| c == ',' || c == ']' || c == '}' || c.is_whitespace()).unwrap_or(s.len());
    let (word, rest) = s.split_at(end);
    match word {
        "true" => return Ok((Value::Bool(true), rest)),
        "false" => return Ok((Value::Bool(false), rest)),
        _ => {}
    }
    let digits = word.replace('_', "");
    if let Ok(v) = digits.parse::<i64>() {
        return Ok((Value::Int(v), rest));
    }
    if let Ok(v) = digits.parse::<f64>() {
        if v.is_finite() && digits.chars().any(|c| c.is_ascii_digit()) {
            return Ok((Value::Float(v), rest));
        }
    }
    if word.is_empty() {
        Err("expected a value".into())
    } else {
        Err(format!("`{}` is not a value sigra.toml reads (strings are quoted)", word))
    }
}

const KEYS: &[(&str, &[&str])] = &[
    ("package", &["name", "version", "main", "lib", "description"]),
    ("build", &["output", "link"]),
    ("run", &["allow"]),
    ("test", &["allow", "timeout"]),
];

/// Read and check `sigra.toml` at `path`.
pub fn load(path: &Path) -> Result<Project, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
    let at = |e: String| format!("{}: {}", path.display(), e);
    let entries = parse_toml(&text).map_err(at)?;
    let root = path.parent().map(|p| if p.as_os_str().is_empty() { Path::new(".") } else { p }).unwrap_or(Path::new(".")).to_path_buf();
    let mut p = Project { root: root.clone(), ..Default::default() };
    let mut main: Option<String> = None;
    let mut lib: Option<String> = None;
    for (table, key, v, line) in &entries {
        let err = |msg: String| Err(format!("{}:{}: {}", path.display(), line, msg));
        if table == "dependencies" {
            match crate::packages::Dependency::from_toml(key, v, &root) {
                Ok(d) => {
                    if p.dependencies.iter().any(|x| x.name == d.name) {
                        return err(format!("the dependency `{}` is listed twice", key));
                    }
                    p.dependencies.push(d);
                    continue;
                }
                Err(e) => return err(e),
            }
        }
        let Some((_, keys)) = KEYS.iter().find(|(t, _)| t == table) else {
            let names: Vec<&str> = KEYS.iter().map(|(t, _)| *t).chain(["dependencies"]).collect();
            let hint = suggest_name(table, names.iter().copied()).map(|s| format!("; did you mean [{}]?", s)).unwrap_or_default();
            if table.is_empty() {
                return err(format!("`{}` must be inside a table such as [package]", key));
            }
            return err(format!("unknown table [{}] (sigra.toml has {}){}", table, names.iter().map(|n| format!("[{}]", n)).collect::<Vec<_>>().join(", "), hint));
        };
        if !keys.contains(&key.as_str()) {
            let hint = suggest_name(key, keys.iter().copied()).map(|s| format!("; did you mean `{}`?", s)).unwrap_or_default();
            return err(format!("unknown key `{}` in [{}] (it has {}){}", key, table, keys.join(", "), hint));
        }
        let string = |v: &Value| match v {
            Value::Str(s) => Ok(s.clone()),
            other => Err(format!("`{}` in [{}] is a string, not {}", key, table, other.kind())),
        };
        let strings = |v: &Value| match v {
            Value::Arr(items) => items.iter().map(string).collect::<Result<Vec<String>, String>>().map_err(|_| format!("`{}` in [{}] is an array of strings", key, table)),
            other => Err(format!("`{}` in [{}] is an array of strings, not {}", key, table, other.kind())),
        };
        let r: Result<(), String> = match (table.as_str(), key.as_str()) {
            ("package", "name") => string(v).map(|s| p.name = s),
            ("package", "version") => string(v).map(|s| p.version = s),
            ("package", "main") => string(v).map(|s| main = Some(s)),
            ("package", "lib") => string(v).map(|s| lib = Some(s)),
            ("package", "description") => string(v).map(|_| ()),
            ("build", "output") => string(v).map(|s| p.output = Some(root.join(s))),
            ("build", "link") => strings(v).map(|xs| p.link = xs.into_iter().map(|a| link_arg(&root, &a)).collect()),
            ("run", "allow") | ("test", "allow") => strings(v).and_then(|xs| {
                for e in &xs {
                    if !KNOWN_EFFECTS.contains(&e.as_str()) {
                        return Err(format!("unknown effect `{}` (the effects: {})", e, KNOWN_EFFECTS.join(", ")));
                    }
                }
                if table == "run" {
                    p.run_allow = xs;
                } else {
                    p.test_allow = xs;
                }
                Ok(())
            }),
            ("test", "timeout") => match v {
                Value::Int(n) if *n > 0 => Ok(p.test_timeout = Some(*n as f64)),
                Value::Float(x) if *x > 0.0 => Ok(p.test_timeout = Some(*x)),
                _ => Err("`timeout` in [test] is a positive number of seconds".into()),
            },
            _ => Ok(()),
        };
        if let Err(e) = r {
            return err(e);
        }
    }
    if p.name.is_empty() {
        return Err(format!("{}: [package] needs a `name`", path.display()));
    }
    p.main = match main {
        Some(m) => root.join(m),
        None if root.join("src/main.sg").exists() => root.join("src/main.sg"),
        None => root.join("main.sg"),
    };
    p.lib = match lib {
        Some(l) => Some(root.join(l)),
        None => ["src/lib.sg", "lib.sg"].iter().map(|f| root.join(f)).find(|f| f.is_file()),
    };
    Ok(p)
}

/// A linker argument from the project file: a path (not an option) is relative to the project.
fn link_arg(root: &Path, a: &str) -> String {
    if a.starts_with('-') || Path::new(a).is_absolute() {
        a.to_string()
    } else {
        root.join(a).display().to_string()
    }
}

/// The nearest `sigra.toml` in `start` or a directory above it.
pub fn find(start: &Path) -> Option<PathBuf> {
    let start = std::fs::canonicalize(start).ok()?;
    let mut dir = if start.is_dir() { start } else { start.parent()?.to_path_buf() };
    loop {
        let f = dir.join(FILE);
        if f.is_file() {
            return Some(f);
        }
        dir = dir.parent()?.to_path_buf();
    }
}

/// Create a new project in `dir`: `sigra.toml`, `src/main.sg` and a `.gitignore`.
pub fn create(dir: &Path) -> Result<Vec<PathBuf>, String> {
    create_with_template(dir, "cli")
}

pub fn create_with_template(dir: &Path, template: &str) -> Result<Vec<PathBuf>, String> {
    let name = dir.file_name().and_then(|n| n.to_str()).ok_or_else(|| format!("`{}` has no name to give the project", dir.display()))?;
    if !name.chars().next().map_or(false, |c| c.is_ascii_alphabetic()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!("`{}` is not a project name: use letters, digits, `_` and `-`, starting with a letter", name));
    }
    if dir.join(FILE).exists() {
        return Err(format!("{} already has a {}", dir.display(), FILE));
    }
    let (allow, main_file, main_src) = match template {
        "cli" => (
            "[]",
            "src/main.sg",
            "fn greeting(name: String) -> String {\n    f\"Hello, {name}!\"\n}\n\nfn main() uses console {\n    println(greeting(\"Sigra\"))\n}\n\ntest \"a greeting names the person\" {\n    assert(greeting(\"Ada\") == \"Hello, Ada!\")\n}\n".to_string(),
        ),
        "web" => (
            "[\"net\"]",
            "src/main.sg",
            format!(
                "import std.ui\nimport std.http\n\nfn build_page() -> ui.AppPage {{\n    ui.page(\"{name}\", [\n        ui.nav(\"{name}\", [\"Overview\", \"Tokens\", \"API\"]),\n        ui.hero(\n            \"{name} — Adaptive Native App\",\n            \"Built in Lina Sigra. Adapts across watch, mobile, tablet, desktop and wide screens.\",\n            \"Inspect Tokens\",\n        ),\n        ui.grid([\n            ui.metric(\"Binary Size\", \"~24 KiB\", \"zero runtime bloat\"),\n            ui.metric(\"Memory\", \"Zero GC\", \"valgrind clean\"),\n            ui.metric(\"Touch Target\", \"48 px\", \"WCAG AA verified\"),\n        ]),\n    ])\n}}\n\nfn route(req: http.Request) -> http.Response {{\n    let theme = ui.theme_studio()\n    if req.path == \"/tokens.json\" {{\n        return http.ok_json(ui.export_design_tokens(theme))\n    }}\n    if req.path == \"/health\" {{\n        return http.ok_json(\"{{\\\"status\\\":\\\"ok\\\"}}\")\n    }}\n    http.ok_html(ui.render_html(build_page(), theme))\n}}\n\nfn main() uses console, net {{\n    println(\"Serving {name} on http://127.0.0.1:8080\")\n    match http.serve(\"127.0.0.1\", 8080, 0, route) {{\n        Ok(_) => {{}}\n        Err(e) => eprintln(f\"server error: {{e}}\")\n    }}\n}}\n\ntest \"adaptive layout enforces mobile touch targets and WCAG AA\" {{\n    let theme = ui.theme_studio()\n    let mob = ui.adapt_layout(ui.viewport_mobile(), theme)\n    let desk = ui.adapt_layout(ui.viewport_desktop(), theme)\n    assert(mob.columns == 1)\n    assert(mob.min_touch_px >= 48)\n    assert(mob.contrast_ok)\n    assert(desk.columns == 3)\n    let html = ui.render_html(build_page(), theme)\n    assert(html.contains(\"<!doctype html>\"))\n}}\n",
                name = name
            ),
        ),
        "api" => (
            "[\"net\"]",
            "src/main.sg",
            format!(
                "import std.http\nimport std.json\nimport std.crypto\n\nfn handle(req: http.Request) -> http.Response {{\n    if req.path == \"/health\" {{\n        return http.ok_json(\"{{\\\"service\\\":\\\"{name}\\\",\\\"ok\\\":true}}\")\n    }}\n    if req.path == \"/hash\" {{\n        let digest = crypto.sha256(req.query)\n        var m: Map<String, json.Json> = Map.new()\n        m[\"input\"] = json.str(req.query.clone())\n        m[\"sha256\"] = json.str(digest)\n        return http.ok_json(json.object(m).stringify())\n    }}\n    http.not_found(f\"unknown route: {{req.path}}\")\n}}\n\nfn main() uses console, net {{\n    println(\"{name} API listening on http://127.0.0.1:8081\")\n    match http.serve(\"127.0.0.1\", 8081, 0, handle) {{\n        Ok(_) => {{}}\n        Err(e) => eprintln(f\"api error: {{e}}\")\n    }}\n}}\n\ntest \"health endpoint returns valid json\" {{\n    let req = http.parse_request(\"GET /health HTTP/1.1\\r\\nHost: localhost\\r\\n\\r\\n\").unwrap()\n    let res = handle(req)\n    assert(res.status == 200)\n    let doc = json.parse(res.body).unwrap()\n    assert(doc.get_bool(\"ok\") == Some(true))\n}}\n",
                name = name
            ),
        ),
        "lib" => (
            "[]",
            "src/lib.sg",
            format!(
                "// {name} library module\npub fn add(a: Int, b: Int) -> Int {{\n    a + b\n}}\n\ntest \"add sums integers\" {{\n    assert(add(2, 3) == 5)\n}}\n",
                name = name
            ),
        ),
        "spatial" => (
            "[]",
            "src/main.sg",
            format!(
                "import std.math\nimport std.json\n\nfn scene_summary() -> String {{\n    let origin = math.vec3(0.0, 1.5, 4.0)\n    let dir = math.vec3(0.0, -0.3, -1.0).normalize()\n    var m: Map<String, json.Json> = Map.new()\n    m[\"project\"] = json.str(\"{name}\")\n    m[\"cam_z\"] = json.float(origin.z)\n    m[\"dir_len\"] = json.float(dir.length())\n    json.object(m).pretty()\n}}\n\nfn main() uses console {{\n    println(scene_summary())\n}}\n\ntest \"camera direction is normalized\" {{\n    let d = math.vec3(3.0, 4.0, 0.0).normalize()\n    assert(math.approx_eq(d.length(), 1.0, 1e-9))\n}}\n",
                name = name
            ),
        ),
        other => {
            return Err(format!("unknown template `{}` (expected cli, web, api, lib, or spatial)", other));
        }
    };
    std::fs::create_dir_all(dir.join("src")).map_err(|e| format!("cannot create {}: {}", dir.display(), e))?;
    let files = [
        (
            dir.join(FILE),
            format!(
                "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nmain = \"{}\"\n\n[build]\noutput = \"build/{}\"\n\n[run]\nallow = {}\n",
                name, main_file, name, allow
            ),
        ),
        (dir.join(main_file), main_src),
        (dir.join(".gitignore"), "/build/\n/.sigra/\n".to_string()),
    ];
    let mut made = Vec::new();
    for (path, text) in files {
        if path.exists() {
            continue;
        }
        std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {}", path.display(), e))?;
        made.push(path);
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_toml_a_project_uses() {
        let t = "# a project\n[package]\nname = \"ledger\" # inline comment\nversion = '0.1.0'\n\n[build]\nlink = [\n  \"a.o\",  # first\n  \"-lm\",\n]\n[test]\ntimeout = 2.5\nallow = []\n";
        let e = parse_toml(t).unwrap();
        assert_eq!(e[0], ("package".into(), "name".into(), Value::Str("ledger".into()), 3));
        assert_eq!(e[1].2, Value::Str("0.1.0".into()));
        assert_eq!(e[2].2, Value::Arr(vec![Value::Str("a.o".into()), Value::Str("-lm".into())]));
        assert_eq!(e[3].2, Value::Float(2.5));
        assert_eq!(e[4].2, Value::Arr(vec![]));
    }

    #[test]
    fn rejects_what_it_does_not_read() {
        assert!(parse_toml("[package]\nname = ledger\n").unwrap_err().contains("strings are quoted"));
        assert!(parse_toml("[package]\nname = \"a\"\nname = \"b\"\n").unwrap_err().contains("set twice"));
        assert!(parse_toml("[package]\na.b = 1\n").unwrap_err().contains("dotted"));
        assert!(parse_toml("[[bin]]\n").unwrap_err().contains("arrays of tables"));
        assert!(parse_toml("[build]\nlink = [\"a\"\n").unwrap_err().contains("never closed"));
    }
}
