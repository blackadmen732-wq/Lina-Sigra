#!/bin/sh
# Offline test: optional THREE_MODULE is an absolute local Three.js ESM file.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$root/compiler"
cargo build --offline
target/debug/sigra build "$root/examples/spatial.sg" -o "$tmp/spatial"
"$tmp/spatial" > "$tmp/scene.json"
target/debug/sigra build "$root/examples/spatial_recipe.sg" -o "$tmp/recipe"
"$tmp/recipe" > "$tmp/recipe.json"
if command -v z3 >/dev/null 2>&1; then
    target/debug/sigra prove --json "$root/examples/spatial_recipe.sg" grid_cells
fi
if [ -n "${THREE_MODULE:-}" ]; then
    node "$root/integrations/threejs/spatial.test.mjs" "$tmp/scene.json" "$THREE_MODULE"
    node "$root/integrations/threejs/session.test.mjs" "$tmp/recipe.json" "$tmp/scene.json" "$THREE_MODULE"
    node "$root/integrations/threejs/agent.test.mjs" "$tmp/recipe.json" "$THREE_MODULE"
else
    node "$root/integrations/threejs/spatial.test.mjs" "$tmp/scene.json"
    node "$root/integrations/threejs/spatial.test.mjs" "$tmp/recipe.json"
    echo "Set THREE_MODULE to test incremental scene and AI endpoint against real Three.js."
fi
node "$root/integrations/threejs/inspect.mjs" "$tmp/scene.json"
