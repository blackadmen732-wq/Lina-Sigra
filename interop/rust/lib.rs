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

use std::ffi::{c_char, CStr};

/// C structs, shared with Sigra's `extern "C"` block.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Box3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

#[no_mangle]
pub extern "C" fn rust_vec_dot(a: Vec2, b: Vec2) -> f64 {
    a.x * b.x + a.y * b.y
}

#[no_mangle]
pub extern "C" fn rust_box_scale(b: Box3, k: f64) -> Box3 {
    Box3 { x: b.x * k, y: b.y * k, z: b.z * k }
}

/// The number of words in a C string.
#[no_mangle]
pub extern "C" fn rust_word_count(text: *const c_char) -> i64 {
    // SAFETY: Sigra passes a valid NUL-terminated string for the duration of the call.
    let s = unsafe { CStr::from_ptr(text) };
    s.to_string_lossy().split_whitespace().count() as i64
}

/// Sort a Sigra `List<Int>` in place.
#[no_mangle]
pub extern "C" fn rust_sort_ints(xs: *mut i64, n: i64) {
    if n <= 0 {
        return;
    }
    // SAFETY: Sigra passes the list's elements and their number, borrowed mutably for the call.
    let v = unsafe { std::slice::from_raw_parts_mut(xs, n as usize) };
    v.sort_unstable();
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

/// A callback from Sigra, called from Rust: Sigra functions are plain `extern "C" fn`s.
#[no_mangle]
pub extern "C" fn rust_fold(xs: *const i64, n: i64, init: i64, f: extern "C" fn(i64, i64) -> i64) -> i64 {
    let xs = unsafe { std::slice::from_raw_parts(xs, n as usize) };
    xs.iter().fold(init, |acc, x| f(acc, *x))
}
