// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
// A C library called from Sigra through the C ABI.
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>

int64_t c_clamp(int64_t x, int64_t lo, int64_t hi) { return x < lo ? lo : (x > hi ? hi : x); }

bool c_is_even(int64_t x) { return x % 2 == 0; }

double c_scale(double x, double factor) { return x * factor; }

void c_log_value(int64_t x) {
    printf("[c] value = %lld\n", (long long)x);
    fflush(stdout);
}
