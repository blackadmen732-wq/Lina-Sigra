// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//
// The Lina Sigra runtime: the small amount of C that every compiled Sigra program links.
//
// Strings and lists are { ptr, len, cap }. A string with cap == 0 does not own its bytes
// (string literals live in static memory); it is copied the first time it is changed.
// Panics print a message with the Sigra source location and exit with status 101.
// Generated code calls these functions with pointers and scalars only.

#include <dirent.h>
#include <errno.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

typedef struct {
    uint8_t *ptr;
    int64_t len;
    int64_t cap;
} sg_str;

typedef struct {
    uint8_t *ptr;
    int64_t len;
    int64_t cap;
} sg_list;

typedef void (*sg_drop_fn)(void *);
typedef void (*sg_clone_fn)(void *dst, const void *src);
typedef int8_t (*sg_eq_fn)(const void *, const void *);
typedef int32_t (*sg_cmp_fn)(const void *, const void *);
typedef void (*sg_show_fn)(sg_str *buf, const void *value, int32_t mode);

static int g_argc;
static char **g_argv;

#define NORETURN __attribute__((noreturn))

// ----- failure -----------------------------------------------------------------------------

NORETURN void sg_panic(const char *msg, int64_t len, const char *file, int32_t line, int32_t col) {
    fflush(stdout);
    fprintf(stderr, "panic at %s:%d:%d: %.*s\n", file, (int)line, (int)col, (int)len, msg);
    exit(101);
}

NORETURN void sg_panic_str(const sg_str *msg, const char *file, int32_t line, int32_t col) {
    sg_panic((const char *)msg->ptr, msg->len, file, line, col);
}

static NORETURN void panicf(const char *file, int32_t line, int32_t col, const char *fmt, long long a, long long b) {
    char text[256];
    int n = snprintf(text, sizeof text, fmt, a, b);
    sg_panic(text, n, file, line, col);
}

NORETURN void sg_panic_index(int64_t index, int64_t len, const char *file, int32_t line, int32_t col) {
    panicf(file, line, col, "index %lld is out of range for a list of length %lld", (long long)index, (long long)len);
}

static NORETURN void out_of_memory(void) {
    fflush(stdout);
    fputs("fatal: out of memory\n", stderr);
    exit(102);
}

void *sg_alloc(int64_t size) {
    void *p = malloc(size > 0 ? (size_t)size : 1);
    if (!p) out_of_memory();
    return p;
}

void sg_free(void *p) { free(p); }

static void *grow(void *p, int64_t size) {
    void *q = realloc(p, size > 0 ? (size_t)size : 1);
    if (!q) out_of_memory();
    return q;
}

NORETURN void sg_exit(int64_t code) {
    fflush(stdout);
    exit((int)code);
}

// ----- numbers -----------------------------------------------------------------------------

int64_t sg_int_pow(int64_t base, int64_t exp, const char *file, int32_t line, int32_t col) {
    if (exp < 0) panicf(file, line, col, "negative exponent %lld in Int.pow", (long long)exp, 0);
    int64_t result = 1;
    while (exp > 0) {
        if (exp & 1) {
            if (__builtin_mul_overflow(result, base, &result)) panicf(file, line, col, "integer overflow in Int.pow", 0, 0);
        }
        exp >>= 1;
        if (exp > 0 && __builtin_mul_overflow(base, base, &base)) panicf(file, line, col, "integer overflow in Int.pow", 0, 0);
    }
    return result;
}

static int float_repr(char *out, size_t cap, double v);
static int float_repr_n(char *out, size_t cap, double v, int single);

int64_t sg_float_to_int(double x, const char *file, int32_t line, int32_t col) {
    if (isnan(x) || x >= 9223372036854775808.0 || x < -9223372036854775808.0) {
        char num[64], text[128];
        float_repr(num, sizeof num, x);
        int n = snprintf(text, sizeof text, "Float %s does not fit in an Int", num);
        sg_panic(text, n, file, line, col);
    }
    return (int64_t)x;
}

// The integer types by their kind code: 0 is Int, 1 to 7 are Int8, Int16, Int32, UInt8, UInt16,
// UInt32 and UInt64 (the compiler's `Prim::kind_code`).
typedef struct {
    const char *name;
    int is_unsigned;
    long long lo;
    unsigned long long hi;
} int_kind;

static const int_kind INT_KINDS[8] = {
    {"Int", 0, INT64_MIN, INT64_MAX},
    {"Int8", 0, INT8_MIN, INT8_MAX},
    {"Int16", 0, INT16_MIN, INT16_MAX},
    {"Int32", 0, INT32_MIN, INT32_MAX},
    {"UInt8", 1, 0, UINT8_MAX},
    {"UInt16", 1, 0, UINT16_MAX},
    {"UInt32", 1, 0, UINT32_MAX},
    {"UInt64", 1, 0, UINT64_MAX},
};

static const int_kind *int_kind_of(int32_t kind) { return &INT_KINDS[kind >= 0 && kind < 8 ? kind : 0]; }

