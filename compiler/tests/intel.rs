// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Sigra Code Intelligence, end to end: `sigra symbols`, `graph`, `impact` and `index` on a
//! small multi-module project. Every JSON output is parsed by a strict parser, so malformed
//! JSON fails the test, and the assertions read the parsed structure.

use std::path::{Path, PathBuf};
use std::process::Command;

// ----- a strict JSON parser, for checking the output ------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum V {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<V>),
    Obj(Vec<(String, V)>),
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) -> Result<(), String> {
        self.ws();
        if self.s.get(self.i) == Some(&c) {
            self.i += 1;
            Ok(())
        } else {
            Err(format!("expected `{}` at byte {}", c as char, self.i))
        }
    }

    fn lit(&mut self, word: &str, v: V) -> Result<V, String> {
        if self.s[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            Ok(v)
        } else {
            Err(format!("bad literal at byte {}", self.i))
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.eat(b'"')?;
        let mut out = String::new();
        loop {
            let c = *self.s.get(self.i).ok_or("unterminated string")?;
            self.i += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let e = *self.s.get(self.i).ok_or("bad escape")?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'u' => {
                            let hex = std::str::from_utf8(&self.s[self.i..self.i + 4]).map_err(|e| e.to_string())?;
                            let n = u32::from_str_radix(hex, 16).map_err(|e| e.to_string())?;
                            out.push(char::from_u32(n).ok_or("bad \\u escape")?);
                            self.i += 4;
                        }
                        _ => return Err(format!("bad escape at byte {}", self.i)),
                    }
                }
                c if c < 0x20 => return Err(format!("raw control character in string at byte {}", self.i)),
                _ => {
                    // copy one UTF-8 sequence
                    let start = self.i - 1;
                    let mut end = self.i;
                    while end < self.s.len() && (self.s[end] & 0xC0) == 0x80 {
                        end += 1;
                    }
                    out.push_str(std::str::from_utf8(&self.s[start..end]).map_err(|e| e.to_string())?);
                    self.i = end;
                }
            }
        }
    }

    fn value(&mut self) -> Result<V, String> {
        self.ws();
        match self.s.get(self.i).copied() {
            Some(b'{') => {
                self.i += 1;
                let mut pairs = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(V::Obj(pairs));
                }
                loop {
                    let k = self.string()?;
                    self.eat(b':')?;
                    let v = self.value()?;
                    if pairs.iter().any(|(x, _): &(String, V)| *x == k) {
                        return Err(format!("duplicate key `{}`", k));
                    }
                    pairs.push((k, v));
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(V::Obj(pairs));
                        }
                        _ => return Err(format!("expected `,` or `}}` at byte {}", self.i)),
                    }
                    self.ws();
                }
            }
            Some(b'[') => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(V::Arr(items));
                }
                loop {
                    items.push(self.value()?);
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(V::Arr(items));
                        }
                        _ => return Err(format!("expected `,` or `]` at byte {}", self.i)),
                    }
                }
            }
            Some(b'"') => Ok(V::Str(self.string()?)),
            Some(b't') => self.lit("true", V::Bool(true)),
            Some(b'f') => self.lit("false", V::Bool(false)),
            Some(b'n') => self.lit("null", V::Null),
            Some(c) if c == b'-' || c.is_ascii_digit() => {
                let start = self.i;
                self.i += 1;
                while self.i < self.s.len() && matches!(self.s[self.i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                    self.i += 1;
                }
                let text = std::str::from_utf8(&self.s[start..self.i]).unwrap();
                text.parse::<f64>().map(V::Num).map_err(|_| format!("bad number `{}`", text))
            }
            _ => Err(format!("unexpected input at byte {}", self.i)),
        }
    }
}

fn parse(text: &str) -> V {
    let mut p = Parser { s: text.as_bytes(), i: 0 };
    let v = p.value().unwrap_or_else(|e| panic!("invalid JSON: {}\n{}", e, text));
    p.ws();
    assert_eq!(p.i, text.len(), "trailing text after JSON:\n{}", text);
    v
}

