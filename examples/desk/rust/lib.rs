// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The desk's trend, in Rust: the slope of the least-squares line through the readings, in
//! hundredths of a point per day (rounded toward zero).

#[no_mangle]
pub extern "C" fn trend_slope_x100(xs: *const i64, n: i64) -> i64 {
    if xs.is_null() || n < 2 {
        return 0;
    }
    let ys = unsafe { std::slice::from_raw_parts(xs, n as usize) };
    let n_f = n as f64;
    let mean_x = (n_f - 1.0) / 2.0;
    let mean_y = ys.iter().map(|&y| y as f64).sum::<f64>() / n_f;
    let (mut num, mut den) = (0.0, 0.0);
    for (i, &y) in ys.iter().enumerate() {
        let dx = i as f64 - mean_x;
        num += dx * (y as f64 - mean_y);
        den += dx * dx;
    }
    (num / den * 100.0) as i64
}