// An integer conversion whose value does not fit in the target type.
NORETURN void sg_panic_int_conv(int64_t v, int32_t src_unsigned, int32_t kind, const char *file, int32_t line, int32_t col) {
    const int_kind *k = int_kind_of(kind);
    char num[32], text[160];
    if (src_unsigned) snprintf(num, sizeof num, "%llu", (unsigned long long)v);
    else snprintf(num, sizeof num, "%lld", (long long)v);
    int n = snprintf(text, sizeof text, "%s does not fit in `%s` (%lld to %llu)", num, k->name, k->lo, k->hi);
    sg_panic(text, n, file, line, col);
}

// A float that does not fit in an integer type (the compiled code checks; this reports).
NORETURN void sg_panic_float_conv(double x, int32_t single, int32_t kind, const char *file, int32_t line, int32_t col) {
    const int_kind *k = int_kind_of(kind);
    char num[64], text[160];
    float_repr_n(num, sizeof num, x, single);
    int n = snprintf(text, sizeof text, "%s %s does not fit in `%s` (%lld to %llu)", single ? "Float32" : "Float", num, k->name, k->lo, k->hi);
    sg_panic(text, n, file, line, col);
}

// `pow` of a sized integer: the base is given sign- or zero-extended to 64 bits, and the result
// must fit in the type.
int64_t sg_num_pow(int64_t base, int64_t exp, int32_t kind, const char *file, int32_t line, int32_t col) {
    const int_kind *k = int_kind_of(kind);
    if (exp < 0) panicf(file, line, col, "negative exponent %lld in pow", (long long)exp, 0);
    char what[64];
    snprintf(what, sizeof what, "integer overflow in `pow` (%s)", k->name);
    if (k->is_unsigned) {
        uint64_t r = 1, b = (uint64_t)base;
        while (exp > 0) {
            if ((exp & 1) && (__builtin_mul_overflow(r, b, &r) || r > k->hi)) sg_panic(what, (int64_t)strlen(what), file, line, col);
            exp >>= 1;
            if (exp > 0 && (__builtin_mul_overflow(b, b, &b) || b > k->hi)) sg_panic(what, (int64_t)strlen(what), file, line, col);
        }
        return (int64_t)r;
    }
    int64_t r = 1, b = base;
    while (exp > 0) {
        if ((exp & 1) && (__builtin_mul_overflow(r, b, &r) || r < k->lo || r > (long long)k->hi)) sg_panic(what, (int64_t)strlen(what), file, line, col);
        exp >>= 1;
        if (exp > 0 && (__builtin_mul_overflow(b, b, &b) || b > (long long)k->hi)) sg_panic(what, (int64_t)strlen(what), file, line, col);
    }
    return r;
}

// ----- strings -----------------------------------------------------------------------------

static void str_reserve(sg_str *s, int64_t extra) {
    int64_t need = s->len + extra;
    if (s->cap > 0 && need <= s->cap) return;
    int64_t cap = s->cap > 0 ? s->cap : 16;
    while (cap < need) cap *= 2;
    if (s->cap > 0) {
        s->ptr = grow(s->ptr, cap);
    } else {
        uint8_t *p = sg_alloc(cap);
        if (s->len) memcpy(p, s->ptr, (size_t)s->len);
        s->ptr = p;
    }
    s->cap = cap;
}

void sg_str_drop(sg_str *s) {
    if (s->cap > 0) free(s->ptr);
    s->ptr = NULL;
    s->len = 0;
    s->cap = 0;
}

void sg_str_clone(sg_str *d, const sg_str *s) {
    if (s->cap == 0) {  // static data is shared, never freed
        *d = *s;
        return;
    }
    d->ptr = sg_alloc(s->len);
    if (s->len) memcpy(d->ptr, s->ptr, (size_t)s->len);
    d->len = s->len;
    d->cap = s->len > 0 ? s->len : 1;
}

void sg_str_append_raw(sg_str *s, const char *p, int64_t n) {
    if (n <= 0) return;
    str_reserve(s, n);
    memcpy(s->ptr + s->len, p, (size_t)n);
    s->len += n;
}

void sg_str_append(sg_str *s, const sg_str *t) {
    int64_t n = t->len;
    if (n == 0) return;
    if (s == t) {
        str_reserve(s, n);
        memcpy(s->ptr + s->len, s->ptr, (size_t)n);
        s->len += n;
        return;
    }
    str_reserve(s, n);
    memcpy(s->ptr + s->len, t->ptr, (size_t)n);
    s->len += n;
}

void sg_str_concat(sg_str *out, const sg_str *a, const sg_str *b) {
    int64_t n = a->len + b->len;
    sg_str r = {sg_alloc(n), 0, n > 0 ? n : 1};
    if (a->len) memcpy(r.ptr, a->ptr, (size_t)a->len);
    if (b->len) memcpy(r.ptr + a->len, b->ptr, (size_t)b->len);
    r.len = n;
    *out = r;
}

