// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `List.sort()` sorts every `Ord` element type exactly as Rust's stable sort does with the order
//! the specification defines: numbers ascending, `Bool` false first, strings by bytes, and for
//! floats `0.0` and `-0.0` equal (so they keep their order) with every `NaN` after all numbers.
//! Lists of many lengths, around the runtime's run size of 32, with many duplicates.

use std::cmp::Ordering;
use std::fmt::Write as _;
use std::process::Command;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

const LENGTHS: [usize; 15] = [0, 1, 2, 3, 31, 32, 33, 63, 64, 65, 100, 127, 129, 500, 1500];

fn float_order(a: f64, b: f64) -> Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => a.partial_cmp(&b).unwrap(),
    }
}

/// A value of `ty` as Sigra source, and as Sigra prints it inside a list.
fn sample(rng: &mut Rng, ty: &str, len: usize) -> (String, String, f64) {
    // few distinct values, so that there are many duplicates
    let spread = (len as u64 / 4).max(2);
    let r = rng.next();
    match ty {
        "Float" | "Float32" => {
            let k = (r % spread) as i64 - spread as i64 / 2;
            match r % 23 {
                0 => ("0.0 / 0.0".into(), "NaN".into(), f64::NAN),
                1 => ("-0.0".into(), "-0.0".into(), -0.0),
                2 => ("0.0".into(), "0.0".into(), 0.0),
                _ => {
                    let v = k as f64 * 0.25;
                    (format!("{:?}", v), format!("{:?}", v), v)
                }
            }
        }
        "Bool" => {
            let b = r % 2 == 0;
            (b.to_string(), b.to_string(), b as i64 as f64)
        }
        "String" => {
            let n = (r % 4) as usize;
            let s: String = (0..n).map(|i| (b'a' + ((r >> (8 + 2 * i)) % 3) as u8) as char).collect();
            (format!("{:?}", s), format!("{:?}", s), 0.0)
        }
        _ => {
            let (lo, hi): (i128, i128) = match ty {
                "Int8" => (-128, 127),
                "Int16" => (-32768, 32767),
                "Int32" => (i32::MIN as i128, i32::MAX as i128),
                "Int" => (i64::MIN as i128, i64::MAX as i128),
                "UInt8" => (0, 255),
                "UInt16" => (0, 65535),
                "UInt32" => (0, u32::MAX as i128),
                _ => (0, u64::MAX as i128),
            };
            // the extremes, values near zero, and a few spread over the range
            let v: i128 = match r % 5 {
                0 => lo,
                1 => hi,
                2 => (((r >> 3) % spread) as i128 + lo.max(-3)).min(hi),
                _ => lo + ((((r >> 3) % spread) as i128 * (hi - lo)) / spread as i128),
            };
            // the most negative Int is written as an expression: its digits alone do not fit
            let src = if ty == "Int" && v == i64::MIN as i128 { "-9223372036854775807 - 1".to_string() } else { v.to_string() };
            (src, v.to_string(), v as f64)
        }
    }
}

#[test]
fn sort_matches_a_stable_sort_with_the_specified_order() {
    if Command::new("clang").arg("--version").output().map(|o| !o.status.success()).unwrap_or(true) {
        eprintln!("skipping: clang is needed to build Sigra programs");
        return;
    }
    let types = ["Int8", "Int16", "Int32", "Int", "UInt8", "UInt16", "UInt32", "UInt64", "Float32", "Float", "Bool", "String"];
    let mut rng = Rng(7);
    // one function per list keeps every function small for the backend
    let mut src = String::new();
    let mut main = String::from("fn main() uses console {\n");
    let mut expected = String::new();
    let mut k = 0;
    for ty in types {
        for len in LENGTHS {
            let mut items: Vec<(String, String, f64, usize)> = Vec::new();
            for i in 0..len {
                let (s, shown, key) = sample(&mut rng, ty, len);
                items.push((s, shown, key, i));
            }
            let lits: Vec<String> = items.iter().map(|x| x.0.clone()).collect();
            let _ = writeln!(src, "fn list{}() -> List<{}> {{\n    [{}]\n}}\n", k, ty, lits.join(", "));
            let _ = writeln!(main, "    var xs{k} = list{k}()\n    xs{k}.sort()\n    println(xs{k})", k = k);
            k += 1;
            match ty {
                "String" => items.sort_by(|a, b| a.1.cmp(&b.1)),
                "Float" | "Float32" => items.sort_by(|a, b| float_order(a.2, b.2)),
                _ if ty.starts_with("UInt") || ty.starts_with("Int") => items.sort_by(|a, b| a.1.parse::<i128>().unwrap().cmp(&b.1.parse::<i128>().unwrap())),
                _ => items.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap()),
            }
            let shown: Vec<String> = items.iter().map(|x| x.1.clone()).collect();
            let _ = writeln!(expected, "[{}]", shown.join(", "));
        }
    }
    main.push_str("}\n");
    src.push_str(&main);
    let dir = std::env::temp_dir().join(format!("sigra-sort-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.sg"), &src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sigra")).arg("run").arg(dir.join("main.sg")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let got = String::from_utf8_lossy(&out.stdout);
    for (i, (g, w)) in got.lines().zip(expected.lines()).enumerate() {
        assert_eq!(g, w, "list {} ({} of length {}) is sorted wrongly", i, types[i / LENGTHS.len()], LENGTHS[i % LENGTHS.len()]);
    }
    assert_eq!(got.lines().count(), expected.lines().count());
    let _ = std::fs::remove_dir_all(&dir);
}