fn get<'v>(v: &'v V, key: &str) -> &'v V {
    match v {
        V::Obj(pairs) => &pairs.iter().find(|(k, _)| k == key).unwrap_or_else(|| panic!("no key `{}` in {:?}", key, v)).1,
        _ => panic!("not an object: {:?}", v),
    }
}

fn arr(v: &V) -> &Vec<V> {
    match v {
        V::Arr(a) => a,
        _ => panic!("not an array: {:?}", v),
    }
}

fn s(v: &V) -> &str {
    match v {
        V::Str(x) => x,
        _ => panic!("not a string: {:?}", v),
    }
}

fn num(v: &V) -> f64 {
    match v {
        V::Num(n) => *n,
        _ => panic!("not a number: {:?}", v),
    }
}

fn strs(v: &V) -> Vec<String> {
    arr(v).iter().map(|x| s(x).to_string()).collect()
}

/// The element of a list whose `key` is `value`.
fn find<'v>(list: &'v V, key: &str, value: &str) -> &'v V {
    arr(list).iter().find(|x| s(get(x, key)) == value).unwrap_or_else(|| panic!("no element with {} = {:?} in {:?}", key, value, list))
}

// ----- the project ----------------------------------------------------------------------------

const APP: &str = r#"import ledger
import util.numbers

struct Account {
    owner: String,
    balance: Int,
}

enum Level {
    Low,
    High(Int),
}

const LIMIT: Int = 1000

extern "C" {
    fn labs(x: Int) -> Int
}