int8_t sg_str_eq(const sg_str *a, const sg_str *b) {
    return a->len == b->len && (a->len == 0 || memcmp(a->ptr, b->ptr, (size_t)a->len) == 0);
}

int32_t sg_str_cmp(const sg_str *a, const sg_str *b) {
    int64_t n = a->len < b->len ? a->len : b->len;
    int c = n ? memcmp(a->ptr, b->ptr, (size_t)n) : 0;
    if (c) return c < 0 ? -1 : 1;
    return a->len < b->len ? -1 : (a->len > b->len ? 1 : 0);
}

int64_t sg_str_byte(const sg_str *s, int64_t i, const char *file, int32_t line, int32_t col) {
    if (i < 0 || i >= s->len) panicf(file, line, col, "byte index %lld is out of range for a string of length %lld", (long long)i, (long long)s->len);
    return s->ptr[i];
}

static void str_from(sg_str *out, const uint8_t *p, int64_t n) {
    sg_str r = {NULL, 0, 0};
    if (n > 0) {
        r.ptr = sg_alloc(n);
        memcpy(r.ptr, p, (size_t)n);
        r.len = n;
        r.cap = n;
    }
    *out = r;
}

void sg_str_slice(sg_str *out, const sg_str *s, int64_t a, int64_t b, const char *file, int32_t line, int32_t col) {
    if (a < 0 || b < a || b > s->len) {
        char text[160];
        int n = snprintf(text, sizeof text, "slice %lld..%lld is out of range for a string of length %lld", (long long)a, (long long)b, (long long)s->len);
        sg_panic(text, n, file, line, col);
    }
    str_from(out, s->ptr + a, b - a);
}

static int64_t find_from(const sg_str *s, const sg_str *t, int64_t from) {
    if (t->len == 0) return from <= s->len ? from : -1;
    for (int64_t i = from; i + t->len <= s->len; i++) {
        if (s->ptr[i] == t->ptr[0] && memcmp(s->ptr + i, t->ptr, (size_t)t->len) == 0) return i;
    }
    return -1;
}

int64_t sg_str_find(const sg_str *s, const sg_str *t) { return find_from(s, t, 0); }
int8_t sg_str_contains(const sg_str *s, const sg_str *t) { return find_from(s, t, 0) >= 0; }
int8_t sg_str_starts_with(const sg_str *s, const sg_str *t) {
    return t->len <= s->len && (t->len == 0 || memcmp(s->ptr, t->ptr, (size_t)t->len) == 0);
}
int8_t sg_str_ends_with(const sg_str *s, const sg_str *t) {
    return t->len <= s->len && (t->len == 0 || memcmp(s->ptr + s->len - t->len, t->ptr, (size_t)t->len) == 0);
}

void sg_list_reserve(sg_list *l, int64_t extra, int64_t esize);

static void list_push_str(sg_list *l, const uint8_t *p, int64_t n) {
    sg_list_reserve(l, 1, (int64_t)sizeof(sg_str));
    str_from((sg_str *)(l->ptr) + l->len, p, n);
    l->len++;
}

void sg_str_split(sg_list *out, const sg_str *s, const sg_str *sep) {
    sg_list r = {NULL, 0, 0};
    if (sep->len == 0) {
        for (int64_t i = 0; i < s->len; i++) list_push_str(&r, s->ptr + i, 1);
        *out = r;
        return;
    }
    int64_t start = 0;
    for (;;) {
        int64_t at = find_from(s, sep, start);
        if (at < 0) break;
        list_push_str(&r, s->ptr + start, at - start);
        start = at + sep->len;
    }
    list_push_str(&r, s->ptr + start, s->len - start);
    *out = r;
}

void sg_str_lines(sg_list *out, const sg_str *s) {
    sg_list r = {NULL, 0, 0};
    int64_t start = 0;
    while (start < s->len) {
        int64_t end = start;
        while (end < s->len && s->ptr[end] != '\n') end++;
        int64_t stop = end;
        if (stop > start && s->ptr[stop - 1] == '\r') stop--;
        list_push_str(&r, s->ptr + start, stop - start);
        start = end + 1;
    }
    *out = r;
}

