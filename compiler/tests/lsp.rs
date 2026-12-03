// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra lsp`, driven the way an editor drives it: framed JSON-RPC over a pipe.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use sigra::json::Json;
use sigra::lsp::path_to_uri;

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: i64,
    /// Notifications received while waiting for responses.
    notes: Vec<Json>,
}

impl Client {
    fn start(dir: &Path, lang: Option<&str>) -> Client {
        let mut c = Command::new(env!("CARGO_BIN_EXE_sigra"));
        c.arg("lsp").current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).env_remove("SIGRA_LANG");
        if let Some(l) = lang {
            c.env("SIGRA_LANG", l);
        }
        let mut child = c.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Client { child, stdin, stdout, next: 1, notes: Vec::new() }
    }

    fn write(&mut self, msg: &str) {
        write!(self.stdin, "Content-Length: {}\r\n\r\n{}", msg.len(), msg).unwrap();
        self.stdin.flush().unwrap();
    }

    fn read(&mut self) -> Json {
        let mut len = 0;
        loop {
            let mut line = String::new();
            assert!(self.stdout.read_line(&mut line).unwrap() > 0, "the server closed its output");
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(v) = line.strip_prefix("Content-Length: ") {
                len = v.parse().unwrap();
            }
        }
        let mut buf = vec![0; len];
        self.stdout.read_exact(&mut buf).unwrap();
        Json::parse(&String::from_utf8(buf).unwrap()).unwrap()
    }

    fn request(&mut self, method: &str, params: &str) -> Json {
        let id = self.next;
        self.next += 1;
        self.write(&format!(r#"{{"jsonrpc":"2.0","id":{},"method":"{}","params":{}}}"#, id, method, params));
        loop {
            let m = self.read();
            if m.get("id").and_then(|i| i.as_i64()) == Some(id) {
                return m;
            }
            self.notes.push(m);
        }
    }

    fn notify(&mut self, method: &str, params: &str) {
        self.write(&format!(r#"{{"jsonrpc":"2.0","method":"{}","params":{}}}"#, method, params));
    }

    /// The next diagnostics published for `uri`.
    fn diagnostics(&mut self, uri: &str) -> Vec<Json> {
        loop {
            let m = if let Some(i) = self.notes.iter().position(|n| n.get("params").and_then(|p| p.get("uri")).and_then(|u| u.as_str()) == Some(uri)) {
                self.notes.remove(i)
            } else {
                self.read()
            };
            if m.get("method").and_then(|x| x.as_str()) == Some("textDocument/publishDiagnostics") && m.get("params").unwrap().get("uri").unwrap().as_str() == Some(uri) {
                return m.get("params").unwrap().get("diagnostics").unwrap().as_array().unwrap().to_vec();
            }
            self.notes.push(m);
        }
    }

    fn finish(mut self) -> i32 {
        let r = self.request("shutdown", "null");
        assert!(r.get("error").is_none());
        self.notify("exit", "null");
        self.child.wait().unwrap().code().unwrap_or(-1)
    }
}

fn s(j: &Json) -> String {
    sigra::diag::json_string(j.as_str().unwrap())
}

fn esc(text: &str) -> String {
    sigra::diag::json_string(text)
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sigra-lsp-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const LEDGER: &str = "pub struct Account {\n    pub owner: String,\n    pub balance: Int,\n}\n\nimpl Account {\n    pub fn deposit(mut self, amount: Int) {\n        self.balance += amount\n    }\n}\n\npub fn total(xs: List<Int>) -> Int {\n    var t = 0\n    for x in xs {\n        t += x\n    }\n    t\n}\n";

const MAIN: &str = "import ledger\n\nfn main() uses console {\n    var acc = ledger.Account { owner: \"ana\", balance: 0 }\n    acc.deposit(5)\n    let name = acc.owner\n    let again = acc.owner\n    println(ledger.total([1, 2, acc.balance]))\n    println(name)\n}\n";

fn pos(line: usize, character: usize) -> String {
    format!(r#"{{"line":{},"character":{}}}"#, line, character)
}

#[test]
fn an_editor_session() {
    let dir = scratch("session");
    std::fs::write(dir.join("ledger.sg"), LEDGER).unwrap();
    let main = dir.join("main.sg");
    std::fs::write(&main, "fn main() {}\n").unwrap();
    let uri = path_to_uri(&main);
    let ledger_uri = path_to_uri(&dir.join("ledger.sg"));
    let mut c = Client::start(&dir, None);

    // a client may send numbers with fractions; the server reads them anyway
    let init = c.request("initialize", r#"{"processId":null,"rootUri":null,"capabilities":{},"x":1.5}"#);
    let caps = init.get("result").unwrap().get("capabilities").unwrap();
    for k in ["hoverProvider", "definitionProvider", "documentSymbolProvider", "documentFormattingProvider"] {
        assert_eq!(caps.get(k).and_then(|v| v.as_bool()), Some(true), "{}", k);
    }
    c.notify("initialized", "{}");

    // the unsaved text is analysed, not the file on disk: `acc.owner` is moved twice
    c.notify("textDocument/didOpen", &format!(r#"{{"textDocument":{{"uri":{},"languageId":"sigra","version":1,"text":{}}}}}"#, esc(&uri), esc(MAIN)));
    let d = c.diagnostics(&uri);
    assert_eq!(d.len(), 1, "{:?}", d);
    assert_eq!(d[0].get("code").unwrap().as_str(), Some("E0501"));
    assert_eq!(d[0].get("severity").unwrap().as_i64(), Some(1));
    let start = d[0].get("range").unwrap().get("start").unwrap();
    assert_eq!((start.get("line").unwrap().as_i64(), start.get("character").unwrap().as_i64()), (Some(6), Some(16)));
    let msg = d[0].get("message").unwrap().as_str().unwrap();
    assert!(msg.starts_with("use of partially moved value") || msg.starts_with("use of moved value"), "{}", msg);
    assert!(msg.contains("\nused here after the move"), "{}", msg);
    assert!(d[0].get("relatedInformation").is_some());
    // the imported module is clean
    assert!(c.diagnostics(&ledger_uri).is_empty());

    // fixing the text clears the error
    let fixed = MAIN.replace("    let again = acc.owner\n", "");
    c.notify("textDocument/didChange", &format!(r#"{{"textDocument":{{"uri":{},"version":2}},"contentChanges":[{{"text":{}}}]}}"#, esc(&uri), esc(&fixed)));
    assert!(c.diagnostics(&uri).is_empty());

    // hover on a call into the other module, and on a method
    let h = c.request("textDocument/hover", &format!(r#"{{"textDocument":{{"uri":{}}},"position":{}}}"#, esc(&uri), pos(6, 21)));
    let text = h.get("result").unwrap().get("contents").unwrap().get("value").unwrap().as_str().unwrap().to_string();
    assert!(text.contains("fn total(xs: List<Int>) -> Int"), "{}", text);
    let h = c.request("textDocument/hover", &format!(r#"{{"textDocument":{{"uri":{}}},"position":{}}}"#, esc(&uri), pos(4, 9)));
    let text = h.get("result").unwrap().get("contents").unwrap().get("value").unwrap().as_str().unwrap().to_string();
    assert!(text.contains("fn deposit(mut self, amount: Int)"), "{}", text);
    // hover over nothing
    let h = c.request("textDocument/hover", &format!(r#"{{"textDocument":{{"uri":{}}},"position":{}}}"#, esc(&uri), pos(1, 0)));
    assert!(matches!(h.get("result"), Some(Json::Null)));

    // go to definition lands in ledger.sg, on the function's name
    let def = c.request("textDocument/definition", &format!(r#"{{"textDocument":{{"uri":{}}},"position":{}}}"#, esc(&uri), pos(6, 21)));
    let locs = def.get("result").unwrap().as_array().unwrap();
    assert_eq!(locs.len(), 1);
    assert_eq!(s(locs[0].get("uri").unwrap()), esc(&ledger_uri));
    let start = locs[0].get("range").unwrap().get("start").unwrap();
    assert_eq!((start.get("line").unwrap().as_i64(), start.get("character").unwrap().as_i64()), (Some(11), Some(7)));

    // the outline of a file
    let syms = c.request("textDocument/documentSymbol", &format!(r#"{{"textDocument":{{"uri":{}}}}}"#, esc(&ledger_uri)));
    let names: Vec<String> = syms.get("result").unwrap().as_array().unwrap().iter().map(|x| x.get("name").unwrap().as_str().unwrap().to_string()).collect();
    assert_eq!(names, ["Account", "owner", "balance", "deposit", "total"]);

    // completion after `.` offers members; elsewhere items and keywords
    let comp = c.request("textDocument/completion", &format!(r#"{{"textDocument":{{"uri":{}}},"position":{}}}"#, esc(&uri), pos(4, 8)));
    let labels: Vec<String> = comp.get("result").unwrap().get("items").unwrap().as_array().unwrap().iter().map(|x| x.get("label").unwrap().as_str().unwrap().to_string()).collect();
    assert!(labels.contains(&"deposit".to_string()) && labels.contains(&"owner".to_string()), "{:?}", labels);
    assert!(!labels.contains(&"while".to_string()));
    let comp = c.request("textDocument/completion", &format!(r#"{{"textDocument":{{"uri":{}}},"position":{}}}"#, esc(&uri), pos(5, 4)));
    let labels: Vec<String> = comp.get("result").unwrap().get("items").unwrap().as_array().unwrap().iter().map(|x| x.get("label").unwrap().as_str().unwrap().to_string()).collect();
    assert!(labels.contains(&"total".to_string()) && labels.contains(&"while".to_string()) && labels.contains(&"println".to_string()), "{:?}", labels);

    // formatting returns one edit with `sigra fmt`'s text
    let messy = "fn main()   uses console {\n  println( 1 )\n}\n";
    c.notify("textDocument/didChange", &format!(r#"{{"textDocument":{{"uri":{},"version":3}},"contentChanges":[{{"text":{}}}]}}"#, esc(&uri), esc(messy)));
    let _ = c.diagnostics(&uri);
    let f = c.request("textDocument/formatting", &format!(r#"{{"textDocument":{{"uri":{}}},"options":{{"tabSize":4,"insertSpaces":true}}}}"#, esc(&uri)));
    let edits = f.get("result").unwrap().as_array().unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].get("newText").unwrap().as_str(), Some(sigra::fmt::format(messy).unwrap().as_str()));

    // an unsaved error in the imported module shows up in that module
    c.notes.clear();
    c.notify("textDocument/didOpen", &format!(r#"{{"textDocument":{{"uri":{},"languageId":"sigra","version":1,"text":{}}}}}"#, esc(&ledger_uri), esc(&LEDGER.replace("t += x", "t += \"x\""))));
    let d = c.diagnostics(&ledger_uri);
    assert_eq!(d.len(), 1, "{:?}", d);
    assert_eq!(d[0].get("code").unwrap().as_str(), Some("E0401"));

    // requests the server does not know get an error, and the server keeps going
    let r = c.request("textDocument/rename", "{}");
    assert_eq!(r.get("error").unwrap().get("code").unwrap().as_i64(), Some(-32601));

    assert_eq!(c.finish(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn diagnostics_follow_sigra_lang() {
    let dir = scratch("es");
    let main = dir.join("main.sg");
    let text = "fn main() uses console {\n    let x: Int = \"uno\"\n    println(x)\n}\n";
    std::fs::write(&main, text).unwrap();
    let uri = path_to_uri(&main);
    let mut c = Client::start(&dir, Some("es"));
    c.request("initialize", r#"{"capabilities":{}}"#);
    c.notify("textDocument/didOpen", &format!(r#"{{"textDocument":{{"uri":{},"languageId":"sigra","version":1,"text":{}}}}}"#, esc(&uri), esc(text)));
    let d = c.diagnostics(&uri);
    assert_eq!(d[0].get("code").unwrap().as_str(), Some("E0401"));
    let msg = d[0].get("message").unwrap().as_str().unwrap();
    assert!(msg.starts_with("tipos incompatibles: se esperaba `Int`, pero se encontró `String`"), "{}", msg);
    assert_eq!(c.finish(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn exit_without_shutdown_is_an_error_and_bad_input_is_survived() {
    let dir = scratch("exit");
    let mut c = Client::start(&dir, None);
    c.write("{not json");
    let r = c.read();
    assert_eq!(r.get("error").unwrap().get("code").unwrap().as_i64(), Some(-32700));
    let r = c.request("textDocument/hover", r#"{"textDocument":{"uri":"untitled:1"},"position":{"line":0,"character":0}}"#);
    assert_eq!(r.get("error").unwrap().get("code").unwrap().as_i64(), Some(-32602));
    c.notify("exit", "null");
    assert_eq!(c.child.wait().unwrap().code(), Some(1));
    let _ = std::fs::remove_dir_all(&dir);
}
