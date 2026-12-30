#!/usr/bin/env bash
# Copyright (c) 2026 Jahf Mark Aldonza
# SPDX-License-Identifier: Apache-2.0
# Install Lina Sigra (`sigra`) into ~/.local/bin (or SIGRA_PREFIX/bin).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${SIGRA_PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"

echo "==> Building Lina Sigra compiler (release)..."
cargo build --release --manifest-path "$ROOT/compiler/Cargo.toml"

mkdir -p "$BIN_DIR"
cp "$ROOT/compiler/target/release/sigra" "$BIN_DIR/sigra"
chmod +x "$BIN_DIR/sigra"

echo "==> Installed $("$BIN_DIR/sigra" --version) to $BIN_DIR/sigra"
"$BIN_DIR/sigra" doctor
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "Note: add $BIN_DIR to your PATH (e.g. export PATH=\"$BIN_DIR:\$PATH\")" ;;
esac
