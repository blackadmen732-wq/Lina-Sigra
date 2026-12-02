#!/bin/sh
# Build the desk's C and Rust libraries into build/, for sigra.toml's [build] link.
# Usage: ./build.sh   (from examples/desk)
set -e
mkdir -p build
clang -O2 -c c/stats.c -o build/stats.o
rustc -O --crate-type=staticlib -C panic=abort --edition 2021 rust/lib.rs -o build/libtrend.a
