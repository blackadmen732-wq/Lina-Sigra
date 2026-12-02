// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
// A C library called from Sigra through the C ABI.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

int64_t c_clamp(int64_t x, int64_t lo, int64_t hi) { return x < lo ? lo : (x > hi ? hi : x); }

bool c_is_even(int64_t x) { return x % 2 == 0; }

double c_scale(double x, double factor) { return x * factor; }

uint8_t c_saturate_u8(int16_t x) { return x < 0 ? 0 : (x > 255 ? 255 : (uint8_t)x); }

int8_t c_negate_i8(int8_t x) { return (int8_t)-x; }

float c_halve_f32(float x) { return x / 2.0f; }

// Strings arrive as NUL-terminated `const char *`, valid during the call.
int64_t c_count_vowels(const char *s) {
    int64_t n = 0;
    for (; *s; s++) {
        char c = *s | 32;
        n += c == 'a' || c == 'e' || c == 'i' || c == 'o' || c == 'u';
    }
    return n;
}

// A static string, or NULL: Sigra declares the result `Option<String>`.
const char *c_level_name(int64_t level) {
    switch (level) {
    case 0: return "low";
    case 1: return "medium";
    case 2: return "high";
    default: return NULL;
    }
}

// Lists of numbers arrive as a pointer and a length.
double c_mean(const double *xs, int64_t n) {
    double sum = 0;
    for (int64_t i = 0; i < n; i++) sum += xs[i];
    return n ? sum / (double)n : 0.0;
}

// A `mut` list: C may change the elements (not the length).
void c_scale_all(double *xs, int64_t n, double k) {
    for (int64_t i = 0; i < n; i++) xs[i] *= k;
}

// Adler-32 of a byte buffer.
uint32_t c_checksum(const uint8_t *data, int64_t n) {
    uint32_t a = 1, b = 0;
    for (int64_t i = 0; i < n; i++) {
        a = (a + data[i]) % 65521;
        b = (b + a) % 65521;
    }
    return (b << 16) | a;
}

void c_log_value(int64_t x) {
    printf("[c] value = %lld\n", (long long)x);
    fflush(stdout);
}