static int is_space(uint8_t c) { return c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\v' || c == '\f'; }

void sg_str_trim(sg_str *out, const sg_str *s) {
    int64_t a = 0, b = s->len;
    while (a < b && is_space(s->ptr[a])) a++;
    while (b > a && is_space(s->ptr[b - 1])) b--;
    str_from(out, s->ptr + a, b - a);
}

void sg_str_to_upper(sg_str *out, const sg_str *s) {
    str_from(out, s->ptr, s->len);
    for (int64_t i = 0; i < out->len; i++) if (out->ptr[i] >= 'a' && out->ptr[i] <= 'z') out->ptr[i] -= 32;
}

void sg_str_to_lower(sg_str *out, const sg_str *s) {
    str_from(out, s->ptr, s->len);
    for (int64_t i = 0; i < out->len; i++) if (out->ptr[i] >= 'A' && out->ptr[i] <= 'Z') out->ptr[i] += 32;
}

static int is_digit(uint8_t c) { return c >= '0' && c <= '9'; }

int8_t sg_str_parse_int(const sg_str *s, int64_t *out) {
    int64_t i = 0, n = s->len;
    int neg = 0;
    if (n == 0) return 0;
    if (s->ptr[0] == '+' || s->ptr[0] == '-') {
        neg = s->ptr[0] == '-';
        i = 1;
    }
    if (i == n) return 0;
    int64_t v = 0;
    for (; i < n; i++) {
        uint8_t c = s->ptr[i];
        if (c == '_' && i > 0 && i + 1 < n && is_digit((uint8_t)s->ptr[i - 1]) && is_digit((uint8_t)s->ptr[i + 1])) continue;
        if (c < '0' || c > '9') return 0;
        if (__builtin_mul_overflow(v, 10, &v)) return 0;
        if (neg ? __builtin_sub_overflow(v, (int64_t)(c - '0'), &v) : __builtin_add_overflow(v, (int64_t)(c - '0'), &v)) return 0;
    }
    *out = v;
    return 1;
}

static int ascii_ieq(const char *a, int64_t n, const char *b) {
    if (n != (int64_t)strlen(b)) return 0;
    for (int64_t i = 0; i < n; i++) {
        char c = a[i];
        if (c >= 'A' && c <= 'Z') c = (char)(c - 'A' + 'a');
        if (c != b[i]) return 0;
    }
    return 1;
}

// Decimal syntax only: [+-] (digits [. [digits]] | . digits) [(e|E) [+-] digits], or inf,
// infinity, nan in any letter case. No spaces, no `_`, no hexadecimal. The result is the nearest
// Float (strtod rounds correctly); out-of-range magnitudes become inf or 0.0.
int8_t sg_str_parse_float(const sg_str *s, double *out) {
    const char *p = s->ptr;
    int64_t n = s->len, i = 0;
    if (n == 0) return 0;
    int neg = 0;
    if (p[0] == '+' || p[0] == '-') {
        neg = p[0] == '-';
        i = 1;
    }
    if (ascii_ieq(p + i, n - i, "inf") || ascii_ieq(p + i, n - i, "infinity")) {
        *out = neg ? -INFINITY : INFINITY;
        return 1;
    }
    if (ascii_ieq(p + i, n - i, "nan")) {
        *out = NAN;
        return 1;
    }
    int64_t digits = 0;
    while (i < n && is_digit((uint8_t)p[i])) i++, digits++;
    if (i < n && p[i] == '.') {
        i++;
        while (i < n && is_digit((uint8_t)p[i])) i++, digits++;
    }
    if (digits == 0) return 0;
    if (i < n && (p[i] == 'e' || p[i] == 'E')) {
        i++;
        if (i < n && (p[i] == '+' || p[i] == '-')) i++;
        int64_t exp_digits = 0;
        while (i < n && is_digit((uint8_t)p[i])) i++, exp_digits++;
        if (exp_digits == 0) return 0;
    }
    if (i != n) return 0;
    char small[128];
    char *tmp = n < (int64_t)sizeof small ? small : (char *)sg_alloc(n + 1);
    memcpy(tmp, p, (size_t)n);
    tmp[n] = 0;
    *out = strtod(tmp, NULL);
    if (tmp != small) free(tmp);
    return 1;
}

void sg_str_repeat(sg_str *out, const sg_str *s, int64_t times, const char *file, int32_t line, int32_t col) {
    int64_t total;
    if (times < 0) panicf(file, line, col, "cannot repeat a string %lld times", (long long)times, 0);
    if (__builtin_mul_overflow(s->len, times, &total)) panicf(file, line, col, "repeated string would be too long", 0, 0);
    sg_str r = {NULL, 0, 0};
    if (total > 0) {
        r.ptr = sg_alloc(total);
        for (int64_t i = 0; i < times; i++) memcpy(r.ptr + i * s->len, s->ptr, (size_t)s->len);
        r.len = total;
        r.cap = total;
    }
    *out = r;
}

void sg_str_from_byte(sg_str *out, int64_t b, const char *file, int32_t line, int32_t col) {
    if (b < 0 || b > 255) panicf(file, line, col, "byte value %lld is out of range 0..=255", (long long)b, 0);
    uint8_t c = (uint8_t)b;
    str_from(out, &c, 1);
}

// ----- text formatting ---------------------------------------------------------------------

void sg_show_int(sg_str *buf, int64_t v) {
    char tmp[32];
    int n = snprintf(tmp, sizeof tmp, "%lld", (long long)v);
    sg_str_append_raw(buf, tmp, n);
}

void sg_show_uint(sg_str *buf, int64_t v) {
    char tmp[32];
    int n = snprintf(tmp, sizeof tmp, "%llu", (unsigned long long)(uint64_t)v);
    sg_str_append_raw(buf, tmp, n);
}

static int float_repr(char *out, size_t cap, double v) { return float_repr_n(out, cap, v, 0); }

// Shortest representation that reads back as the same double (or, with `single`, as the same
// single-precision float), in Python's repr style: positional notation for exponents from -4 to
// 15, otherwise scientific; integral values keep a ".0" so a Float never looks like an Int.
static int float_repr_n(char *out, size_t cap, double v, int single) {
    if (isnan(v)) return snprintf(out, cap, "NaN");
    if (isinf(v)) return snprintf(out, cap, v > 0 ? "inf" : "-inf");
    char e[48];
    int p;
    for (p = 1; p <= 17; p++) {
        snprintf(e, sizeof e, "%.*e", p - 1, v);
        if (single ? strtof(e, NULL) == (float)v : strtod(e, NULL) == v) break;
    }
    // e looks like "-d.ddde+XX"
    char digits[32];
    int nd = 0, i = 0, neg = 0;
    if (e[0] == '-') {
        neg = 1;
        i = 1;
    }
    for (; e[i] && e[i] != 'e'; i++)
        if (e[i] >= '0' && e[i] <= '9') digits[nd++] = e[i];
    int exp = atoi(e + i + 1);
    while (nd > 1 && digits[nd - 1] == '0') nd--;
    digits[nd] = 0;
    int k = 0;
    if (neg) out[k++] = '-';
    if (exp >= -4 && exp < 16) {
        if (exp >= 0) {
            for (int j = 0; j <= exp; j++) out[k++] = j < nd ? digits[j] : '0';
            out[k++] = '.';
            if (exp + 1 < nd)
                for (int j = exp + 1; j < nd; j++) out[k++] = digits[j];
            else
                out[k++] = '0';
        } else {
            out[k++] = '0';
            out[k++] = '.';
            for (int j = 0; j < -exp - 1; j++) out[k++] = '0';
            for (int j = 0; j < nd; j++) out[k++] = digits[j];
        }
        out[k] = 0;
        return k;
    }
    out[k++] = digits[0];
    if (nd > 1) {
        out[k++] = '.';
        for (int j = 1; j < nd; j++) out[k++] = digits[j];
    }
    k += snprintf(out + k, cap - (size_t)k, "e%c%02d", exp < 0 ? '-' : '+', exp < 0 ? -exp : exp);
    return k;
}

void sg_show_float(sg_str *buf, double v, int32_t mode) {
    char tmp[400];
    int n;
    if (mode >= 100) {
        if (isnan(v)) n = snprintf(tmp, sizeof tmp, "NaN");
        else if (isinf(v)) n = snprintf(tmp, sizeof tmp, v > 0 ? "inf" : "-inf");
        else n = snprintf(tmp, sizeof tmp, "%.*f", (int)(mode - 100), v);
    } else {
        n = float_repr(tmp, sizeof tmp, v);
    }
    sg_str_append_raw(buf, tmp, n);
}

void sg_show_float32(sg_str *buf, float v, int32_t mode) {
    char tmp[400];
    int n;
    if (mode >= 100) {
        if (isnan(v)) n = snprintf(tmp, sizeof tmp, "NaN");
        else if (isinf(v)) n = snprintf(tmp, sizeof tmp, v > 0 ? "inf" : "-inf");
        else n = snprintf(tmp, sizeof tmp, "%.*f", (int)(mode - 100), (double)v);
    } else {
        n = float_repr_n(tmp, sizeof tmp, (double)v, 1);
    }
    sg_str_append_raw(buf, tmp, n);
}

void sg_show_bool(sg_str *buf, int8_t v) {
    if (v) sg_str_append_raw(buf, "true", 4);
    else sg_str_append_raw(buf, "false", 5);
}

void sg_show_str(sg_str *buf, const sg_str *s, int32_t mode) {
    if (mode != 1) {
        sg_str_append(buf, s);
        return;
    }
    sg_str_append_raw(buf, "\"", 1);
    for (int64_t i = 0; i < s->len; i++) {
        uint8_t c = s->ptr[i];
        char tmp[16];
        switch (c) {
        case '"': sg_str_append_raw(buf, "\\\"", 2); break;
        case '\\': sg_str_append_raw(buf, "\\\\", 2); break;
        case '\n': sg_str_append_raw(buf, "\\n", 2); break;
        case '\t': sg_str_append_raw(buf, "\\t", 2); break;
        case '\r': sg_str_append_raw(buf, "\\r", 2); break;
        case 0: sg_str_append_raw(buf, "\\0", 2); break;
        default:
            if (c < 0x20 || c == 0x7f) {
                int n = snprintf(tmp, sizeof tmp, "\\u{%x}", c);
                sg_str_append_raw(buf, tmp, n);
            } else {
                sg_str_append_raw(buf, (const char *)&c, 1);
            }
        }
    }
    sg_str_append_raw(buf, "\"", 1);
}

void sg_show_list(sg_str *buf, const sg_list *l, int64_t esize, sg_show_fn show) {
    sg_str_append_raw(buf, "[", 1);
    for (int64_t i = 0; i < l->len; i++) {
        if (i) sg_str_append_raw(buf, ", ", 2);
        show(buf, l->ptr + i * esize, 1);
    }
    sg_str_append_raw(buf, "]", 1);
}

// ----- console, environment, clock ---------------------------------------------------------

void sg_print(const sg_str *s, int32_t newline, int32_t to_stderr) {
    FILE *f = to_stderr ? stderr : stdout;
    if (to_stderr) fflush(stdout);
    if (s->len) fwrite(s->ptr, 1, (size_t)s->len, f);
    if (newline) fputc('\n', f);
}

int8_t sg_read_line(sg_str *out) {
    fflush(stdout);
    sg_str r = {NULL, 0, 0};
    int c, any = 0;
    while ((c = fgetc(stdin)) != EOF) {
        any = 1;
        if (c == '\n') break;
        char ch = (char)c;
        sg_str_append_raw(&r, &ch, 1);
    }
    if (!any) {
        *out = r;
        return 0;
    }
    if (r.len && r.ptr[r.len - 1] == '\r') r.len--;
    *out = r;
    return 1;
}

// The test to run in a test executable: its index, from the first argument (-1 if missing).
int64_t sg_test_index(void) {
    if (g_argc < 2) return -1;
    char *end = NULL;
    long long v = strtoll(g_argv[1], &end, 10);
    if (end == g_argv[1] || *end) return -1;
    return (int64_t)v;
}

void sg_args(sg_list *out) {
    sg_list r = {NULL, 0, 0};
    for (int i = 1; i < g_argc; i++) list_push_str(&r, (const uint8_t *)g_argv[i], (int64_t)strlen(g_argv[i]));
    *out = r;
}

int64_t sg_clock_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

// ----- files -------------------------------------------------------------------------------
//
// Each function reports failure as a message naming the path and the operating system's reason,
// written to `err`; the compiled code turns it into an `Err`.

// "cannot <verb> `<path>`: <reason>", with control bytes in the path escaped as in debug form.
static void file_error(sg_str *err, const char *verb, const sg_str *path, const char *reason) {
    sg_str r = {NULL, 0, 0};
    sg_str_append_raw(&r, "cannot ", 7);
    sg_str_append_raw(&r, verb, (int64_t)strlen(verb));
    sg_str_append_raw(&r, " `", 2);
    for (int64_t i = 0; i < path->len && i < 1000; i++) {
        uint8_t c = path->ptr[i];
        char tmp[16];
        if (c == 0) sg_str_append_raw(&r, "\\0", 2);
        else if (c < 0x20 || c == 0x7f) sg_str_append_raw(&r, tmp, snprintf(tmp, sizeof tmp, "\\u{%x}", c));
        else sg_str_append_raw(&r, (const char *)&c, 1);
    }
    sg_str_append_raw(&r, "`: ", 3);
    sg_str_append_raw(&r, reason, (int64_t)strlen(reason));
    *err = r;
}

// A NUL-terminated copy of a path, or NULL (with `err` set) if the path cannot be one.
static char *c_path(const sg_str *path, sg_str *err, const char *verb) {
    if (path->len == 0) {
        file_error(err, verb, path, "the path is empty");
        return NULL;
    }
    if (memchr(path->ptr, 0, (size_t)path->len)) {
        file_error(err, verb, path, "the path contains a NUL byte");
        return NULL;
    }
    char *p = sg_alloc(path->len + 1);
    memcpy(p, path->ptr, (size_t)path->len);
    p[path->len] = 0;
    return p;
}

int8_t sg_read_file(sg_str *out, sg_str *err, const sg_str *path) {
    *out = (sg_str){NULL, 0, 0};
    *err = (sg_str){NULL, 0, 0};
    char *p = c_path(path, err, "read");
    if (!p) return 0;
    FILE *f = fopen(p, "rb");
    if (!f) {
        file_error(err, "read", path, strerror(errno));
        free(p);
        return 0;
    }
    struct stat st;
    if (fstat(fileno(f), &st) == 0 && S_ISDIR(st.st_mode)) {
        file_error(err, "read", path, "it is a directory");
        fclose(f);
        free(p);
        return 0;
    }
    sg_str r = {NULL, 0, 0};
    uint8_t chunk[65536];
    size_t n;
    while ((n = fread(chunk, 1, sizeof chunk, f)) > 0) sg_str_append_raw(&r, (const char *)chunk, (int64_t)n);
    int failed = ferror(f);
    int saved = errno;
    fclose(f);
    free(p);
    if (failed) {
        sg_str_drop(&r);
        file_error(err, "read", path, strerror(saved));
        return 0;
    }
    *out = r;
    return 1;
}

int8_t sg_write_file(sg_str *err, const sg_str *path, const sg_str *text, int32_t append) {
    *err = (sg_str){NULL, 0, 0};
    const char *verb = append ? "append to" : "write";
    char *p = c_path(path, err, verb);
    if (!p) return 0;
    FILE *f = fopen(p, append ? "ab" : "wb");
    free(p);
    if (!f) {
        file_error(err, verb, path, strerror(errno));
        return 0;
    }
    int ok = text->len == 0 || fwrite(text->ptr, 1, (size_t)text->len, f) == (size_t)text->len;
    int saved = errno;
    if (fclose(f) != 0 && ok) {
        ok = 0;
        saved = errno;
    }
    if (!ok) {
        file_error(err, verb, path, strerror(saved));
        return 0;
    }
    return 1;
}

int8_t sg_delete_file(sg_str *err, const sg_str *path) {
    *err = (sg_str){NULL, 0, 0};
    char *p = c_path(path, err, "delete");
    if (!p) return 0;
    int r = unlink(p);
    int saved = errno;
    free(p);
    if (r != 0) {
        file_error(err, "delete", path, saved == EISDIR || saved == EPERM ? "it is a directory or not permitted" : strerror(saved));
        return 0;
    }
    return 1;
}

int8_t sg_file_exists(const sg_str *path) {
    sg_str err = {NULL, 0, 0};
    char *p = c_path(path, &err, "check");
    sg_str_drop(&err);
    if (!p) return 0;
    struct stat st;
    int r = stat(p, &st);
    free(p);
    return r == 0;
}

int8_t sg_create_dir(sg_str *err, const sg_str *path) {
    *err = (sg_str){NULL, 0, 0};
    char *p = c_path(path, err, "create directory");
    if (!p) return 0;
    int r = mkdir(p, 0777);
    int saved = errno;
    free(p);
    if (r != 0) {
        file_error(err, "create directory", path, strerror(saved));
        return 0;
    }
    return 1;
}

static int compare_names(const void *a, const void *b) {
    const sg_str *x = a, *y = b;
    int64_t n = x->len < y->len ? x->len : y->len;
    int c = n ? memcmp(x->ptr, y->ptr, (size_t)n) : 0;
    if (c) return c;
    return (x->len > y->len) - (x->len < y->len);
}

// The names in a directory, without `.` and `..`, sorted by bytes so the order never depends on
// the file system.
int8_t sg_list_dir(sg_list *out, sg_str *err, const sg_str *path) {
    *out = (sg_list){NULL, 0, 0};
    *err = (sg_str){NULL, 0, 0};
    char *p = c_path(path, err, "list");
    if (!p) return 0;
    DIR *d = opendir(p);
    int saved = errno;
    free(p);
    if (!d) {
        file_error(err, "list", path, strerror(saved));
        return 0;
    }
    sg_list r = {NULL, 0, 0};
    struct dirent *e;
    while ((e = readdir(d)) != NULL) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
        list_push_str(&r, (const uint8_t *)e->d_name, (int64_t)strlen(e->d_name));
    }
    closedir(d);
    if (r.len > 1) qsort(r.ptr, (size_t)r.len, sizeof(sg_str), compare_names);
    *out = r;
    return 1;
}

