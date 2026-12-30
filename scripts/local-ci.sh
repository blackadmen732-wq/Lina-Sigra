#!/usr/bin/env bash
# Copyright (c) 2026 Jahf Mark Aldonza
# SPDX-License-Identifier: Apache-2.0
# Run the complete Lina Sigra verification suite locally (zero GitHub Actions cost).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "=== [1/5] Compiler unit, conformance, valgrind, habits, fuzz, velocity & ecosystem tests ==="
(cd compiler && cargo test --release)

echo "=== [2/5] Preview Python interpreter & Sigra Wire tests ==="
(cd preview && python3 -m unittest discover -s tests)

echo "=== [3/5] Web integration tests ==="
(cd integrations/web && node --test test.mjs)

echo "=== [4/5] Spatial Three.js & CINEVORA bridge tests ==="
TMP_SPATIAL="$(mktemp -d)"
trap 'rm -rf "$TMP_SPATIAL"' EXIT
compiler/target/release/sigra build examples/spatial.sg -o "$TMP_SPATIAL/spatial"
"$TMP_SPATIAL/spatial" > "$TMP_SPATIAL/scene.json"
compiler/target/release/sigra build examples/spatial_recipe.sg -o "$TMP_SPATIAL/recipe"
"$TMP_SPATIAL/recipe" > "$TMP_SPATIAL/recipe.json"
node integrations/threejs/spatial.test.mjs "$TMP_SPATIAL/scene.json"
node integrations/threejs/spatial.test.mjs "$TMP_SPATIAL/recipe.json"
node integrations/threejs/inspect.mjs "$TMP_SPATIAL/scene.json" > /dev/null
node --test integrations/cinevora/export-ply.test.mjs

echo "=== [5/5] Adaptive App example & VS Code extension tests ==="
compiler/target/release/sigra test examples/adaptive_app.sg
compiler/target/release/sigra run examples/adaptive_app.sg > /dev/null
node integrations/vscode/test/client.test.js
if [ -d integrations/vscode/node_modules ]; then
  node integrations/vscode/test/grammar.test.js
fi

echo "=== LINA SIGRA LOCAL CI: ALL GREEN ==="
