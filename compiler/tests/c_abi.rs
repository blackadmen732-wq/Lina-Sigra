// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! Sigra Bridge: C structs cross the C ABI exactly as clang passes them (x86-64 System V).
//!
//! Random structs (numbers, `Bool`, nested structs) with random leading arguments that use up
//! registers are checked three ways: the foreign declarations Sigra emits must equal clang's;
//! values must survive a round trip through C, by value and through `mut` pointers; and C must
//! be able to call Sigra callbacks with them, by value both ways. Skipped (with a message) when
//! clang is not installed.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Command;

/// A small deterministic generator, so that a failure can be reproduced.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Int(&'static str, &'static str, u32, bool),
    Float(&'static str, &'static str),
    Bool,
    Struct(usize),
}

const INTS: [Kind; 8] = [
    Kind::Int("int8_t", "Int8", 8, true),
    Kind::Int("int16_t", "Int16", 16, true),
    Kind::Int("int32_t", "Int32", 32, true),
    Kind::Int("int64_t", "Int", 64, true),
    Kind::Int("uint8_t", "UInt8", 8, false),
    Kind::Int("uint16_t", "UInt16", 16, false),
    Kind::Int("uint32_t", "UInt32", 32, false),
    Kind::Int("uint64_t", "UInt64", 64, false),
];

struct Case {
    fields: Vec<Kind>,
    lead: Vec<&'static str>,
    mutable: bool,
}

fn cases(seed: u64, n: usize) -> Vec<Case> {
    let mut rng = Rng(seed);
    let mut out: Vec<Case> = Vec::new();
    for i in 0..n {
        let mut fields = Vec::new();
        for _ in 0..1 + rng.below(5) {
            fields.push(match rng.below(20) {
                0..=9 => INTS[rng.below(8)],
                10..=16 => [Kind::Float("float", "Float32"), Kind::Float("double", "Float")][rng.below(2)],
                _ => Kind::Bool,
            });
        }
        if i > 0 && rng.below(5) == 0 {
            let at = rng.below(fields.len() + 1);
            fields.insert(at, Kind::Struct(rng.below(i)));
        }
        let lead = match rng.below(5) {
            0 => vec!["double"; 1 + rng.below(8)],
            1 => vec!["int64_t"; 1 + rng.below(6)],
            2 => ["double", "int64_t"].repeat(1 + rng.below(4)),
            _ => Vec::new(),
        };
        out.push(Case { fields, lead, mutable: rng.below(4) == 0 });
    }
    out
}

fn ctype(k: Kind) -> String {
    match k {
        Kind::Int(c, ..) | Kind::Float(c, _) => c.to_string(),
        Kind::Bool => "bool".into(),
        Kind::Struct(j) => format!("S{}", j),
    }
}

fn stype(k: Kind) -> String {
    match k {
        Kind::Int(_, s, ..) | Kind::Float(_, s) => s.to_string(),
        Kind::Bool => "Bool".into(),
        Kind::Struct(j) => format!("S{}", j),
    }
}

/// A literal of struct `i` with small distinct values, and the text Sigra prints after C has
/// doubled every number plus a bit and negated every Bool.
fn value(cs: &[Case], i: usize, base: i64) -> (String, String) {
    let (mut lit, mut shown) = (Vec::new(), Vec::new());
    for (k, f) in cs[i].fields.iter().enumerate() {
        let v = base + k as i64;
        match *f {
            Kind::Int(_, _, bits, signed) => {
                lit.push(format!("f{}: {}", k, v));
                let mut r = (v * 2 + 1) as i128 & ((1i128 << bits) - 1);
                if signed && r >= 1i128 << (bits - 1) {
                    r -= 1i128 << bits;
                }
                shown.push(format!("f{}: {}", k, r));
            }
            Kind::Float(..) => {
                lit.push(format!("f{}: {}.25", k, v));
                shown.push(format!("f{}: {:?}", k, (v as f64 + 0.25) * 2.0 + 0.5));
            }
            Kind::Bool => {
                lit.push(format!("f{}: {}", k, v % 2 == 1));
                shown.push(format!("f{}: {}", k, v % 2 == 0));
            }
            Kind::Struct(j) => {
                let (l, s) = value(cs, j, (base + 3 * (k as i64 + 1)) % 40);
                lit.push(format!("f{}: {}", k, l));
                shown.push(format!("f{}: {}", k, s));
            }
        }
    }
    (format!("S{} {{ {} }}", i, lit.join(", ")), format!("S{} {{ {} }}", i, shown.join(", ")))
}

