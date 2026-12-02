// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
// A C library called from Sigra through the C ABI.
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>

int64_t c_clamp(int64_t x, int64_t lo, int64_t hi) { return x < lo ? lo : (x > hi ? hi : x); }

bool c_is_even(int64_t x) { return x % 2 == 0; }

double c_scale(double x, double factor) { return x * factor; }

uint8_t c_saturate_u8(int16_t x) { return x < 0 ? 0 : (x > 255 ? 255 : (uint8_t)x); }

int8_t c_negate_i8(int8_t x) { return (int8_t)-x; }

float c_halve_f32(float x) { return x / 2.0f; }

void c_log_value(int64_t x) {
    printf("[c] value = %lld\n", (long long)x);
    fflush(stdout);
}
