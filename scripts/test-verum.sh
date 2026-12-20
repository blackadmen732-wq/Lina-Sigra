#!/usr/bin/env bash
# Run VERUM without CI, an account token, or paid runner.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
command -v cargo >/dev/null || { echo 'Rust compiler and cargo are required on PATH.' >&2; exit 2; }
command -v z3 >/dev/null || { echo 'Z3 is required on PATH.' >&2; exit 2; }
export VERUM_REQUIRE_Z3=1
cd "$root/compiler"
case "${1:-}" in
  "") cargo test --offline --test verum -- --nocapture ;;
  --regression)
    command -v clang >/dev/null || { echo 'clang is required for native regression tests.' >&2; exit 2; }
    cargo test --offline --lib --test conformance --test examples --test verum -- --nocapture ;;
  *) echo 'Usage: bash scripts/test-verum.sh [--regression]' >&2; exit 2 ;;
esac