// ----- lists -------------------------------------------------------------------------------

void sg_list_init(sg_list *l, int64_t n, int64_t esize) {
    l->ptr = n ? sg_alloc(n * esize) : NULL;
    l->len = n;
    l->cap = n;
}

void sg_list_with_capacity(sg_list *l, int64_t n, int64_t esize, const char *file, int32_t line, int32_t col) {
    if (n < 0) panicf(file, line, col, "negative list capacity %lld", (long long)n, 0);
    l->ptr = n ? sg_alloc(n * esize) : NULL;
    l->len = 0;
    l->cap = n;
}

void sg_list_filled(sg_list *l, int64_t n, const void *x, int64_t esize, sg_clone_fn clone, const char *file, int32_t line, int32_t col) {
    if (n < 0) panicf(file, line, col, "cannot create a list of %lld values", (long long)n, 0);
    sg_list_init(l, n, esize);
    for (int64_t i = 0; i < n; i++) {
        if (clone) clone(l->ptr + i * esize, x);
        else memcpy(l->ptr + i * esize, x, (size_t)esize);
    }
}

void sg_list_reserve(sg_list *l, int64_t extra, int64_t esize) {
    int64_t need = l->len + extra;
    if (need <= l->cap) return;
    int64_t cap = l->cap * 2;
    if (cap < 4) cap = 4;
    if (cap < need) cap = need;
    l->ptr = grow(l->ptr, cap * esize);
    l->cap = cap;
}