fn sources(cs: &[Case]) -> (String, String, String, Vec<String>) {
    let mut defs = String::from("#include <stdint.h>\n#include <stdbool.h>\n");
    let mut decls = defs.clone();
    let mut sg = String::from("extern \"C\" {\n");
    let mut main = String::from("fn main() uses console {\n");
    let mut expected = Vec::new();
    for (i, c) in cs.iter().enumerate() {
        let fields: Vec<String> = c.fields.iter().enumerate().map(|(k, f)| format!("{} f{};", ctype(*f), k)).collect();
        let td = format!("typedef struct {{ {} }} S{};\n", fields.join(" "), i);
        defs.push_str(&td);
        decls.push_str(&td);
        let body: Vec<String> = c
            .fields
            .iter()
            .enumerate()
            .map(|(k, f)| match f {
                Kind::Int(t, ..) => format!("a.f{k} = ({t})(a.f{k} * 2 + 1);", k = k, t = t),
                Kind::Float(..) => format!("a.f{k} = a.f{k} * 2 + 0.5;", k = k),
                Kind::Bool => format!("a.f{k} = !a.f{k};", k = k),
                Kind::Struct(j) => format!("a.f{k} = t{j}(a.f{k});", k = k, j = j),
            })
            .collect();
        let _ = writeln!(defs, "S{i} t{i}(S{i} a) {{ {} return a; }}", body.join(" "), i = i);
        let mut params: Vec<String> = c.lead.iter().enumerate().map(|(k, t)| format!("{} p{}", t, k)).collect();
        params.push(format!("S{} {}a", i, if c.mutable { "*" } else { "" }));
        let ret = if c.mutable { "void".to_string() } else { format!("S{}", i) };
        let _ = writeln!(defs, "{} f{}({}) {{ {} }}", ret, i, params.join(", "), if c.mutable { format!("*a = t{}(*a);", i) } else { format!("return t{}(a);", i) });
        let _ = writeln!(decls, "{} f{}({});", ret, i, params.join(", "));
        let zeros = vec!["0"; c.lead.len()].join(", ");
        let arg = if c.mutable { "x" } else { "*x" };
        let _ = writeln!(decls, "void g{i}(S{i} *x) {{ {}f{i}({}{}{}); }}", if c.mutable { "" } else { "*x = " }, zeros, if zeros.is_empty() { "" } else { ", " }, arg, i = i);

        let sfields: Vec<String> = c.fields.iter().enumerate().map(|(k, f)| format!("f{}: {}", k, stype(*f))).collect();
        let _ = writeln!(sg, "    struct S{} {{ {} }}", i, sfields.join(", "));
        let mut sp: Vec<String> = c.lead.iter().enumerate().map(|(k, t)| format!("p{}: {}", k, if *t == "double" { "Float" } else { "Int" })).collect();
        sp.push(format!("{}a: S{}", if c.mutable { "mut " } else { "" }, i));
        let _ = writeln!(sg, "    fn f{}({}){}", i, sp.join(", "), if c.mutable { String::new() } else { format!(" -> S{}", i) });
        let (lit, shown) = value(cs, i, 1 + (i as i64 % 7));
        let mut args: Vec<String> = c.lead.iter().map(|t| if *t == "double" { "1.0".to_string() } else { "1".to_string() }).collect();
        if c.mutable {
            args.push(format!("mut v{}", i));
            let _ = writeln!(main, "    var v{} = {}\n    f{}({})\n    println(v{})", i, lit, i, args.join(", "), i);
        } else {
            args.push(lit);
            let _ = writeln!(main, "    println(f{}({}))", i, args.join(", "));
        }
        expected.push(shown);
    }
    sg.push_str("}\n\n");
    main.push_str("}\n");
    (defs, decls, sg + &main, expected)
}

