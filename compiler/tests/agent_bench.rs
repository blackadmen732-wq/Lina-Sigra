// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The agent benchmark's own tests (benchmarks/agents/test_agents.py), run against this build of
//! the compiler: every reference solution passes its hidden tests in every language, the floor
//! agent passes only the no-change tasks, and the Claude adapter's loop works with a scripted
//! client. Nothing here calls a model.

use std::process::Command;

#[test]
fn the_agent_benchmark_harness_is_sound() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let out = Command::new("python3")
        .arg(root.join("benchmarks/agents/test_agents.py"))
        .env("SIGRA", env!("CARGO_BIN_EXE_sigra"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .current_dir(root)
        .output()
        .expect("python3 is needed to run the agent benchmark tests");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{}", text);
}