void *sg_list_insert_slot(sg_list *l, int64_t i, int64_t esize, const char *file, int32_t line, int32_t col) {
    if (i < 0 || i > l->len) panicf(file, line, col, "insertion index %lld is out of range for a list of length %lld", (long long)i, (long long)l->len);
    sg_list_reserve(l, 1, esize);
    memmove(l->ptr + (i + 1) * esize, l->ptr + i * esize, (size_t)((l->len - i) * esize));
    l->len++;
    return l->ptr + i * esize;
}

void sg_list_remove_slot(sg_list *l, int64_t i, void *out, int64_t esize, const char *file, int32_t line, int32_t col) {
    if (i < 0 || i >= l->len) panicf(file, line, col, "removal index %lld is out of range for a list of length %lld", (long long)i, (long long)l->len);
    memcpy(out, l->ptr + i * esize, (size_t)esize);
    memmove(l->ptr + i * esize, l->ptr + (i + 1) * esize, (size_t)((l->len - i - 1) * esize));
    l->len--;
}

void sg_list_clear(sg_list *l, int64_t esize, sg_drop_fn drop) {
    if (drop)
        for (int64_t i = 0; i < l->len; i++) drop(l->ptr + i * esize);
    l->len = 0;
}

void sg_list_free(sg_list *l) {
    free(l->ptr);
    l->ptr = NULL;
    l->len = 0;
    l->cap = 0;
}

