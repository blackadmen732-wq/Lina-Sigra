// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The VS Code extension in `integrations/vscode`: its JSON files are valid and refer to files
//! that exist, and it starts the server this compiler has. (`npm test` in that directory checks
//! the grammar with VS Code's own TextMate engine, and the client's logic.)

use std::path::{Path, PathBuf};

use sigra::json::Json;

fn ext() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../integrations/vscode")
}

fn read(name: &str) -> Json {
    let p = ext().join(name);
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {}", p.display(), e));
    Json::parse(&text).unwrap_or_else(|e| panic!("{}: {}", p.display(), e))
}

#[test]
fn the_manifest_refers_to_files_that_exist() {
    let pkg = read("package.json");
    assert_eq!(pkg.get("name").unwrap().as_str(), Some("sigra"));
    // the extension's version follows the compiler's
    assert_eq!(pkg.get("version").unwrap().as_str(), Some(env!("CARGO_PKG_VERSION")));
    let main = pkg.get("main").unwrap().as_str().unwrap();
    assert!(ext().join(main).is_file(), "{}", main);
    let contributes = pkg.get("contributes").unwrap();
    let lang = &contributes.get("languages").unwrap().as_array().unwrap()[0];
    assert_eq!(lang.get("id").unwrap().as_str(), Some("sigra"));
    assert_eq!(lang.get("extensions").unwrap().as_array().unwrap()[0].as_str(), Some(".sg"));
    let config = lang.get("configuration").unwrap().as_str().unwrap();
    read(config);
    let grammar = &contributes.get("grammars").unwrap().as_array().unwrap()[0];
    let g = read(grammar.get("path").unwrap().as_str().unwrap());
    assert_eq!(g.get("scopeName").unwrap().as_str(), grammar.get("scopeName").unwrap().as_str());
}

#[test]
fn the_client_starts_sigra_lsp() {
    let js = std::fs::read_to_string(ext().join("extension.js")).unwrap();
    assert!(js.contains("args: [\"lsp\"]"), "the client must start `sigra lsp`");
    assert!(js.contains("SIGRA_LANG"));
    let settings = read("package.json");
    let langs = settings.get("contributes").unwrap().get("configuration").unwrap().get("properties").unwrap().get("sigra.language").unwrap().get("enum").unwrap().as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect::<Vec<_>>();
    // every language the setting offers is one the compiler knows
    for l in langs.iter().filter(|l| !l.is_empty()) {
        assert!(sigra::locale::Lang::parse(l).is_some(), "{}", l);
    }
}

#[test]
fn the_grammar_patterns_are_well_formed() {
    // every repository entry the grammar includes exists
    let g = read("syntaxes/sigra.tmLanguage.json");
    let text = std::fs::read_to_string(ext().join("syntaxes/sigra.tmLanguage.json")).unwrap();
    let Some(Json::Obj(repo)) = g.get("repository") else { panic!("no repository") };
    let names: Vec<&str> = repo.iter().map(|(k, _)| k.as_str()).collect();
    for part in text.split("\"include\": \"#").skip(1) {
        let name = &part[..part.find('"').unwrap()];
        assert!(names.contains(&name), "the grammar includes #{}, which it does not define", name);
    }
}
