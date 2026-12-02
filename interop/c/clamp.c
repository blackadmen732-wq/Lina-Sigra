// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
// A C library called from Sigra through the C ABI.
#include <math.h>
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

// Structs declared in Sigra's `extern "C"` block, with the same fields in the same order.
typedef struct { double x, y; } Vec2;         // two SSE registers
typedef struct { float a, b; } Pair32;        // one SSE register
typedef struct { int32_t id; float level; uint8_t flags; } Reading;  // two general registers
typedef struct { double x, y, z; } Box3;      // memory: more than 16 bytes
typedef struct { Vec2 from, to; } Segment;    // nested, memory

double c_vec_length(Vec2 v) { return sqrt(v.x * v.x + v.y * v.y); }
Vec2 c_vec_scale(Vec2 v, double k) { return (Vec2){v.x * k, v.y * k}; }
void c_vec_normalize(Vec2 *v) {
    double n = sqrt(v->x * v->x + v->y * v->y);
    if (n > 0) {
        v->x /= n;
        v->y /= n;
    }
}
Pair32 c_pair_swap(Pair32 p) { return (Pair32){p.b, p.a}; }
Reading c_reading_bump(Reading r) {
    r.id += 1;
    r.level *= 2.0f;
    r.flags |= 0x80;
    return r;
}
double c_box_volume(Box3 b) { return b.x * b.y * b.z; }
Box3 c_box_make(double x, double y, double z) { return (Box3){x, y, z}; }
double c_segment_length(Segment s) { return hypot(s.to.x - s.from.x, s.to.y - s.from.y); }
// seven doubles use seven of the eight SSE registers, so the Vec2 goes on the stack
double c_many(double a, double b, double c, double d, double e, double f, double g, Vec2 v) {
    return a + b + c + d + e + f + g + v.x * 100 + v.y * 1000;
}

void c_log_value(int64_t x) {
    printf("[c] value = %lld\n", (long long)x);
    fflush(stdout);
}
