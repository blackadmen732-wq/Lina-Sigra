// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Localized diagnostics: every diagnostic the conformance suite produces has a Spanish
//! translation, and the terminal output and `sigra explain` follow `SIGRA_LANG`.

use std::path::{Path, PathBuf};
use std::process::Command;

use sigra::diag::{render_in, Diags};
use sigra::locale::{fully_translated, Lang};
use sigra::semantic::collect::FsLoader;

fn suites() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/conformance");
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().map_or(false, |x| x == "sgt")).collect();
    v.sort();
    v
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sigra-locale-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn every_diagnostic_of_the_conformance_suite_is_translated() {
    let root = scratch("suite");
    let mut checked = 0;
    let mut missing = Vec::new();
    for suite in suites() {
        for (i, case) in sigra::conformance::parse_suite(&suite).unwrap().into_iter().enumerate() {
            if case.errors.is_empty() {
                continue;
            }
            let dir = root.join(format!("{}-{}", suite.file_stem().unwrap().to_string_lossy(), i));
            std::fs::create_dir_all(&dir).unwrap();
            let main = dir.join("main.sg");
            std::fs::write(&main, &case.source).unwrap();
            for (name, text) in &case.extra_files {
                let p = dir.join(name);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(&p, text).unwrap();
            }
            let mut diags = Diags::default();
            let Ok(prog) = sigra::semantic::analyze(&main, &mut FsLoader, &mut diags) else { continue };
            for d in &diags.list {
                checked += 1;
                if let Err(e) = fully_translated(d, Lang::Es) {
                    missing.push(format!("{} ({}): {}", case.name, case.file, e));
                }
                // rendering never fails, and keeps the code
                let text = render_in(&prog.sources, d, Lang::Es);
                assert!(text.contains(&format!("[{}]", d.code)), "{}", text);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(checked > 200, "only {} diagnostics checked", checked);
    missing.sort();
    missing.dedup();
    assert!(missing.is_empty(), "{} texts have no Spanish translation:\n{}", missing.len(), missing.join("\n"));
}

fn sigra(args: &[&str], dir: &Path, lang: Option<&str>) -> (i32, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_sigra"));
    c.args(args).current_dir(dir).env_remove("SIGRA_LANG");
    if let Some(l) = lang {
        c.env("SIGRA_LANG", l);
    }
    let out = c.output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into(), String::from_utf8_lossy(&out.stderr).into())
}

#[test]
fn the_terminal_output_follows_sigra_lang_and_json_stays_english() {
    let dir = scratch("cli");
    std::fs::write(dir.join("main.sg"), "fn main() uses console {\n    let s = \"risk\"\n    let t = s\n    println(s)\n    println(t)\n}\n").unwrap();
    let (code, _, en) = sigra(&["check", "main.sg"], &dir, None);
    assert_eq!(code, 1);
    assert!(en.contains("error[E0501]: use of moved value `s`"), "{}", en);
    assert!(en.contains("= help: if you need it in both places"), "{}", en);
    assert!(en.contains("sigra: 1 error found"), "{}", en);

    let (code, _, es) = sigra(&["check", "main.sg"], &dir, Some("es"));
    assert_eq!(code, 1);
    assert!(es.contains("error[E0501]: uso de un valor movido: `s`"), "{}", es);
    assert!(es.contains("^ `s` se movió antes de este uso"), "{}", es);
    assert!(es.contains("- valor movido aquí"), "{}", es);
    assert!(es.contains("= nota: `s` tiene el tipo `String`, que se mueve, no se copia"), "{}", es);
    assert!(es.contains("= ayuda: si lo necesitas en los dos sitios, clónalo donde se mueve: `s.clone()`"), "{}", es);
    assert!(es.contains("sigra: 1 error encontrado"), "{}", es);
    assert!(es.contains("--> main.sg:4:"), "{}", es);

    let (_, json, _) = sigra(&["check", "--json", "main.sg"], &dir, Some("es"));
    assert!(json.contains("use of moved value"), "{}", json);
    assert!(!json.contains("valor movido"), "{}", json);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sigra_explain_speaks_spanish() {
    let dir = std::env::temp_dir();
    let (code, out, _) = sigra(&["explain", "E0501", "--lang", "es"], &dir, None);
    assert_eq!(code, 0);
    assert!(out.starts_with("E0501: uso de un valor movido\n\nEl valor se movió"), "{}", out);
    let (_, out, _) = sigra(&["explain", "E0501"], &dir, Some("es_ES.UTF-8"));
    assert!(out.starts_with("E0501: uso de un valor movido"), "{}", out);
    let (_, out, _) = sigra(&["explain", "--lang=en", "E0501"], &dir, Some("es"));
    assert!(out.starts_with("E0501: use of moved value"), "{}", out);
    let (_, out, _) = sigra(&["explain", "--list", "--lang", "es"], &dir, None);
    assert!(out.contains("E0408  `match` no exhaustivo"), "{}", out);
    assert_eq!(out.lines().count(), sigra::codes::CODES.len());
    let (code, _, err) = sigra(&["explain", "E0501", "--lang", "fr"], &dir, None);
    assert_eq!(code, 2);
    assert!(err.contains("unknown language `fr`"), "{}", err);
}