/// The callback round trip: Sigra hands `cb{i}` to C's `h{i}`, which calls it with the leading
/// arguments 1, 2, 3, ... and the struct; the callback checks the leading arguments, transforms
/// the struct as C's `t{i}` would, and returns it; C hands the result back.
fn callback_sources(cs: &[Case]) -> (String, String, Vec<String>) {
    let mut defs = String::from("#include <stdint.h>\n#include <stdbool.h>\n");
    let mut sg = String::from("extern \"C\" {\n");
    let mut fns = String::new();
    let mut main = String::from("fn main() uses console {\n");
    let mut expected = Vec::new();
    for (i, c) in cs.iter().enumerate() {
        let fields: Vec<String> = c.fields.iter().enumerate().map(|(k, f)| format!("{} f{};", ctype(*f), k)).collect();
        let _ = writeln!(defs, "typedef struct {{ {} }} S{};", fields.join(" "), i);
        let mut cparams: Vec<String> = c.lead.iter().map(|t| t.to_string()).collect();
        cparams.push(format!("S{}", i));
        let _ = writeln!(defs, "typedef S{i} (*cb{i}_t)({});", cparams.join(", "), i = i);
        let mut cargs: Vec<String> = c.lead.iter().enumerate().map(|(k, _)| (k + 1).to_string()).collect();
        cargs.push("a".into());
        let _ = writeln!(defs, "S{i} h{i}(cb{i}_t f, S{i} a) {{ return f({}); }}", cargs.join(", "), i = i);

        let sfields: Vec<String> = c.fields.iter().enumerate().map(|(k, f)| format!("f{}: {}", k, stype(*f))).collect();
        let _ = writeln!(sg, "    struct S{} {{ {} }}", i, sfields.join(", "));
        let lead_ty = |t: &str| if t == "double" { "Float" } else { "Int" };
        let mut fparams: Vec<String> = c.lead.iter().map(|t| lead_ty(t).to_string()).collect();
        fparams.push(format!("S{}", i));
        let _ = writeln!(sg, "    fn h{i}(f: extern \"C\" fn({}) -> S{i}, a: S{i}) -> S{i}", fparams.join(", "), i = i);

        // the transform, in Sigra
        let parts: Vec<String> = c
            .fields
            .iter()
            .enumerate()
            .map(|(k, f)| match f {
                Kind::Int(..) => format!("f{k}: a.f{k} * 2 + 1", k = k),
                Kind::Float(..) => format!("f{k}: a.f{k} * 2.0 + 0.5", k = k),
                Kind::Bool => format!("f{k}: !a.f{k}", k = k),
                Kind::Struct(j) => format!("f{k}: u{j}(a.f{k})", k = k, j = j),
            })
            .collect();
        let _ = writeln!(fns, "fn u{i}(a: S{i}) -> S{i} {{\n    S{i} {{ {} }}\n}}\n", parts.join(", "), i = i);
        let mut cbp: Vec<String> = c.lead.iter().enumerate().map(|(k, t)| format!("p{}: {}", k, lead_ty(t))).collect();
        cbp.push(format!("a: S{}", i));
        let checks: Vec<String> = c.lead.iter().enumerate().map(|(k, t)| if *t == "double" { format!("p{} != {}.0", k, k + 1) } else { format!("p{} != {}", k, k + 1) }).collect();
        let check = if checks.is_empty() { String::new() } else { format!("    if {} {{\n        panic(\"callback {}: a leading argument arrived wrong\")\n    }}\n", checks.join(" || "), i) };
        let _ = writeln!(fns, "fn cb{i}({}) -> S{i} {{\n{}    u{i}(a)\n}}\n", cbp.join(", "), check, i = i);
        let (lit, shown) = value(cs, i, 1 + (i as i64 % 7));
        let _ = writeln!(main, "    println(h{}(cb{}, {}))", i, i, lit);
        expected.push(shown);
    }
    sg.push_str("}\n\n");
    main.push_str("}\n");
    (defs, sg + &fns + &main, expected)
}

