// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra bind`: bindings made from a C header compile, call the C code correctly, and say why
//! they skip what they cannot bind. Skipped (with a message) when clang is not installed.

use std::path::PathBuf;
use std::process::Command;

const HEADER: &str = r#"#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct { double x, y; } Vec2;
struct rect { Vec2 min; Vec2 max; };
typedef struct handle Handle;            /* opaque */
typedef struct { int id; int type; } Tagged;
enum mode { MODE_A, MODE_B = 10, MODE_C };

double vec_length(Vec2 v);
Vec2 vec_add(Vec2 a, Vec2 b);
void rect_grow(struct rect *r, double by);
int count_words(const char *text);
const char *mode_name(enum mode m);
double mean(const double *xs, size_t n);
void fill(uint8_t *restrict buf, int64_t len, uint8_t value);
bool ready(void);
uint64_t mix(uint16_t a, int8_t b, long c);
int tagged_sum(Tagged t);
int match(int x);
int apply(int (*f)(int), int x);
int sum_all(int n, ...);
Handle *open_handle(const char *name);
static inline int helper(int x) { return x + 1; }
"#;

const SOURCE: &str = r#"#include "lib.h"
#include <math.h>
#include <string.h>
double vec_length(Vec2 v) { return sqrt(v.x * v.x + v.y * v.y); }
Vec2 vec_add(Vec2 a, Vec2 b) { return (Vec2){a.x + b.x, a.y + b.y}; }
void rect_grow(struct rect *r, double by) { r->min.x -= by; r->min.y -= by; r->max.x += by; r->max.y += by; }
int count_words(const char *t) { int n = 0, in = 0; for (; *t; t++) { if (*t == ' ') in = 0; else if (!in) { in = 1; n++; } } return n; }
const char *mode_name(enum mode m) { return m == MODE_B ? "b" : m == MODE_A ? "a" : NULL; }
double mean(const double *xs, size_t n) { double s = 0; for (size_t i = 0; i < n; i++) s += xs[i]; return n ? s / n : 0; }
void fill(uint8_t *restrict buf, int64_t len, uint8_t value) { memset(buf, value, (size_t)len); }
bool ready(void) { return true; }
uint64_t mix(uint16_t a, int8_t b, long c) { return (uint64_t)a * 1000000 + (uint64_t)(b + 128) * 1000 + (uint64_t)c; }
int tagged_sum(Tagged t) { return t.id + t.type; }
int match(int x) { return x; }
int apply(int (*f)(int), int x) { return f(x); }
int sum_all(int n, ...) { return n; }
Handle *open_handle(const char *name) { (void)name; return NULL; }
"#;

const APP: &str = r#"import lib

fn main() uses console {
    let v = lib.Vec2 { x: 3.0, y: 4.0 }
    println(lib.vec_length(v))
    println(lib.vec_add(v, lib.Vec2 { x: 1.0, y: -1.0 }))
    var r = lib.Rect { min: lib.Vec2 { x: 0.0, y: 0.0 }, max: lib.Vec2 { x: 1.0, y: 1.0 } }
    lib.rect_grow(mut r, 0.5)
    println(r)
    println(lib.count_words("the quick  brown fox"))
    println(lib.mode_name(lib.MODE_B))
    println(lib.mode_name(lib.MODE_C))
    println(lib.mean([1.0, 2.0, 6.0]))
    var buf: List<UInt8> = [0, 0, 0]
    lib.fill(mut buf, 7)
    println(buf)
    println(lib.ready())
    println(lib.mix(65535, -128, 42))
    println(lib.tagged_sum(lib.Tagged { id: 40, type_: 2 }))
    println(lib.MODE_C)
    println(lib.apply(triple, 14))
}

fn triple(x: Int32) -> Int32 {
    x * 3
}
"#;

const EXPECTED: &str = "5.0
Vec2 { x: 4.0, y: 3.0 }
Rect { min: Vec2 { x: -0.5, y: -0.5 }, max: Vec2 { x: 1.5, y: 1.5 } }
4
Some(\"b\")
None
3.0
[7, 7, 7]
true
65535000042
42
11
42
";

fn have_clang() -> bool {
    Command::new("clang").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn sigra(dir: &PathBuf, args: &[&str]) -> (bool, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_sigra")).args(args).current_dir(dir).output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
}

#[test]
fn bindings_from_a_header_call_the_c_code() {
    if !have_clang() {
        eprintln!("skipping: clang is needed for sigra bind");
        return;
    }
    let dir = std::env::temp_dir().join(format!("sigra-bind-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("lib.h"), HEADER).unwrap();
    std::fs::write(dir.join("lib.c"), SOURCE).unwrap();
    std::fs::write(dir.join("app.sg"), APP).unwrap();

    let (ok, _, err) = sigra(&dir, &["bind", "lib.h", "-o", "lib.sg"]);
    assert!(ok, "{}", err);
    assert!(err.contains("12 functions bound, 3 skipped"), "{}", err);
    let lib = std::fs::read_to_string(dir.join("lib.sg")).unwrap();
    for line in [
        "struct Vec2 {",
        "struct Rect {",
        "pub type_: Int32,",
        "fn rect_grow(mut r: Rect, by: Float)",
        "fn count_words(text: String) -> Int32",
        "fn mode_name(m: Int32) -> Option<String>",
        "fn mean(xs: List<Float>) -> Float",
        "fn fill(mut buf: List<UInt8>, value: UInt8)",
        "fn mix(a: UInt16, b: Int8, c: Int) -> UInt64",
        "pub const MODE_C: Int32 = 11",
        "match: `match` is a Sigra keyword",
        "fn apply(f: extern \"C\" fn(Int32) -> Int32, x: Int32) -> Int32",
        "sum_all: it takes a variable number of arguments",
        "struct Handle\n",
        "fn open_handle(name: String) -> Ptr<Handle>",
        "helper: static or inline: there is no symbol to link",
    ] {
        assert!(lib.contains(line), "missing `{}` in:\n{}", line, lib);
    }
    assert!(!lib.contains("fn helper"), "an inline function has no symbol to bind:\n{}", lib);

    let cc = Command::new("clang").args(["-O1", "-c", "lib.c", "-o", "lib.o"]).current_dir(&dir).output().unwrap();
    assert!(cc.status.success(), "{}", String::from_utf8_lossy(&cc.stderr));
    let (ok, _, err) = sigra(&dir, &["build", "app.sg", "-o", "app", "--link", "lib.o", "--link", "-lm"]);
    assert!(ok, "{}", err);
    let run = Command::new(dir.join("app")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), EXPECTED);

    // bindings of real system headers always compile
    for h in ["math.h", "stdlib.h", "string.h", "time.h", "unistd.h", "dirent.h", "pthread.h", "signal.h", "search.h"] {
        std::fs::write(dir.join("sys.h"), format!("#include <{}>\n", h)).unwrap();
        let (ok, _, err) = sigra(&dir, &["bind", "--all", "sys.h", "-o", "sys.sg"]);
        assert!(ok, "{}: {}", h, err);
        std::fs::write(dir.join("use.sg"), "import sys\n\nfn main() {}\n").unwrap();
        let (ok, out, err) = sigra(&dir, &["check", "use.sg"]);
        assert!(ok, "the bindings of {} do not compile:\n{}{}", h, out, err);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