impl Account {
    fn new(owner: String) -> Account {
        Account { owner: owner.clone(), balance: 0 }
    }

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

fn level(a: Account) -> Level {
    if a.balance > numbers.double(LIMIT) { Level.High(a.balance) } else { Level.Low }
}

fn unused_helper() -> Int {
    labs(-4)
}

fn main() uses console {
    var account = Account.new("fox")
    var book = ledger.Book.new()
    for amount in [30, 90] {
        match account.withdraw(amount) {
            Ok(left) => book.record(amount, left)
            Err(e) => println(f"refused: {e}")
        }
    }
    println(level(account))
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

const NUMBERS: &str = r#"pub fn double(x: Int) -> Int {
    x * 2
}
"#;

struct Project {
    dir: PathBuf,
}

impl Project {
    fn new(name: &str) -> Project {
        let dir = std::env::temp_dir().join(format!("sigra-intel-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("util")).unwrap();
        std::fs::write(dir.join("app.sg"), APP).unwrap();
        std::fs::write(dir.join("ledger.sg"), LEDGER).unwrap();
        std::fs::write(dir.join("util/numbers.sg"), NUMBERS).unwrap();
        Project { dir }
    }

    /// Run `sigra ARGS` in the project directory: (exit status, stdout, stderr).
    fn sigra(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).current_dir(&self.dir).output().expect("run sigra");
        (out.status.code().unwrap_or(-1), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }

    fn json(&self, args: &[&str]) -> V {
        let (code, out, err) = self.sigra(args);
        assert_eq!(code, 0, "sigra {:?} failed:\n{}", args, err);
        parse(&out)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn line_of(text: &str, needle: &str) -> f64 {
    (text.lines().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("`{}` not in source", needle)) + 1) as f64
}

// ----- tests ----------------------------------------------------------------------------------

#[test]
fn symbols_list_every_definition_with_its_location() {
    let p = Project::new("symbols");
    let v = p.json(&["symbols", "--json", "app.sg"]);
    assert_eq!(num(get(&v, "version")), 1.0);
    assert_eq!(get(&v, "complete"), &V::Bool(true));
    let syms = get(&v, "symbols");
    let kind = |name: &str| s(get(find(syms, "name", name), "kind")).to_string();
    assert_eq!(kind("app"), "module");
    assert_eq!(kind("ledger"), "module");
    assert_eq!(kind("numbers"), "module");
    assert_eq!(kind("Account"), "struct");
    assert_eq!(kind("Account.balance"), "field");
    assert_eq!(kind("Level"), "enum");
    assert_eq!(kind("Level.High"), "variant");
    assert_eq!(kind("LIMIT"), "constant");
    assert_eq!(kind("labs"), "foreign function");
    assert_eq!(kind("Account.new"), "associated function");
    assert_eq!(kind("Account.withdraw"), "method");
    assert_eq!(kind("main"), "function");
    assert_eq!(kind("ledger.Book.record"), "method");
    assert_eq!(kind("ledger.Entry.amount"), "field");
    assert_eq!(kind("numbers.double"), "function");

    let withdraw = find(syms, "name", "Account.withdraw");
    assert_eq!(s(get(withdraw, "signature")), "fn withdraw(mut self, amount: Int) -> Result<Int, String>");
    assert_eq!(s(get(withdraw, "container")), "Account");
    assert_eq!(s(get(withdraw, "module")), "app");
    let loc = get(withdraw, "location");
    assert_eq!(s(get(loc, "file")), "app.sg");
    assert_eq!(num(get(loc, "line")), line_of(APP, "fn withdraw"));
    let lines = arr(get(withdraw, "lines"));
    assert_eq!(num(&lines[0]), line_of(APP, "fn withdraw"));
    assert_eq!(num(&lines[1]), line_of(APP, "Ok(self.balance)") + 1.0, "the extent ends at the closing brace");
    assert_eq!(strs(get(find(syms, "name", "main"), "effects")), vec!["console"]);
    assert_eq!(get(find(syms, "name", "ledger.Entry.amount"), "public"), &V::Bool(true));
    assert_eq!(s(get(get(find(syms, "name", "numbers.double"), "location"), "file")), "util/numbers.sg");

    // a query keeps the matching names, case-insensitively, in the text form too
    let q = p.json(&["symbols", "--json", "app.sg", "WITHDRAW"]);
    assert_eq!(strs(&V::Arr(arr(get(&q, "symbols")).iter().map(|x| get(x, "name").clone()).collect())), vec!["Account.withdraw"]);
    let (code, text, _) = p.sigra(&["symbols", "app.sg", "book"]);
    assert_eq!(code, 0);
    assert!(text.lines().all(|l| l.contains("ledger.Book")), "{}", text);
    assert!(text.contains("associated function  ledger.Book.new() -> Book"), "{}", text);

    // paths are relative to the entry file, however the program is named on the command line
    let abs = p.path("app.sg");
    let v2 = p.json(&["symbols", "--json", abs.to_str().unwrap()]);
    assert_eq!(v, v2);
}

#[test]
fn graph_records_calls_types_and_reachability() {
    let p = Project::new("graph");
    let v = p.json(&["graph", "--json", "app.sg"]);
    let modules = get(&v, "modules");
    assert_eq!(strs(get(find(modules, "name", "app"), "imports")), vec!["ledger", "numbers"]);
    assert_eq!(get(find(modules, "name", "app"), "entry"), &V::Bool(true));
    assert_eq!(s(get(find(modules, "name", "numbers"), "file")), "util/numbers.sg");

    let functions = get(&v, "functions");
    let main = find(functions, "name", "main");
    assert_eq!(get(main, "root"), &V::Bool(true));
    assert_eq!(strs(get(main, "effects_used")), vec!["console"]);
    assert_eq!(get(find(functions, "name", "unused_helper"), "reachable"), &V::Bool(false));
    assert_eq!(get(find(functions, "name", "ledger.Book.total"), "root"), &V::Bool(true), "public functions of imported modules are an API");
    assert_eq!(get(find(functions, "name", "level"), "root"), &V::Bool(false));

    let calls = arr(get(&v, "calls"));
    let call = |from: &str, to: &str| calls.iter().find(|c| s(get(c, "from")) == from && s(get(c, "to")) == to).cloned();
    let w = call("main", "Account.withdraw").expect("main calls withdraw");
    let site = &arr(get(&w, "sites"))[0];
    assert_eq!(s(get(site, "file")), "app.sg");
    assert_eq!(num(get(site, "line")), line_of(APP, "account.withdraw(amount)"));
    assert!(call("level", "numbers.double").is_some(), "calls across modules");
    assert!(call("unused_helper", "labs").is_some(), "calls to foreign functions");
    assert!(call("main", "println").is_none(), "built-ins are not graph nodes");
    // the calls of main are listed in source order
    let order: Vec<&str> = calls.iter().filter(|c| s(get(c, "from")) == "main").map(|c| s(get(c, "to"))).collect();
    assert_eq!(order, vec!["Account.new", "ledger.Book.new", "Account.withdraw", "ledger.Book.record", "level", "ledger.Book.total"]);

    let uses = get(&v, "type_uses");
    assert_eq!(strs(get(find(uses, "function", "level"), "types")), vec!["Account", "Level"]);
    assert_eq!(strs(get(find(get(&v, "type_contains"), "type", "ledger.Book"), "contains")), vec!["ledger.Entry"]);
    assert_eq!(get(find(get(&v, "types"), "name", "Level"), "copy"), &V::Bool(true));
    assert_eq!(get(find(get(&v, "types"), "name", "Account"), "copy"), &V::Bool(false));

    let (code, dot, _) = p.sigra(&["graph", "--dot", "app.sg"]);
    assert_eq!(code, 0);
    assert!(dot.starts_with("digraph sigra {"), "{}", dot);
    assert!(dot.contains("\"main\" -> \"Account.withdraw\";"), "{}", dot);
    assert!(dot.contains("subgraph \"cluster_ledger\""), "{}", dot);
    assert!(dot.trim_end().ends_with('}'));

    let (code, text, _) = p.sigra(&["graph", "app.sg"]);
    assert_eq!(code, 0);
    assert!(text.contains("module app (app.sg), imports ledger, numbers"), "{}", text);
    assert!(text.contains("unused_helper  [pure, never called]"), "{}", text);
}

#[test]
fn impact_follows_callers_types_and_containment() {
    let p = Project::new("impact");
    let v = p.json(&["impact", "--json", "app.sg", "numbers.double"]);
    assert_eq!(s(get(get(&v, "target"), "name")), "numbers.double");
    let callers = get(&v, "callers");
    assert_eq!(num(get(find(callers, "name", "level"), "depth")), 1.0);
    assert_eq!(num(get(find(callers, "name", "main"), "depth")), 2.0);
    assert_eq!(strs(get(&v, "entry_points")), vec!["main", "numbers.double"]);
    assert_eq!(strs(get(&v, "files")), vec!["app.sg", "util/numbers.sg"]);

    let w = p.json(&["impact", "--json", "app.sg", "withdraw"]);
    assert_eq!(strs(get(&w, "requires")), vec!["amount > 0"]);
    assert_eq!(strs(get(&w, "ensures")), vec!["self.balance >= 0"]);
    assert_eq!(strs(get(&w, "types")), vec!["Account"]);

    let e = p.json(&["impact", "--json", "app.sg", "ledger.Entry"]);
    let used_by: Vec<&str> = arr(get(&e, "used_by")).iter().map(|x| s(get(x, "name"))).collect();
    assert_eq!(used_by, vec!["ledger.Book.new", "ledger.Book.record", "ledger.Book.total"]);
    assert_eq!(s(get(&arr(get(&e, "containing_types"))[0], "name")), "ledger.Book");
    assert!(arr(get(&e, "callers")).iter().any(|x| s(get(x, "name")) == "main"));

    let f = p.json(&["impact", "--json", "app.sg", "Account.balance"]);
    assert_eq!(s(get(get(&f, "target"), "name")), "Account");
    assert!(s(get(&f, "note")).contains("is a field of `Account`"));

    let (code, _, err) = p.sigra(&["impact", "app.sg", "new"]);
    assert_eq!(code, 1);
    assert!(err.contains("ambiguous") && err.contains("Account.new") && err.contains("ledger.Book.new"), "{}", err);
    let (code, _, err) = p.sigra(&["impact", "app.sg", "withdrw"]);
    assert_eq!(code, 1);
    assert!(err.contains("no function or type named `withdrw`"), "{}", err);
}

#[test]
fn the_index_is_deterministic_and_knows_when_it_is_stale() {
    let p = Project::new("index");
    let (code, _, err) = p.sigra(&["index", "--check", "app.sg"]);
    assert_eq!(code, 1);
    assert!(err.contains("there is no index"), "{}", err);

    let (code, _, err) = p.sigra(&["index", "app.sg"]);
    assert_eq!(code, 0, "{}", err);
    let first = std::fs::read_to_string(p.path(".sigra/index.json")).unwrap();
    let v = parse(&first);
    assert_eq!(s(get(&v, "format")), "sigra-index");
    assert_eq!(s(get(&v, "entry")), "app.sg");
    let files = get(&v, "files");
    assert_eq!(num(get(find(files, "path", "util/numbers.sg"), "lines")), 3.0);
    assert!(s(get(find(files, "path", "ledger.sg"), "hash")).starts_with("fnv1a64:"));
    assert_eq!(strs(get(get(&v, "effects"), "footprint")), vec!["console"]);
    assert_eq!(strs(get(get(&v, "effects"), "trusted_foreign_functions")), Vec::<String>::new(), "labs is never reached from main");
    let warning = find(get(&v, "diagnostics"), "code", "W0801");
    assert_eq!(s(get(warning, "file")), "app.sg");
    // one record per line: every symbol can be found with grep
    assert!(first.lines().any(|l| l.contains("\"name\": \"Account.withdraw\"") && l.contains("\"kind\": \"method\"")));

    let (_, printed, _) = p.sigra(&["index", "--out", "-", "app.sg"]);
    assert_eq!(printed, first, "--out - prints exactly the index");
    p.sigra(&["index", "app.sg"]);
    assert_eq!(std::fs::read_to_string(p.path(".sigra/index.json")).unwrap(), first, "the index is deterministic");

    let (code, _, err) = p.sigra(&["index", "--check", "app.sg"]);
    assert_eq!(code, 0, "{}", err);
    assert!(err.contains("up to date"), "{}", err);

    std::fs::write(p.path("util/numbers.sg"), NUMBERS.replace("x * 2", "x + x")).unwrap();
    let (code, _, err) = p.sigra(&["index", "--check", "app.sg"]);
    assert_eq!(code, 1);
    assert!(err.contains("util/numbers.sg changed"), "{}", err);

    let (code, _, _) = p.sigra(&["index", "--out", "custom/where.json", "app.sg"]);
    assert_eq!(code, 0);
    assert!(p.path("custom/where.json").exists());
}

#[test]
fn the_tools_describe_programs_that_do_not_compile() {
    let p = Project::new("broken");
    let broken = APP.replace("fn unused_helper() -> Int {\n    labs(-4)\n}", "fn unused_helper( {\n    let =\n}").replace("println(book.total())", "let n: String = book.total()");
    std::fs::write(p.path("app.sg"), broken).unwrap();
    let (code, _, _) = p.sigra(&["check", "app.sg"]);
    assert_eq!(code, 1, "the program has errors");

    let v = p.json(&["symbols", "--json", "app.sg"]);
    assert_eq!(get(&v, "complete"), &V::Bool(false));
    let names: Vec<&str> = arr(get(&v, "symbols")).iter().map(|x| s(get(x, "name"))).collect();
    assert!(names.contains(&"Account.withdraw") && names.contains(&"ledger.Book.total"), "{:?}", names);
    assert!(!names.contains(&"unused_helper"), "an item that does not parse is left out");

    let g = p.json(&["graph", "--json", "app.sg"]);
    assert!(arr(get(&g, "calls")).iter().any(|c| s(get(c, "from")) == "main" && s(get(c, "to")) == "Account.withdraw"));

    let (_, index, _) = p.sigra(&["index", "--out", "-", "app.sg"]);
    let i = parse(&index);
    assert_eq!(get(&i, "complete"), &V::Bool(false));
    let codes: Vec<&str> = arr(get(&i, "diagnostics")).iter().map(|d| s(get(d, "code"))).collect();
    assert!(codes.contains(&"E0201"), "{:?}", codes);
    assert!(!codes.contains(&"E0401"), "errors of later stages are not reported after a syntax error: {:?}", codes);
}

#[test]
fn usage_errors_are_reported() {
    let p = Project::new("usage");
    assert_eq!(p.sigra(&["symbols"]).0, 2);
    assert_eq!(p.sigra(&["graph", "--json", "--dot", "app.sg"]).0, 2);
    assert_eq!(p.sigra(&["impact", "app.sg"]).0, 2);
    assert_eq!(p.sigra(&["index", "--bogus", "app.sg"]).0, 2);
    assert_eq!(p.sigra(&["symbols", "missing.sg"]).0, 2);
    let _ = Path::new("");
}
