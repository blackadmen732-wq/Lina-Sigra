// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The `sigra` command-line tool.

fn main() {
    let code = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| sigra::driver::main(std::env::args().skip(1).collect()))
        .expect("spawn compiler thread")
        .join()
        .unwrap_or(101);
    std::process::exit(code);
}