void sg_list_clone(sg_list *d, const sg_list *s, int64_t esize, sg_clone_fn clone) {
    sg_list_init(d, s->len, esize);
    if (clone) {
        for (int64_t i = 0; i < s->len; i++) clone(d->ptr + i * esize, s->ptr + i * esize);
    } else if (s->len) {
        memcpy(d->ptr, s->ptr, (size_t)(s->len * esize));
    }
}

int8_t sg_list_eq(const sg_list *a, const sg_list *b, int64_t esize, sg_eq_fn eq) {
    if (a->len != b->len) return 0;
    for (int64_t i = 0; i < a->len; i++)
        if (!eq(a->ptr + i * esize, b->ptr + i * esize)) return 0;
    return 1;
}

int64_t sg_list_index_of(const sg_list *l, const void *x, int64_t esize, sg_eq_fn eq) {
    for (int64_t i = 0; i < l->len; i++)
        if (eq(l->ptr + i * esize, x)) return i;
    return -1;
}

void sg_list_reverse(sg_list *l, int64_t esize) {
    uint8_t tmp[256];
    uint8_t *t = esize <= 256 ? tmp : sg_alloc(esize);
    for (int64_t i = 0, j = l->len - 1; i < j; i++, j--) {
        memcpy(t, l->ptr + i * esize, (size_t)esize);
        memcpy(l->ptr + i * esize, l->ptr + j * esize, (size_t)esize);
        memcpy(l->ptr + j * esize, t, (size_t)esize);
    }
    if (t != tmp) free(t);
}

