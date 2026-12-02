// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! A Rust library called from Sigra through the C ABI (built as a staticlib).

#[no_mangle]
pub extern "C" fn rust_gcd(mut a: i64, mut b: i64) -> i64 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.abs()
}

/// One step of the FNV-1a hash: unsigned 32-bit arithmetic that wraps.
#[no_mangle]
pub extern "C" fn rust_fnv_step(hash: u32, byte: u8) -> u32 {
    (hash ^ byte as u32).wrapping_mul(16777619)
}

#[no_mangle]
pub extern "C" fn rust_is_prime(n: i64) -> bool {
    if n < 2 {
        return false;
    }
    let mut d = 2;
    while d * d <= n {
        if n % d == 0 {
            return false;
        }
        d += 1;
    }
    true
}
