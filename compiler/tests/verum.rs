use std::process::Command;
use std::path::PathBuf;
fn prove(name: &str) -> (bool, String) {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../examples/verum.sg");
    let output = Command::new(env!("CARGO_BIN_EXE_sigra"))
        .arg("prove").arg("--json").arg(file).arg(name).output().unwrap();
    (output.status.success(), format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)))
}
#[test]
fn unsupported_and_empty_fail_closed() {
    for name in ["unsupported", "does_not_exist"] {
        let (ok, text) = prove(name);
        assert!(!ok, "{name}: {text}");
        if name == "unsupported" { assert!(text.contains("\"status\": \"unknown\""), "{text}"); }
        else { assert!(text.contains("\"passed\": false"), "{text}"); }
    }
}
#[test]
fn solver_contract_cases() {
    if !Command::new("z3").arg("-version").output().map_or(false, |o| o.status.success()) {
        assert!(std::env::var_os("VERUM_REQUIRE_Z3").is_none(), "Z3 is required in verification CI");
        eprintln!("skipping solver cases: Z3 executable absent");
        return;
    }
    for (name, expected, success) in [
        ("bounded_add", "proved-under-model", true),
        ("clamp", "proved-under-model", true),
        ("wrong", "counterexample", false),
        ("overflow", "counterexample", false),
        ("inconsistent", "inconsistent-preconditions", false),
    ] {
        let (ok, text) = prove(name);
        assert_eq!(ok, success, "{name}: {text}");
        assert!(text.contains(&format!("\"status\": \"{expected}\"")), "{name}: {text}");
    }
}
