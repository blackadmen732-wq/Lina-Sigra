// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! End-to-end tests for Lina Sigra 0.5 ecosystem:
//! std.math, std.path, std.crypto, std.json, std.ui (adaptive app engine),
//! std.http (including live TCP loopback server + client), templates, doctor, doc, and repl.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

fn temp_dir(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let id = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sigra-{}-{}-{}", tag, std::process::id(), id));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn run_sigra(args: &[&str]) -> std::process::Output {
    let bin = env!("CARGO_BIN_EXE_sigra");
    Command::new(bin).args(args).output().expect("run sigra")
}

#[test]
fn stdlib_math_path_crypto_json_ui_http_roundtrip() {
    let dir = temp_dir("ecosystem-stdlib");
    let src = r#"
import std.math
import std.path
import std.crypto
import std.json
import std.ui
import std.http

fn main() uses console {
    // 1. std.math
    let v = math.vec3(3.0, 4.0, 0.0)
    assert(math.approx_eq(v.length(), 5.0, 1e-9))
    assert(math.approx_eq(v.normalize().length(), 1.0, 1e-9))
    let c = math.vec3(1.0, 0.0, 0.0).cross(math.vec3(0.0, 1.0, 0.0))
    assert(math.approx_eq(c.z, 1.0, 1e-9))
    assert(math.approx_eq(math.mean([10.0, 20.0, 30.0]).unwrap(), 20.0, 1e-9))
    assert(math.approx_eq(math.median([10.0, 50.0, 20.0, 30.0]).unwrap(), 25.0, 1e-9))
    assert(math.gcd(48, 18) == 6)
    var r1 = math.rng(12345)
    var r2 = math.rng(12345)
    assert(r1.next_u64() == r2.next_u64())
    let roll = r1.range(1, 7)
    assert(roll >= 1 && roll < 7)

    // 2. std.path
    assert(path.normalize("/a/b/../c/./d.sg") == "/a/c/d.sg")
    assert(path.dirname("/a/c/d.sg") == "/a/c")
    assert(path.basename("/a/c/d.sg") == "d.sg")
    assert(path.extension("/a/c/d.sg") == Some("sg"))
    assert(path.stem("/a/c/d.sg") == "d")
    assert(path.with_extension("/a/c/d.sg", "json") == "/a/c/d.json")

    // 3. std.crypto (FIPS 180-4 official SHA-256 & RFC 4231 HMAC-SHA256 test vectors)
    assert(crypto.sha256("") == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
    assert(crypto.sha256("abc") == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    assert(crypto.hmac_sha256("key", "The quick brown fox jumps over the lazy dog") == "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8")
    let b64 = crypto.base64_encode("Lina Sigra!")
    assert(b64 == "TGluYSBTaWdyYSE=")
    assert(crypto.base64_decode(b64).unwrap() == "Lina Sigra!")
    assert(crypto.hex_decode(crypto.hex_encode("Sigra")).unwrap() == "Sigra")
    assert(crypto.ct_eq("abc", "abc") && !crypto.ct_eq("abc", "abd"))

    // 4. std.json
    let raw = "{\"lang\":\"Lina Sigra\",\"ver\":5,\"fast\":true,\"pi\":3.14,\"tags\":[\"native\",\"safe\"],\"esc\":\"a\\nb\\u0041\"}"
    let doc = json.parse(raw).unwrap()
    assert(doc.get_str("lang") == Some("Lina Sigra"))
    assert(doc.get_int("ver") == Some(5))
    assert(doc.get_bool("fast") == Some(true))
    assert(math.approx_eq(doc.get_float("pi").unwrap(), 3.14, 1e-9))
    assert(doc.get("tags").unwrap().at(0).unwrap().as_str() == Some("native"))
    assert(doc.get_str("esc") == Some("a\nbA"))
    let rt = json.parse(doc.pretty()).unwrap()
    assert(rt.get_str("lang") == Some("Lina Sigra"))
    assert(json.parse("{bad").is_err())

    // 5. std.ui (Adaptive layout, WCAG 2.1 contrast, HTML escaping, W3C Design Tokens)
    let studio = ui.theme_studio()
    let light = ui.theme_light()
    let hc = ui.theme_high_contrast()
    assert(ui.passes_wcag_aa(studio.text, studio.bg))
    assert(ui.passes_wcag_aa(light.text, light.bg))
    assert(ui.contrast_ratio(hc.text, hc.bg) > 20.0)

    let p_watch = ui.adapt_layout(ui.viewport_watch(), studio)
    let p_mob = ui.adapt_layout(ui.viewport_mobile(), studio)
    let p_tab = ui.adapt_layout(ui.viewport_tablet(), studio)
    let p_desk = ui.adapt_layout(ui.viewport_desktop(), studio)
    let p_wide = ui.adapt_layout(ui.viewport_wide(), studio)
    assert(p_watch.columns == 1 && p_watch.min_touch_px >= 48)
    assert(p_mob.columns == 1 && p_mob.nav_mode == "bottom-bar" && p_mob.min_touch_px >= 48)
    assert(p_tab.columns == 2 && p_tab.nav_mode == "rail")
    assert(p_desk.columns == 3 && p_desk.nav_mode == "top-bar")
    assert(p_wide.columns == 4 && p_wide.nav_mode == "sidebar")

    let app = ui.page("Pulse <App>", [
        ui.nav("Pulse", ["Home", "Metrics"]),
        ui.hero("Adaptive Native UI", "One source, every screen.", "Start"),
        ui.grid([ui.metric("Speed", "4.6x", "faster"), ui.card("Safe", "<script>escaped</script>")]),
    ])
    let html = ui.render_html(app, studio)
    assert(html.contains("<!doctype html>"))
    assert(html.contains("Pulse &lt;App&gt;"))
    assert(!html.contains("<script>escaped</script>"))
    let tokens_json = json.parse(ui.export_design_tokens(studio)).unwrap()
    assert(tokens_json.get_str("theme") == Some("studio"))

    // 6. std.http parsing & serialization
    let req = http.parse_request("GET /api/items?sort=fast HTTP/1.1\r\nHost: localhost\r\nAccept: application/json\r\n\r\n").unwrap()
    assert(req.method == "GET" && req.path == "/api/items" && req.query == "sort=fast")
    assert(req.headers["accept"] == "application/json")
    let res = http.ok_json("{\"ok\":true}")
    let wire = res.serialize()
    let parsed = http.parse_response(wire).unwrap()
    assert(parsed.status == 200 && parsed.body == "{\"ok\":true}")

    println("ECOSYSTEM_STDLIB_OK")
}
"#;
    let file = dir.join("main.sg");
    std::fs::write(&file, src).unwrap();
    let out = run_sigra(&["run", file.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "stdlib run failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ECOSYSTEM_STDLIB_OK");
}

#[test]
fn std_http_live_tcp_server_and_client_loopback() {
    let dir = temp_dir("ecosystem-http-tcp");
    let srv_src = r#"
import std.http
import std.ui

fn handle(req: http.Request) -> http.Response {
    if req.path == "/health" {
        return http.ok_json("{\"ok\":true,\"engine\":\"sigra\"}")
    }
    let page = ui.page("Live", [ui.hero("Hello Live", "Served by Lina Sigra", "Go")])
    http.ok_html(ui.render_html(page, ui.theme_studio()))
}

fn main() uses console, net {
    let srv = http.serve("127.0.0.1", 18791, 2, handle)
    match srv {
        Ok(_) => {}
        Err(e) => eprintln(e)
    }
}
"#;
    let cli_src = r#"
import std.http
import std.json

fn main() uses console, net {
    let r1 = http.get("127.0.0.1", 18791, "/health").unwrap()
    assert(r1.status == 200)
    let doc = json.parse(r1.body).unwrap()
    assert(doc.get_str("engine") == Some("sigra"))
    let r2 = http.get("127.0.0.1", 18791, "/").unwrap()
    assert(r2.status == 200)
    assert(r2.body.contains("Served by Lina Sigra"))
    println("HTTP_LOOPBACK_OK")
}
"#;
    let srv_sg = dir.join("srv.sg");
    let cli_sg = dir.join("cli.sg");
    let srv_bin = dir.join("srv");
    let cli_bin = dir.join("cli");
    std::fs::write(&srv_sg, srv_src).unwrap();
    std::fs::write(&cli_sg, cli_src).unwrap();

    let b1 = run_sigra(&["build", srv_sg.to_str().unwrap(), "-o", srv_bin.to_str().unwrap()]);
    assert!(b1.status.success(), "server build failed: {}", String::from_utf8_lossy(&b1.stderr));
    let b2 = run_sigra(&["build", cli_sg.to_str().unwrap(), "-o", cli_bin.to_str().unwrap()]);
    assert!(b2.status.success(), "client build failed: {}", String::from_utf8_lossy(&b2.stderr));

    let mut child = Command::new(&srv_bin).spawn().expect("start sigra http server");
    std::thread::sleep(std::time::Duration::from_millis(120));
    let out = Command::new(&cli_bin).output().expect("run sigra http client");
    let _ = child.wait();
    assert!(
        out.status.success(),
        "client failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "HTTP_LOOPBACK_OK");
}

#[test]
fn cli_templates_doctor_doc_and_repl() {
    let dir = temp_dir("ecosystem-cli");

    // 1. sigra doctor
    let doc_out = run_sigra(&["doctor"]);
    assert!(doc_out.status.success(), "doctor failed: {}", String::from_utf8_lossy(&doc_out.stderr));
    let doctor_txt = String::from_utf8_lossy(&doc_out.stdout);
    assert!(doctor_txt.contains("Lina Sigra 0.5.0"), "{}", doctor_txt);
    assert!(doctor_txt.contains("ui"), "{}", doctor_txt);

    // 2. sigra new --template web / api / spatial + sigra test
    for tpl in ["web", "api", "spatial"] {
        let pdir = dir.join(format!("app_{}", tpl));
        let mk = run_sigra(&["new", pdir.to_str().unwrap(), "--template", tpl]);
        assert!(mk.status.success(), "new --template {} failed: {}", tpl, String::from_utf8_lossy(&mk.stderr));
        let t = Command::new(env!("CARGO_BIN_EXE_sigra"))
            .arg("test")
            .current_dir(&pdir)
            .output()
            .expect("sigra test");
        assert!(
            t.status.success(),
            "template {} test failed:\n{}\n{}",
            tpl,
            String::from_utf8_lossy(&t.stdout),
            String::from_utf8_lossy(&t.stderr)
        );
    }

    // 3. sigra doc
    let doc_md = dir.join("api.md");
    let d = run_sigra(&["doc", dir.join("app_web/src/main.sg").to_str().unwrap(), "--out", doc_md.to_str().unwrap()]);
    assert!(d.status.success(), "sigra doc failed: {}", String::from_utf8_lossy(&d.stderr));
    let md = std::fs::read_to_string(&doc_md).unwrap();
    assert!(md.contains("# API Reference"), "{}", md);
    assert!(md.contains("fn route("), "{}", md);

    // 4. sigra repl
    let mut repl = Command::new(env!("CARGO_BIN_EXE_sigra"))
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn repl");
    {
        let stdin = repl.stdin.as_mut().unwrap();
        writeln!(stdin, "let x = 21").unwrap();
        writeln!(stdin, "x * 2").unwrap();
        writeln!(stdin, ":quit").unwrap();
    }
    let rout = repl.wait_with_output().unwrap();
    assert!(rout.status.success(), "repl failed: {}", String::from_utf8_lossy(&rout.stderr));
    assert!(String::from_utf8_lossy(&rout.stdout).contains("42"), "{}", String::from_utf8_lossy(&rout.stdout));
}
