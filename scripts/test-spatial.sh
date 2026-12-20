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
if [ -n "${THREE_MODULE:-}" ]; then
    node "$root/integrations/threejs/spatial.test.mjs" "$tmp/scene.json" "$THREE_MODULE"
else
    node "$root/integrations/threejs/spatial.test.mjs" "$tmp/scene.json"
fi
node "$root/integrations/threejs/inspect.mjs" "$tmp/scene.json"