/// `declare` lines of the foreign functions, with names and attributes that do not affect the
/// calling convention removed.
fn declarations(ll: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in ll.lines().filter(|l| l.starts_with("declare ")) {
        let Some(at) = line.find("@f") else { continue };
        let name: String = line[at + 1..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if name.len() < 2 || !name[1..].chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let mut words: Vec<String> = Vec::new();
        for w in line.replace(['(', ')', ','], " ").split_whitespace() {
            if matches!(w, "noundef" | "nocapture" | "nonnull" | "dso_local" | "local_unnamed_addr" | "writeonly" | "readonly" | "dead_on_unwind" | "writable") || w.starts_with('#') {
                continue;
            }
            // struct type names differ between the compilers: `%struct.S3` and `%T7`
            let named = w.starts_with("%struct.") || (w.starts_with("%T") && w[2..].chars().all(|c| c.is_ascii_digit()));
            let w = if named { "STRUCT" } else { w };
            words.push(w.to_string());
        }
        out.push((name, words.join(" ")));
    }
    out.sort();
    out
}

fn have_clang() -> bool {
    Command::new("clang").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sigra-c-abi-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn c_structs_match_clang() {
    if !have_clang() {
        eprintln!("skipping: clang is needed for the C ABI test");
        return;
    }
    let sigra = env!("CARGO_BIN_EXE_sigra");
    for seed in [1u64, 2, 3] {
        let cs = cases(seed, 80);
        let (defs, decls, sg, expected) = sources(&cs);
        let d = dir(&seed.to_string());
        std::fs::write(d.join("defs.c"), &defs).unwrap();
        std::fs::write(d.join("decls.c"), &decls).unwrap();
        std::fs::write(d.join("main.sg"), &sg).unwrap();

        // the declarations Sigra emits are the ones clang emits for a caller
        let clang_ll = Command::new("clang").args(["-O0", "-S", "-emit-llvm", "-o", "-"]).arg(d.join("decls.c")).output().unwrap();
        assert!(clang_ll.status.success(), "{}", String::from_utf8_lossy(&clang_ll.stderr));
        let sigra_ll = Command::new(sigra).args(["build", "--emit-llvm"]).arg(d.join("main.sg")).output().unwrap();
        assert!(sigra_ll.status.success(), "{}", String::from_utf8_lossy(&sigra_ll.stderr));
        let (want, got) = (declarations(&String::from_utf8_lossy(&clang_ll.stdout)), declarations(&String::from_utf8_lossy(&sigra_ll.stdout)));
        assert_eq!(want.len(), cs.len(), "clang declared every function");
        for (w, g) in want.iter().zip(got.iter()) {
            assert_eq!(w, g, "seed {}: the declarations differ", seed);
        }
        assert_eq!(want.len(), got.len());

        // and values survive the round trip
        let obj = d.join("defs.o");
        let cc = Command::new("clang").args(["-O1", "-c"]).arg(d.join("defs.c")).arg("-o").arg(&obj).output().unwrap();
        assert!(cc.status.success(), "{}", String::from_utf8_lossy(&cc.stderr));
        let exe = d.join("main");
        let b = Command::new(sigra).arg("build").arg(d.join("main.sg")).arg("-o").arg(&exe).arg("--link").arg(&obj).output().unwrap();
        assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
        let run = Command::new(&exe).output().unwrap();
        let out = String::from_utf8_lossy(&run.stdout);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), expected.len(), "seed {}: one line per call", seed);
        for (i, (g, w)) in lines.iter().zip(expected.iter()).enumerate() {
            assert_eq!(g, w, "seed {}: call {} came back wrong", seed, i);
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn c_calls_sigra_callbacks_with_structs() {
    if !have_clang() {
        eprintln!("skipping: clang is needed for the C ABI test");
        return;
    }
    let sigra = env!("CARGO_BIN_EXE_sigra");
    for seed in [4u64, 5, 6] {
        let cs = cases(seed, 80);
        let (defs, sg, expected) = callback_sources(&cs);
        let d = dir(&format!("cb{}", seed));
        std::fs::write(d.join("defs.c"), &defs).unwrap();
        std::fs::write(d.join("main.sg"), &sg).unwrap();
        let obj = d.join("defs.o");
        let cc = Command::new("clang").args(["-O1", "-c"]).arg(d.join("defs.c")).arg("-o").arg(&obj).output().unwrap();
        assert!(cc.status.success(), "{}", String::from_utf8_lossy(&cc.stderr));
        let exe = d.join("main");
        let b = Command::new(sigra).arg("build").arg(d.join("main.sg")).arg("-o").arg(&exe).arg("--link").arg(&obj).output().unwrap();
        assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
        let run = Command::new(&exe).output().unwrap();
        assert!(run.status.success(), "seed {}: {}", seed, String::from_utf8_lossy(&run.stderr));
        let out = String::from_utf8_lossy(&run.stdout);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), expected.len(), "seed {}: one line per callback", seed);
        for (i, (g, w)) in lines.iter().zip(expected.iter()).enumerate() {
            assert_eq!(g, w, "seed {}: callback {} came back wrong", seed, i);
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
