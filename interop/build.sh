#!/bin/sh
# Build the foreign libraries and link them with bridge.sg.
# Usage: interop/build.sh [path/to/sigra]   (run from the repository root)
set -e
SIGRA=${1:-compiler/target/release/sigra}
OUT=${OUT:-target/interop}
mkdir -p "$OUT"
clang -O2 -c interop/c/clamp.c -o "$OUT/clamp.o"
clang++ -O2 -fno-exceptions -c interop/cpp/median.cpp -o "$OUT/median.o"
rustc -O --crate-type=staticlib -C panic=abort --edition 2021 interop/rust/lib.rs -o "$OUT/librust_bridge.a"
"$SIGRA" build interop/bridge.sg -o "$OUT/bridge" \
    --link "$OUT/clamp.o" --link "$OUT/median.o" --link "$OUT/librust_bridge.a" \
    --link -lstdc++ --link -lpthread --link -ldl
"$OUT/bridge"