void sg_list_swap(sg_list *l, int64_t i, int64_t j, int64_t esize, const char *file, int32_t line, int32_t col) {
    if (i < 0 || i >= l->len) sg_panic_index(i, l->len, file, line, col);
    if (j < 0 || j >= l->len) sg_panic_index(j, l->len, file, line, col);
    if (i == j) return;
    uint8_t tmp[256];
    uint8_t *t = esize <= 256 ? tmp : sg_alloc(esize);
    memcpy(t, l->ptr + i * esize, (size_t)esize);
    memcpy(l->ptr + i * esize, l->ptr + j * esize, (size_t)esize);
    memcpy(l->ptr + j * esize, t, (size_t)esize);
    if (t != tmp) free(t);
}

// Stable bottom-up merge sort, so equal elements keep their order on every platform.
void sg_list_sort(sg_list *l, int64_t esize, sg_cmp_fn cmp) {
    int64_t n = l->len;
    if (n < 2) return;
    uint8_t *a = l->ptr, *b = sg_alloc(n * esize);
    for (int64_t width = 1; width < n; width *= 2) {
        for (int64_t lo = 0; lo < n; lo += 2 * width) {
            int64_t mid = lo + width < n ? lo + width : n;
            int64_t hi = lo + 2 * width < n ? lo + 2 * width : n;
            int64_t i = lo, j = mid, k = lo;
            while (i < mid && j < hi) {
                if (cmp(a + j * esize, a + i * esize) < 0) memcpy(b + (k++) * esize, a + (j++) * esize, (size_t)esize);
                else memcpy(b + (k++) * esize, a + (i++) * esize, (size_t)esize);
            }
            if (i < mid) memcpy(b + k * esize, a + i * esize, (size_t)((mid - i) * esize)), k += mid - i;
            if (j < hi) memcpy(b + k * esize, a + j * esize, (size_t)((hi - j) * esize));
        }
        uint8_t *t = a;
        a = b;
        b = t;
    }
    if (a != l->ptr) {
        memcpy(l->ptr, a, (size_t)(n * esize));
        free(a);
    } else {
        free(b);
    }
}

void sg_list_join(sg_str *out, const sg_list *l, const sg_str *sep) {
    sg_str r = {NULL, 0, 0};
    const sg_str *items = (const sg_str *)l->ptr;
    for (int64_t i = 0; i < l->len; i++) {
        if (i) sg_str_append(&r, sep);
        sg_str_append(&r, &items[i]);
    }
    *out = r;
}

// ----- entry -------------------------------------------------------------------------------

extern int32_t sigra_main(void);

int main(int argc, char **argv) {
    g_argc = argc;
    g_argv = argv;
    static char outbuf[1 << 16];
    setvbuf(stdout, outbuf, isatty(1) ? _IOLBF : _IOFBF, sizeof outbuf);
    int32_t r = sigra_main();
    fflush(stdout);
    return r;
}
