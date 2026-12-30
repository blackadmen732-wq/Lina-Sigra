// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//
// The Lina Sigra runtime: the small amount of C that every compiled Sigra program links.
//
// Strings and lists are { ptr, len, cap }. A string with cap == 0 does not own its bytes
// (string literals live in static memory); it is copied the first time it is changed.
// Panics print a message with the Sigra source location and exit with status 101.
// Generated code calls these functions with pointers and scalars only.

#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <math.h>
#include <netdb.h>
#include <netinet/in.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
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
typedef uint64_t (*sg_hash_fn)(const void *);

// A map (or set: a map without values). Entries live in an array in insertion order; each is
// the key's hash, the key and the value, every part padded to 8 bytes. `slots` is an
// open-addressed index into the array (0: empty, otherwise entry number + 1), with at least twice
// as many slots as entries, so probing always ends. A removed entry keeps its slot, with the hash
// DELETED, until the array is compacted. All zeros is the empty map.
typedef struct {
    uint8_t *entries;
    int64_t len;  // live entries
    int64_t used; // entries used in the array, live or removed
    int64_t cap;  // entries the array can hold
    int64_t *slots;
    int64_t nslots;
} sg_map;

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

// ----- O(1) size-classed slab pool for recursive boxes & small strings ---------------------
// Size classes: 16, 24, 32, 48, 64, 96, 128, 256 bytes.
// Exposed globals `sg_slab_heads` and `sg_slab_live` let generated LLVM IR pop/push inline in
// 3 instructions with zero function call overhead. On normal process exit, every class whose
// live count returned to 0 frees all its 64 KiB backing slabs so valgrind sees zero leaks; any
// class with a real leak (live > 0) stays unfreed so valgrind still detects leaks.
#define SG_SLAB_CLASSES 8
#define SG_SLAB_CHUNK_BYTES (64 * 1024)

static const int64_t SG_SLAB_SIZES[SG_SLAB_CLASSES] = {16, 24, 32, 48, 64, 96, 128, 256};

typedef struct sg_slab_chunk {
    struct sg_slab_chunk *next;
} sg_slab_chunk;

void *sg_slab_heads[SG_SLAB_CLASSES] = {0};
int64_t sg_slab_live[SG_SLAB_CLASSES] = {0};
static sg_slab_chunk *sg_slab_chunks[SG_SLAB_CLASSES] = {0};
static int sg_slab_atexit_registered = 0;

static void sg_slab_cleanup(void) {
    for (int c = 0; c < SG_SLAB_CLASSES; c++) {
        if (sg_slab_live[c] != 0) continue; // preserve real leaks for valgrind
        sg_slab_chunk *ch = sg_slab_chunks[c];
        while (ch) {
            sg_slab_chunk *next = ch->next;
            free(ch);
            ch = next;
        }
        sg_slab_chunks[c] = NULL;
        sg_slab_heads[c] = NULL;
    }
}

void *sg_slab_refill(int32_t cls) {
    if (!sg_slab_atexit_registered) {
        sg_slab_atexit_registered = 1;
        atexit(sg_slab_cleanup);
    }
    int64_t sz = SG_SLAB_SIZES[cls];
    size_t hdr = 16; // 16-byte aligned chunk header
    int64_t count = (SG_SLAB_CHUNK_BYTES - (int64_t)hdr) / sz;
    uint8_t *raw = (uint8_t *)malloc(SG_SLAB_CHUNK_BYTES);
    if (!raw) out_of_memory();
    sg_slab_chunk *ch = (sg_slab_chunk *)raw;
    ch->next = sg_slab_chunks[cls];
    sg_slab_chunks[cls] = ch;
    uint8_t *base = raw + hdr;
    // Link slots 1..count-1 onto the freelist and return slot 0 directly.
    void *head = sg_slab_heads[cls];
    for (int64_t i = count - 1; i >= 1; i--) {
        void *slot = base + i * sz;
        *(void **)slot = head;
        head = slot;
    }
    sg_slab_heads[cls] = head;
    sg_slab_live[cls]++;
    return base;
}

static inline int32_t sg_slab_class_for(int64_t sz) {
    if (sz <= 16) return 0;
    if (sz <= 24) return 1;
    if (sz <= 32) return 2;
    if (sz <= 48) return 3;
    if (sz <= 64) return 4;
    if (sz <= 96) return 5;
    if (sz <= 128) return 6;
    if (sz <= 256) return 7;
    return -1;
}

static inline void *sg_slab_alloc_small(int32_t cls) {
    void *p = sg_slab_heads[cls];
    if (__builtin_expect(p != NULL, 1)) {
        sg_slab_heads[cls] = *(void **)p;
        sg_slab_live[cls]++;
        return p;
    }
    return sg_slab_refill(cls);
}

static inline void sg_slab_free_small(void *p, int32_t cls) {
    *(void **)p = sg_slab_heads[cls];
    sg_slab_heads[cls] = p;
    sg_slab_live[cls]--;
}

void *sg_box_alloc(int64_t size) {
    int32_t cls = sg_slab_class_for(size);
    if (cls >= 0) return sg_slab_alloc_small(cls);
    return sg_alloc(size);
}

void sg_box_free(void *p, int64_t size) {
    if (!p) return;
    int32_t cls = sg_slab_class_for(size);
    if (cls >= 0) {
        sg_slab_free_small(p, cls);
        return;
    }
    free(p);
}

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

// Strings use `cap == 0` for static literals, `cap > 0` for malloc-owned buffers, and
// `cap < 0` for O(1) slab-backed small strings (slab class = `-cap - 1`).
static void str_reserve(sg_str *s, int64_t extra) {
    int64_t need = s->len + extra;
    if (s->cap > 0 && need <= s->cap) return;
    if (s->cap < 0) {
        int32_t old_cls = (int32_t)(-s->cap - 1);
        if (need <= SG_SLAB_SIZES[old_cls]) return;
        int64_t cap = SG_SLAB_SIZES[old_cls] * 2;
        while (cap < need) cap *= 2;
        uint8_t *p = sg_alloc(cap);
        if (s->len) memcpy(p, s->ptr, (size_t)s->len);
        sg_slab_free_small(s->ptr, old_cls);
        s->ptr = p;
        s->cap = cap;
        return;
    }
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
    if (s->cap > 0) {
        free(s->ptr);
    } else if (s->cap < 0) {
        sg_slab_free_small(s->ptr, (int32_t)(-s->cap - 1));
    }
    s->ptr = NULL;
    s->len = 0;
    s->cap = 0;
}

static inline void str_alloc_owned(sg_str *out, int64_t n) {
    if (n <= 0) {
        out->ptr = NULL;
        out->len = 0;
        out->cap = 0;
        return;
    }
    if (n <= 64) {
        int32_t cls = sg_slab_class_for(n);
        out->ptr = (uint8_t *)sg_slab_alloc_small(cls);
        out->len = n;
        out->cap = -(int64_t)(cls + 1);
        return;
    }
    out->ptr = (uint8_t *)sg_alloc(n);
    out->len = n;
    out->cap = n;
}

void sg_str_clone(sg_str *d, const sg_str *s) {
    if (s->cap == 0) {  // static data is shared, never freed
        *d = *s;
        return;
    }
    str_alloc_owned(d, s->len);
    if (s->len) memcpy(d->ptr, s->ptr, (size_t)s->len);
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
    sg_str r;
    str_alloc_owned(&r, n);
    if (a->len) memcpy(r.ptr, a->ptr, (size_t)a->len);
    if (b->len) memcpy(r.ptr + a->len, b->ptr, (size_t)b->len);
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

static inline void str_from(sg_str *out, const uint8_t *p, int64_t n) {
    sg_str r;
    str_alloc_owned(&r, n);
    if (n > 0) memcpy(r.ptr, p, (size_t)n);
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
    if (from + t->len > s->len) return -1;
    if (t->len == 1) {
        const uint8_t *hit = (const uint8_t *)memchr(s->ptr + from, t->ptr[0], (size_t)(s->len - from));
        return hit ? (int64_t)(hit - s->ptr) : -1;
    }
    const uint8_t first = t->ptr[0];
    int64_t limit = s->len - t->len;
    const uint8_t *cur = s->ptr + from;
    const uint8_t *end = s->ptr + limit + 1;
    while (cur < end) {
        const uint8_t *hit = (const uint8_t *)memchr(cur, first, (size_t)(end - cur));
        if (!hit) return -1;
        if (memcmp(hit, t->ptr, (size_t)t->len) == 0) return (int64_t)(hit - s->ptr);
        cur = hit + 1;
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

static inline void list_push_str(sg_list *l, const uint8_t *p, int64_t n) {
    if (__builtin_expect(l->len == l->cap, 0)) sg_list_reserve(l, 1, (int64_t)sizeof(sg_str));
    str_from((sg_str *)(l->ptr) + l->len, p, n);
    l->len++;
}

void sg_str_split(sg_list *out, const sg_str *s, const sg_str *sep) {
    sg_list r = {NULL, 0, 0};
    if (sep->len == 0) {
        if (s->len > 0) sg_list_reserve(&r, s->len, (int64_t)sizeof(sg_str));
        for (int64_t i = 0; i < s->len; i++) list_push_str(&r, s->ptr + i, 1);
        *out = r;
        return;
    }
    if (sep->len == 1) {
        uint8_t delim = sep->ptr[0];
        // Pre-count tokens with SIMD memchr so the list buffer allocates exactly once.
        int64_t count = 1;
        const uint8_t *p = s->ptr;
        const uint8_t *end = s->ptr + s->len;
        while (p < end) {
            const uint8_t *hit = (const uint8_t *)memchr(p, delim, (size_t)(end - p));
            if (!hit) break;
            count++;
            p = hit + 1;
        }
        r.ptr = (uint8_t *)sg_alloc(count * (int64_t)sizeof(sg_str));
        r.cap = count;
        r.len = count;
        sg_str *dst = (sg_str *)r.ptr;
        p = s->ptr;
        for (int64_t idx = 0; idx < count - 1; idx++) {
            const uint8_t *hit = (const uint8_t *)memchr(p, delim, (size_t)(end - p));
            str_from(dst + idx, p, (int64_t)(hit - p));
            p = hit + 1;
        }
        str_from(dst + (count - 1), p, (int64_t)(end - p));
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

void sg_str_split_whitespace(sg_list *out, const sg_str *s) {
    sg_list r = {NULL, 0, 0};
    int64_t i = 0;
    while (i < s->len) {
        while (i < s->len && is_space(s->ptr[i])) i++;
        int64_t start = i;
        while (i < s->len && !is_space(s->ptr[i])) i++;
        if (i > start) list_push_str(&r, s->ptr + start, i - start);
    }
    *out = r;
}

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
    const uint8_t *p = s->ptr;
    if (p[0] == '+' || p[0] == '-') {
        neg = p[0] == '-';
        i = 1;
    }
    if (i == n) return 0;
    // Fast path: 1..18 pure ASCII digits always fit in signed 64-bit without overflow.
    if (n - i <= 18) {
        int64_t v = 0;
        int64_t j = i;
        int has_sep = 0;
        for (; j < n; j++) {
            uint8_t d = (uint8_t)(p[j] - '0');
            if (__builtin_expect(d > 9, 0)) {
                if (p[j] == '_') {
                    has_sep = 1;
                    break;
                }
                return 0;
            }
            v = v * 10 + (int64_t)d;
        }
        if (__builtin_expect(!has_sep, 1)) {
            *out = neg ? -v : v;
            return 1;
        }
    }
    int64_t v = 0;
    for (; i < n; i++) {
        uint8_t c = p[i];
        if (c == '_' && i > 0 && i + 1 < n && is_digit(p[i - 1]) && is_digit(p[i + 1])) continue;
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
    const char *p = (const char *)s->ptr;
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

// `s.replace(from, to)`: every non-overlapping `from`, left to right, becomes `to`. An empty
// `from` matches before each byte and at the end, as in Rust and Python.
void sg_str_replace(sg_str *out, const sg_str *s, const sg_str *from, const sg_str *to) {
    sg_str r = {NULL, 0, 0};
    int64_t i = 0;
    if (from->len == 0) {
        for (; i < s->len; i++) {
            sg_str_append(&r, to);
            sg_str_append_raw(&r, (const char *)s->ptr + i, 1);
        }
        sg_str_append(&r, to);
        *out = r;
        return;
    }
    while (i < s->len) {
        if (i + from->len <= s->len && memcmp(s->ptr + i, from->ptr, (size_t)from->len) == 0) {
            sg_str_append(&r, to);
            i += from->len;
        } else {
            int64_t j = i + 1;
            while (j < s->len && s->ptr[j] != from->ptr[0]) j++;
            sg_str_append_raw(&r, (const char *)s->ptr + i, j - i);
            i = j;
        }
    }
    *out = r;
}

void sg_str_from_byte(sg_str *out, int64_t b, const char *file, int32_t line, int32_t col) {
    if (b < 0 || b > 255) panicf(file, line, col, "byte value %lld is out of range 0..=255", (long long)b, 0);
    uint8_t c = (uint8_t)b;
    str_from(out, &c, 1);
}

// A string with room for `n` bytes before it needs to grow: building text with `push` and `+=`.
void sg_str_with_capacity(sg_str *out, int64_t n, const char *file, int32_t line, int32_t col) {
    if (n < 0) panicf(file, line, col, "negative string capacity %lld", (long long)n, 0);
    *out = (sg_str){n ? sg_alloc(n) : NULL, 0, n};
}

void sg_str_push_byte(sg_str *s, int64_t b, const char *file, int32_t line, int32_t col) {
    if (b < 0 || b > 255) panicf(file, line, col, "byte value %lld is out of range 0..=255", (long long)b, 0);
    char c = (char)(uint8_t)b;
    sg_str_append_raw(s, &c, 1);
}

// ----- text formatting ---------------------------------------------------------------------

// The decimal digits of `v`, written backwards ending at `end`; returns where they start.
// Processes two digits per division using a 200-byte lookup table.
static char *u64_digits(char *end, uint64_t v) {
    static const char PAIRS[201] =
        "0001020304050607080910111213141516171819"
        "2021222324252627282930313233343536373839"
        "4041424344454647484950515253545556575859"
        "6061626364656667686970717273747576777879"
        "8081828384858687888990919293949596979899";
    char *p = end;
    while (v >= 100) {
        uint64_t q = v / 100;
        uint64_t r = (v - q * 100) * 2;
        v = q;
        *--p = PAIRS[r + 1];
        *--p = PAIRS[r];
    }
    if (v >= 10) {
        uint64_t r = v * 2;
        *--p = PAIRS[r + 1];
        *--p = PAIRS[r];
    } else {
        *--p = (char)('0' + v);
    }
    return p;
}

void sg_show_int(sg_str *buf, int64_t v) {
    char tmp[24];
    char *end = tmp + sizeof tmp;
    char *p = u64_digits(end, v < 0 ? 0 - (uint64_t)v : (uint64_t)v);
    if (v < 0) *--p = '-';
    sg_str_append_raw(buf, p, end - p);
}

void sg_show_uint(sg_str *buf, int64_t v) {
    char tmp[24];
    char *end = tmp + sizeof tmp;
    char *p = u64_digits(end, (uint64_t)v);
    sg_str_append_raw(buf, p, end - p);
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

// The value of an environment variable; a name that cannot be one (empty, or containing `=` or a
// NUL byte) is never set.
int8_t sg_env_var(sg_str *out, const sg_str *name) {
    *out = (sg_str){NULL, 0, 0};
    if (name->len == 0 || memchr(name->ptr, 0, (size_t)name->len) || memchr(name->ptr, '=', (size_t)name->len)) return 0;
    char *n = sg_alloc(name->len + 1);
    memcpy(n, name->ptr, (size_t)name->len);
    n[name->len] = 0;
    const char *v = getenv(n);
    sg_free(n);
    if (!v) return 0;
    str_from(out, (const uint8_t *)v, (int64_t)strlen(v));
    return 1;
}

// The wall clock: nanoseconds since 1970-01-01T00:00:00Z (Unix time, no leap seconds).
int64_t sg_unix_time_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

int64_t sg_clock_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

// ----- Sigra Bridge ------------------------------------------------------------------------

// A string passed to C: a NUL-terminated copy, freed after the call.
char *sg_c_string(const sg_str *s, const char *file, int32_t line, int32_t col) {
    if (s->len && memchr(s->ptr, 0, (size_t)s->len)) {
        const char *msg = "a string passed to a foreign function contains a NUL byte, which would end it early";
        sg_panic(msg, (int64_t)strlen(msg), file, line, col);
    }
    char *c = sg_alloc(s->len + 1);
    if (s->len) memcpy(c, s->ptr, (size_t)s->len);
    c[s->len] = 0;
    return c;
}

// A C string returned by foreign function `fn`, copied into a new String. The C string is not
// freed: it belongs to the foreign code. A null pointer is a panic (declare the result as
// `Option<String>` when null means "nothing").
void sg_str_from_c(sg_str *out, const char *c, const char *fn, int64_t fnlen, const char *file, int32_t line, int32_t col) {
    if (!c) {
        sg_str msg = {NULL, 0, 0};
        sg_str_append_raw(&msg, "foreign function `", 18);
        sg_str_append_raw(&msg, fn, fnlen);
        const char *rest = "` returned a null string; declare its result as `Option<String>` if null means nothing";
        sg_str_append_raw(&msg, rest, (int64_t)strlen(rest));
        sg_panic((const char *)msg.ptr, msg.len, file, line, col);
    }
    str_from(out, (const uint8_t *)c, (int64_t)strlen(c));
}

// `Ptr(0x...)`, or `Ptr(null)`.
void sg_show_ptr(sg_str *buf, const void *p) {
    char tmp[48];
    int n = p ? snprintf(tmp, sizeof tmp, "Ptr(%p)", p) : snprintf(tmp, sizeof tmp, "Ptr(null)");
    sg_str_append_raw(buf, tmp, n);
}

// A C function pointer (`extern "C" fn(...)`) prints as its address.
// A Sigra function value prints as `fn`, the same in every run.
void sg_show_fnvalue(sg_str *buf) {
    sg_str_append_raw(buf, "fn", 2);
}

void sg_show_fnptr(sg_str *buf, const void *f) {
    char tmp[48];
    int n = f ? snprintf(tmp, sizeof tmp, "fn(%p)", f) : snprintf(tmp, sizeof tmp, "fn(null)");
    sg_str_append_raw(buf, tmp, n);
}

// `p.read_string()`: the NUL-terminated bytes at `p`, copied into a new String.
void sg_str_from_cptr(sg_str *out, const char *p, const char *file, int32_t line, int32_t col) {
    if (!p) {
        const char *msg = "`read_string` on a null pointer";
        sg_panic(msg, (int64_t)strlen(msg), file, line, col);
    }
    str_from(out, (const uint8_t *)p, (int64_t)strlen(p));
}

// ----- maps and sets -------------------------------------------------------------------------
//
// Keys are found by hash and equality. A NULL hash or equality function means the key is an
// integer (or Bool) compared byte by byte. Hashes go through a finalizer, so glue functions may
// return raw values. Hashing is deterministic: the same program builds the same table.

#define DELETED UINT64_MAX

static uint64_t mix64(uint64_t x) {
    x ^= x >> 33;
    x *= 0xff51afd7ed558ccdULL;
    x ^= x >> 33;
    x *= 0xc4ceb9fe1a85ec53ULL;
    x ^= x >> 33;
    return x;
}

uint64_t sg_bytes_hash(const uint8_t *p, int64_t n) {
    uint64_t h = 0xcbf29ce484222325ULL;
    for (int64_t i = 0; i < n; i++) h = (h ^ p[i]) * 0x100000001b3ULL;
    return h;
}

uint64_t sg_str_hash(const sg_str *s) { return sg_bytes_hash(s->ptr, s->len); }

static int64_t pad8(int64_t n) { return (n + 7) & ~(int64_t)7; }
static int64_t entry_size(int64_t ks, int64_t vs) { return 8 + pad8(ks) + pad8(vs); }
static uint8_t *entry_at(const sg_map *m, int64_t i, int64_t es) { return m->entries + i * es; }
static uint64_t *entry_hash(uint8_t *e) { return (uint64_t *)e; }
static uint8_t *entry_key(uint8_t *e) { return e + 8; }
static uint8_t *entry_val(uint8_t *e, int64_t ks) { return e + 8 + pad8(ks); }

static uint64_t key_hash(const void *key, sg_hash_fn hash, int64_t ks) {
    uint64_t h = mix64(hash ? hash(key) : sg_bytes_hash(key, ks));
    return h == DELETED ? DELETED - 1 : h;
}

static int keys_equal(const void *a, const void *b, sg_eq_fn eq, int64_t ks) { return eq ? eq(a, b) != 0 : memcmp(a, b, (size_t)ks) == 0; }

// The entry holding `key`, or -1; `slot` gets the slot it is in, or the empty slot that ends the
// probe (where a new entry would go).
static int64_t map_find(const sg_map *m, const void *key, uint64_t h, sg_eq_fn eq, int64_t ks, int64_t es, int64_t *slot) {
    *slot = -1;
    if (m->nslots == 0) return -1;
    uint64_t mask = (uint64_t)m->nslots - 1;
    for (uint64_t i = h & mask;; i = (i + 1) & mask) {
        int64_t s = m->slots[i];
        if (s == 0) {
            *slot = (int64_t)i;
            return -1;
        }
        uint8_t *e = entry_at(m, s - 1, es);
        if (*entry_hash(e) == h && keys_equal(entry_key(e), key, eq, ks)) {
            *slot = (int64_t)i;
            return s - 1;
        }
    }
}

static void map_reindex(sg_map *m, int64_t es) {
    memset(m->slots, 0, (size_t)m->nslots * sizeof(int64_t));
    uint64_t mask = (uint64_t)m->nslots - 1;
    for (int64_t j = 0; j < m->used; j++) {
        uint64_t i = *entry_hash(entry_at(m, j, es)) & mask;
        while (m->slots[i]) i = (i + 1) & mask;
        m->slots[i] = j + 1;
    }
}

// Make room for one more entry: drop removed entries, growing the array if it is more than half
// live, and rebuild the index.
static void map_make_room(sg_map *m, int64_t es) {
    int64_t cap = m->cap;
    if (cap == 0) cap = 8;
    else if (m->len * 2 >= m->cap) cap = m->cap * 2;
    uint8_t *entries = cap == m->cap ? m->entries : sg_alloc(cap * es);
    int64_t j = 0;
    for (int64_t i = 0; i < m->used; i++) {
        uint8_t *e = entry_at(m, i, es);
        if (*entry_hash(e) == DELETED) continue;
        if (entries + j * es != e) memmove(entries + j * es, e, (size_t)es);
        j++;
    }
    if (entries != m->entries) sg_free(m->entries);
    m->entries = entries;
    m->used = j;
    if (cap != m->cap) {
        sg_free(m->slots);
        m->nslots = cap * 2;
        m->slots = sg_alloc(m->nslots * (int64_t)sizeof(int64_t));
        m->cap = cap;
    }
    map_reindex(m, es);
}

// Insert `key` (and `val`, unless this is a set), taking ownership of both. If the key is
// already there, its value is moved to `old` and replaced, the new key is dropped, and 1 is
// returned; otherwise the entry is added at the end and 0 is returned.
int8_t sg_map_insert(sg_map *m, void *key, void *val, sg_hash_fn hash, sg_eq_fn eq, sg_drop_fn kdrop, int64_t ks, int64_t vs, void *old) {
    int64_t es = entry_size(ks, vs), slot;
    uint64_t h = key_hash(key, hash, ks);
    int64_t i = map_find(m, key, h, eq, ks, es, &slot);
    if (i >= 0) {
        uint8_t *e = entry_at(m, i, es);
        if (vs) {
            if (old) memcpy(old, entry_val(e, ks), (size_t)vs);
            memcpy(entry_val(e, ks), val, (size_t)vs);
        }
        if (kdrop) kdrop(key);
        return 1;
    }
    if (m->used == m->cap) {
        map_make_room(m, es);
        map_find(m, key, h, eq, ks, es, &slot);
    }
    uint8_t *e = entry_at(m, m->used, es);
    *entry_hash(e) = h;
    memcpy(entry_key(e), key, (size_t)ks);
    if (vs) memcpy(entry_val(e, ks), val, (size_t)vs);
    m->slots[slot] = m->used + 1;
    m->used++;
    m->len++;
    return 0;
}

// The value stored for `key` (for a set, the stored key), or NULL.
void *sg_map_find(const sg_map *m, const void *key, sg_hash_fn hash, sg_eq_fn eq, int64_t ks, int64_t vs) {
    int64_t es = entry_size(ks, vs), slot;
    int64_t i = map_find(m, key, key_hash(key, hash, ks), eq, ks, es, &slot);
    if (i < 0) return NULL;
    uint8_t *e = entry_at(m, i, es);
    return vs ? entry_val(e, ks) : entry_key(e);
}

// `m[key]`: the value, or a panic naming the missing key.
void *sg_map_at(const sg_map *m, const void *key, sg_hash_fn hash, sg_eq_fn eq, int64_t ks, int64_t vs, sg_show_fn kshow, const char *file, int32_t line, int32_t col) {
    void *v = sg_map_find(m, key, hash, eq, ks, vs);
    if (v) return v;
    sg_str msg = {NULL, 0, 0};
    sg_str_append_raw(&msg, "key not found: ", 15);
    kshow(&msg, key, 1);
    sg_panic((const char *)msg.ptr, msg.len, file, line, col);
}

// Remove `key`: its value goes to `out` (if not NULL) and the stored key is dropped. Returns
// whether it was there.
int8_t sg_map_remove(sg_map *m, const void *key, sg_hash_fn hash, sg_eq_fn eq, sg_drop_fn kdrop, int64_t ks, int64_t vs, void *out) {
    int64_t es = entry_size(ks, vs), slot;
    int64_t i = map_find(m, key, key_hash(key, hash, ks), eq, ks, es, &slot);
    if (i < 0) return 0;
    uint8_t *e = entry_at(m, i, es);
    if (vs && out) memcpy(out, entry_val(e, ks), (size_t)vs);
    if (kdrop) kdrop(entry_key(e));
    *entry_hash(e) = DELETED;
    m->len--;
    return 1;
}

static void map_drop_entries(sg_map *m, sg_drop_fn kdrop, sg_drop_fn vdrop, int64_t ks, int64_t vs) {
    if (!kdrop && !vdrop) return;
    int64_t es = entry_size(ks, vs);
    for (int64_t i = 0; i < m->used; i++) {
        uint8_t *e = entry_at(m, i, es);
        if (*entry_hash(e) == DELETED) continue;
        if (kdrop) kdrop(entry_key(e));
        if (vdrop) vdrop(entry_val(e, ks));
    }
}

void sg_map_clear(sg_map *m, sg_drop_fn kdrop, sg_drop_fn vdrop, int64_t ks, int64_t vs) {
    map_drop_entries(m, kdrop, vdrop, ks, vs);
    m->len = 0;
    m->used = 0;
    if (m->nslots) memset(m->slots, 0, (size_t)m->nslots * sizeof(int64_t));
}

void sg_map_free(sg_map *m, sg_drop_fn kdrop, sg_drop_fn vdrop, int64_t ks, int64_t vs) {
    map_drop_entries(m, kdrop, vdrop, ks, vs);
    sg_free(m->entries);
    sg_free(m->slots);
    *m = (sg_map){NULL, 0, 0, 0, NULL, 0};
}

// A deep copy, in the same order; removed entries are left behind.
void sg_map_clone(sg_map *dst, const sg_map *src, sg_clone_fn kclone, sg_clone_fn vclone, int64_t ks, int64_t vs) {
    *dst = (sg_map){NULL, 0, 0, 0, NULL, 0};
    if (src->len == 0) return;
    int64_t es = entry_size(ks, vs);
    dst->cap = src->cap;
    dst->entries = sg_alloc(dst->cap * es);
    dst->nslots = src->nslots;
    dst->slots = sg_alloc(dst->nslots * (int64_t)sizeof(int64_t));
    for (int64_t i = 0; i < src->used; i++) {
        uint8_t *e = entry_at(src, i, es), *d = entry_at(dst, dst->used, es);
        if (*entry_hash(e) == DELETED) continue;
        *entry_hash(d) = *entry_hash(e);
        if (kclone) kclone(entry_key(d), entry_key(e));
        else memcpy(entry_key(d), entry_key(e), (size_t)ks);
        if (vs) {
            if (vclone) vclone(entry_val(d, ks), entry_val(e, ks));
            else memcpy(entry_val(d, ks), entry_val(e, ks), (size_t)vs);
        }
        dst->used++;
    }
    dst->len = dst->used;
    map_reindex(dst, es);
}

// Equal maps have the same keys, each with equal values, in any order.
int8_t sg_map_eq(const sg_map *a, const sg_map *b, sg_eq_fn keq, sg_eq_fn veq, int64_t ks, int64_t vs) {
    if (a->len != b->len) return 0;
    int64_t es = entry_size(ks, vs), slot;
    for (int64_t i = 0; i < a->used; i++) {
        uint8_t *e = entry_at(a, i, es);
        if (*entry_hash(e) == DELETED) continue;
        int64_t j = map_find(b, entry_key(e), *entry_hash(e), keq, ks, es, &slot);
        if (j < 0) return 0;
        if (vs) {
            uint8_t *f = entry_at(b, j, es);
            if (veq ? !veq(entry_val(e, ks), entry_val(f, ks)) : memcmp(entry_val(e, ks), entry_val(f, ks), (size_t)vs) != 0) return 0;
        }
    }
    return 1;
}

// Equal maps must hash alike whatever their order; the size is enough for that.
uint64_t sg_map_hash(const sg_map *m) { return (uint64_t)m->len; }

// The keys (`values` 0) or the values (1) in insertion order, copied into a new list.
void sg_map_list(sg_list *out, const sg_map *m, sg_clone_fn clone, int64_t ks, int64_t vs, int32_t values) {
    int64_t es = entry_size(ks, vs), size = values ? vs : ks;
    sg_list r = {NULL, 0, 0};
    if (m->len) {
        r.ptr = sg_alloc(m->len * size);
        r.cap = m->len;
    }
    for (int64_t i = 0; i < m->used; i++) {
        uint8_t *e = entry_at(m, i, es);
        if (*entry_hash(e) == DELETED) continue;
        uint8_t *src = values ? entry_val(e, ks) : entry_key(e), *dst = r.ptr + r.len * size;
        if (clone) clone(dst, src);
        else memcpy(dst, src, (size_t)size);
        r.len++;
    }
    *out = r;
}

// `{k: v, ...}` for a map, `{x, ...}` for a set (vshow NULL), in insertion order.
void sg_map_show(sg_str *buf, const sg_map *m, sg_show_fn kshow, sg_show_fn vshow, int64_t ks, int64_t vs) {
    int64_t es = entry_size(ks, vs);
    int first = 1;
    sg_str_append_raw(buf, "{", 1);
    for (int64_t i = 0; i < m->used; i++) {
        uint8_t *e = entry_at(m, i, es);
        if (*entry_hash(e) == DELETED) continue;
        if (!first) sg_str_append_raw(buf, ", ", 2);
        first = 0;
        kshow(buf, entry_key(e), 1);
        if (vshow) {
            sg_str_append_raw(buf, ": ", 2);
            vshow(buf, entry_val(e, ks), 1);
        }
    }
    sg_str_append_raw(buf, "}", 1);
}

uint64_t sg_list_hash(const sg_list *l, int64_t esize, sg_hash_fn hash) {
    uint64_t h = (uint64_t)l->len;
    for (int64_t i = 0; i < l->len; i++) h = (h ^ mix64(hash ? hash(l->ptr + i * esize) : sg_bytes_hash(l->ptr + i * esize, esize))) * 0x100000001b3ULL;
    return h;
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

// A capacity is valid only if its entire byte range fits the allocator and the
// signed size ABI. The generated fast append path relies on this invariant.
static int64_t list_bytes(int64_t n, int64_t esize) {
    if (n < 0 || esize <= 0 || n > INT64_MAX / esize ||
        (uint64_t)n > SIZE_MAX / (uint64_t)esize) out_of_memory();
    return n * esize;
}

void sg_list_init(sg_list *l, int64_t n, int64_t esize) {
    int64_t bytes = list_bytes(n, esize);
    l->ptr = n ? sg_alloc(bytes) : NULL;
    l->len = n;
    l->cap = n;
}

// Move every element of `src` to the end of `dst`; `src` is consumed.
void sg_list_extend(sg_list *dst, sg_list *src, int64_t esize) {
    if (src->len) {
        sg_list_reserve(dst, src->len, esize);
        memcpy(dst->ptr + dst->len * esize, src->ptr, (size_t)(src->len * esize));
        dst->len += src->len;
    }
    sg_free(src->ptr);
    *src = (sg_list){NULL, 0, 0};
}

void sg_list_with_capacity(sg_list *l, int64_t n, int64_t esize, const char *file, int32_t line, int32_t col) {
    if (n < 0) panicf(file, line, col, "negative list capacity %lld", (long long)n, 0);
    int64_t bytes = list_bytes(n, esize);
    l->ptr = n ? sg_alloc(bytes) : NULL;
    l->len = 0;
    l->cap = n;
}

void sg_list_filled(sg_list *l, int64_t n, const void *x, int64_t esize, sg_clone_fn clone, const char *file, int32_t line, int32_t col) {
    if (n < 0) panicf(file, line, col, "cannot create a list of %lld values", (long long)n, 0);
    sg_list_init(l, n, esize);
    if (clone) {
        for (int64_t i = 0; i < n; i++) clone(l->ptr + i * esize, x);
    } else if (n > 0) {
        // a Copy value: one byte fills by memset, anything else by doubling copies
        if (esize == 1) {
            memset(l->ptr, *(const uint8_t *)x, (size_t)n);
        } else {
            memcpy(l->ptr, x, (size_t)esize);
            for (int64_t done = 1; done < n;) {
                int64_t k = done < n - done ? done : n - done;
                memcpy(l->ptr + done * esize, l->ptr, (size_t)(k * esize));
                done += k;
            }
        }
    }
}

void sg_list_reserve(sg_list *l, int64_t extra, int64_t esize) {
    if (extra < 0 || l->len < 0 || extra > INT64_MAX - l->len) out_of_memory();
    int64_t need = l->len + extra;
    if (need <= l->cap) return;
    (void)list_bytes(need, esize);
    int64_t limit = INT64_MAX / esize;
    if ((uint64_t)limit > SIZE_MAX / (uint64_t)esize)
        limit = (int64_t)(SIZE_MAX / (uint64_t)esize);
    int64_t cap = l->cap <= limit / 2 ? l->cap * 2 : need;
    if (cap < 4 && limit >= 4) cap = 4;
    if (cap < need) cap = need;
    l->ptr = grow(l->ptr, list_bytes(cap, esize));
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

// `xs.min()` / `xs.max()`: the index of the first smallest / largest element, or -1 when empty.
int64_t sg_list_extreme(const sg_list *l, int64_t esize, sg_cmp_fn cmp, int32_t want_max) {
    if (l->len == 0) return -1;
    int64_t best = 0;
    for (int64_t i = 1; i < l->len; i++) {
        int32_t c = cmp(l->ptr + i * esize, l->ptr + best * esize);
        if (want_max ? c > 0 : c < 0) best = i;
    }
    return best;
}

// `xs.map(f)`: a new list of f applied to each element, in order. The adapter, written by the
// compiler for the two element types, calls the Sigra function and stores its result.
void sg_list_map(sg_list *out, const sg_list *in, int64_t isize, int64_t osize, void (*adapter)(void *, const void *, void *), void *f) {
    int64_t n = in->len;
    out->ptr = n ? sg_alloc(n * osize) : NULL;
    out->len = 0;
    out->cap = n;
    for (int64_t i = 0; i < n; i++) {
        adapter(f, in->ptr + i * isize, out->ptr + i * osize);
        out->len = i + 1;
    }
}

// `xs.filter(keep)`: a new list holding copies of the elements for which keep is true, in order.
void sg_list_filter(sg_list *out, const sg_list *in, int64_t esize, int32_t (*adapter)(void *, const void *), void *f, sg_clone_fn clone) {
    out->ptr = NULL;
    out->len = 0;
    out->cap = 0;
    for (int64_t i = 0; i < in->len; i++) {
        const uint8_t *x = in->ptr + i * esize;
        if (!adapter(f, x)) continue;
        sg_list_reserve(out, 1, esize);
        if (clone) clone(out->ptr + out->len * esize, x);
        else memcpy(out->ptr + out->len * esize, x, (size_t)esize);
        out->len++;
    }
}

// `xs.sort_by(before)`: the same stable merge sort, asking the Sigra function `before` through an
// adapter the compiler writes for the element type. An element moves ahead of an earlier one only
// when `before(later, earlier)` is true, so elements it does not order keep their order.
void sg_list_sort_by(sg_list *l, int64_t esize, int32_t (*adapter)(void *, const void *, const void *), void *before) {
    int64_t n = l->len;
    if (n < 2) return;
    uint8_t *a = l->ptr, *b = sg_alloc(n * esize);
    for (int64_t width = 1; width < n; width *= 2) {
        for (int64_t lo = 0; lo < n; lo += 2 * width) {
            int64_t mid = lo + width < n ? lo + width : n;
            int64_t hi = lo + 2 * width < n ? lo + 2 * width : n;
            int64_t i = lo, j = mid, k = lo;
            while (i < mid && j < hi) {
                if (adapter(before, a + j * esize, a + i * esize)) memcpy(b + (k++) * esize, a + (j++) * esize, (size_t)esize);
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

// Coverage, for fault localization (`sigra repair`): a program built with coverage marks a byte
// per function when the function runs, and this writes the bytes to the file named by
// SIGRA_COVERAGE when the program exits, also after a panic (which exits through `exit`).
static uint8_t *cov_map;
static int64_t cov_len;

static void cov_dump(void) {
    const char *path = getenv("SIGRA_COVERAGE");
    if (!path || !cov_map) return;
    FILE *f = fopen(path, "wb");
    if (!f) return;
    fwrite(cov_map, 1, (size_t)cov_len, f);
    fclose(f);
}

void sg_cov_init(uint8_t *map, int64_t n) {
    cov_map = map;
    cov_len = n;
    atexit(cov_dump);
}

// One stable sort per element type, with the comparison inlined. `List.sort()` needs `Ord`, which
// only numbers, `Bool` and `String` have, so every sortable element type has its own sort here
// (`sg_list_sort` above remains for any other). An element moves before another only when it is
// strictly less, so equal elements keep their order.
//
// Strings, and lists of fewer than 256 numbers: runs of 32 elements are sorted by insertion, then
// merged bottom-up; a merge whose two halves are already in order is a plain copy.
#define SG_SORT_RUN 32
#define SG_DEFINE_MERGE_SORT(NAME, T, LESS)                                                        \
    void NAME(sg_list *l) {                                                                        \
        int64_t n = l->len;                                                                        \
        if (n < 2) return;                                                                         \
        T *a = (T *)l->ptr;                                                                        \
        for (int64_t lo = 0; lo < n; lo += SG_SORT_RUN) {                                          \
            int64_t hi = lo + SG_SORT_RUN < n ? lo + SG_SORT_RUN : n;                              \
            for (int64_t i = lo + 1; i < hi; i++) {                                                \
                T x = a[i];                                                                        \
                int64_t j = i;                                                                     \
                while (j > lo && LESS(x, a[j - 1])) {                                              \
                    a[j] = a[j - 1];                                                               \
                    j--;                                                                           \
                }                                                                                  \
                a[j] = x;                                                                          \
            }                                                                                      \
        }                                                                                          \
        if (n <= SG_SORT_RUN) return;                                                              \
        T *buf = sg_alloc(n * (int64_t)sizeof(T));                                                 \
        T *src = a, *dst = buf;                                                                    \
        for (int64_t w = SG_SORT_RUN; w < n; w *= 2) {                                             \
            for (int64_t lo = 0; lo < n; lo += 2 * w) {                                            \
                int64_t mid = lo + w < n ? lo + w : n;                                             \
                int64_t hi = lo + 2 * w < n ? lo + 2 * w : n;                                      \
                if (mid >= hi || !LESS(src[mid], src[mid - 1])) {                                  \
                    memcpy(dst + lo, src + lo, (size_t)(hi - lo) * sizeof(T));                     \
                    continue;                                                                      \
                }                                                                                  \
                int64_t i = lo, j = mid, k = lo;                                                   \
                while (i < mid && j < hi) dst[k++] = LESS(src[j], src[i]) ? src[j++] : src[i++];   \
                while (i < mid) dst[k++] = src[i++];                                               \
                while (j < hi) dst[k++] = src[j++];                                                \
            }                                                                                      \
            T *t = src;                                                                            \
            src = dst;                                                                             \
            dst = t;                                                                               \
        }                                                                                          \
        if (src != a) memcpy(a, src, (size_t)n * sizeof(T));                                       \
        free(buf);                                                                                 \
    }

// Numbers, 256 or more: a least-significant-digit radix sort on a key whose unsigned order is
// the sort order. It is stable and linear: one pass counts every byte of every key, then one
// pass per byte moves the elements, and a byte that is the same in every key needs no pass.
#define SG_DEFINE_RADIX_SORT(NAME, T, U, KEY, SMALL)                                               \
    void NAME(sg_list *l) {                                                                        \
        int64_t n = l->len;                                                                        \
        if (n < 256) {                                                                             \
            SMALL(l);                                                                              \
            return;                                                                                \
        }                                                                                          \
        T *a = (T *)l->ptr;                                                                        \
        int64_t counts[sizeof(U)][256];                                                            \
        memset(counts, 0, sizeof counts);                                                          \
        for (int64_t i = 0; i < n; i++) {                                                          \
            U k = KEY(a[i]);                                                                       \
            for (size_t b = 0; b < sizeof(U); b++) counts[b][(k >> (8 * b)) & 255]++;              \
        }                                                                                          \
        T *buf = sg_alloc(n * (int64_t)sizeof(T));                                                 \
        T *src = a, *dst = buf;                                                                    \
        for (size_t b = 0; b < sizeof(U); b++) {                                                   \
            int64_t *c = counts[b];                                                                \
            if (c[(KEY(src[0]) >> (8 * b)) & 255] == n) continue;                                  \
            int64_t sum = 0;                                                                       \
            for (int d = 0; d < 256; d++) {                                                        \
                int64_t t = c[d];                                                                  \
                c[d] = sum;                                                                        \
                sum += t;                                                                          \
            }                                                                                      \
            for (int64_t i = 0; i < n; i++) dst[c[(KEY(src[i]) >> (8 * b)) & 255]++] = src[i];     \
            T *t = src;                                                                            \
            src = dst;                                                                             \
            dst = t;                                                                               \
        }                                                                                          \
        if (src != a) memcpy(a, src, (size_t)n * sizeof(T));                                       \
        free(buf);                                                                                 \
    }

#define SG_LESS(x, y) ((x) < (y))
// floats: ascending by `<`, with every NaN after all numbers (a NaN is less than nothing, and
// every number is less than a NaN); 0.0 and -0.0 are equal, so they keep their order
#define SG_FLOAT_LESS(x, y) ((x) < (y) || ((y) != (y) && (x) == (x)))
#define SG_STR_LESS(x, y) (sg_str_cmp(&(x), &(y)) < 0)

// keys: a signed integer with its sign bit flipped; a float's bits arranged so that unsigned order
// is numeric order, with -0.0 read as 0.0 and every NaN as the largest key
#define SG_KEY_SIGNED(U, x) ((U)((U)(x) ^ ((U)1 << (sizeof(U) * 8 - 1))))
#define SG_KEY_I8(x) SG_KEY_SIGNED(uint8_t, x)
#define SG_KEY_I16(x) SG_KEY_SIGNED(uint16_t, x)
#define SG_KEY_I32(x) SG_KEY_SIGNED(uint32_t, x)
#define SG_KEY_I64(x) SG_KEY_SIGNED(uint64_t, x)
#define SG_KEY_SAME(x) (x)
static inline uint64_t sg_f64_key(double x) {
    if (x != x) return UINT64_MAX;
    if (x == 0) x = 0.0;
    uint64_t b;
    memcpy(&b, &x, sizeof b);
    return (b >> 63) ? ~b : b | ((uint64_t)1 << 63);
}
static inline uint32_t sg_f32_key(float x) {
    if (x != x) return UINT32_MAX;
    if (x == 0) x = 0.0f;
    uint32_t b;
    memcpy(&b, &x, sizeof b);
    return (b >> 31) ? ~b : b | ((uint32_t)1 << 31);
}

SG_DEFINE_MERGE_SORT(sg_msort_i8, int8_t, SG_LESS)
SG_DEFINE_MERGE_SORT(sg_msort_i16, int16_t, SG_LESS)
SG_DEFINE_MERGE_SORT(sg_msort_i32, int32_t, SG_LESS)
SG_DEFINE_MERGE_SORT(sg_msort_i64, int64_t, SG_LESS)
SG_DEFINE_MERGE_SORT(sg_msort_u8, uint8_t, SG_LESS)
SG_DEFINE_MERGE_SORT(sg_msort_u16, uint16_t, SG_LESS)
SG_DEFINE_MERGE_SORT(sg_msort_u32, uint32_t, SG_LESS)
SG_DEFINE_MERGE_SORT(sg_msort_u64, uint64_t, SG_LESS)
SG_DEFINE_MERGE_SORT(sg_msort_f32, float, SG_FLOAT_LESS)
SG_DEFINE_MERGE_SORT(sg_msort_f64, double, SG_FLOAT_LESS)
SG_DEFINE_MERGE_SORT(sg_sort_str, sg_str, SG_STR_LESS)

SG_DEFINE_RADIX_SORT(sg_sort_i8, int8_t, uint8_t, SG_KEY_I8, sg_msort_i8)
SG_DEFINE_RADIX_SORT(sg_sort_i16, int16_t, uint16_t, SG_KEY_I16, sg_msort_i16)
SG_DEFINE_RADIX_SORT(sg_sort_i32, int32_t, uint32_t, SG_KEY_I32, sg_msort_i32)
SG_DEFINE_RADIX_SORT(sg_sort_i64, int64_t, uint64_t, SG_KEY_I64, sg_msort_i64)
SG_DEFINE_RADIX_SORT(sg_sort_u8, uint8_t, uint8_t, SG_KEY_SAME, sg_msort_u8)
SG_DEFINE_RADIX_SORT(sg_sort_u16, uint16_t, uint16_t, SG_KEY_SAME, sg_msort_u16)
SG_DEFINE_RADIX_SORT(sg_sort_u32, uint32_t, uint32_t, SG_KEY_SAME, sg_msort_u32)
SG_DEFINE_RADIX_SORT(sg_sort_u64, uint64_t, uint64_t, SG_KEY_SAME, sg_msort_u64)
SG_DEFINE_RADIX_SORT(sg_sort_f32, float, uint32_t, sg_f32_key, sg_msort_f32)
SG_DEFINE_RADIX_SORT(sg_sort_f64, double, uint64_t, sg_f64_key, sg_msort_f64)

int64_t sg_list_sum_int(const sg_list *l, const char *file, int32_t line, int32_t col) {
    const int64_t *xs = (const int64_t *)l->ptr;
    int64_t s = 0;
    for (int64_t i = 0; i < l->len; i++)
        if (__builtin_add_overflow(s, xs[i], &s)) panicf(file, line, col, "integer overflow in List.sum", 0, 0);
    return s;
}

double sg_list_sum_float(const sg_list *l) {
    const double *xs = (const double *)l->ptr;
    double s = 0.0;
    for (int64_t i = 0; i < l->len; i++) s += xs[i];
    return s;
}

void sg_list_join(sg_str *out, const sg_list *l, const sg_str *sep) {
    if (l->len == 0) {
        *out = (sg_str){NULL, 0, 0};
        return;
    }
    const sg_str *items = (const sg_str *)l->ptr;
    int64_t total = (l->len - 1) * sep->len;
    for (int64_t i = 0; i < l->len; i++) total += items[i].len;
    sg_str r;
    str_alloc_owned(&r, total);
    uint8_t *dst = r.ptr;
    for (int64_t i = 0; i < l->len; i++) {
        if (i && sep->len) {
            memcpy(dst, sep->ptr, (size_t)sep->len);
            dst += sep->len;
        }
        if (items[i].len) {
            memcpy(dst, items[i].ptr, (size_t)items[i].len);
            dst += items[i].len;
        }
    }
    *out = r;
}

// ----- networking (TCP sockets behind `uses net.listen` / `uses net.connect`) --------------

static void net_set_err(sg_str *err, const char *ctx) {
    char buf[256];
    int n = snprintf(buf, sizeof buf, "%s: %s", ctx, strerror(errno));
    str_from(err, (const uint8_t *)buf, n > 0 ? n : 0);
}

static char *net_cstr(const sg_str *s) {
    char *c = (char *)sg_alloc(s->len + 1);
    if (s->len) memcpy(c, s->ptr, (size_t)s->len);
    c[s->len] = '\0';
    return c;
}

int8_t sg_net_listen(int64_t *out_fd, sg_str *err, const sg_str *host, int64_t port) {
    if (port < 0 || port > 65535) {
        const char *m = "port must be in 0..=65535";
        str_from(err, (const uint8_t *)m, (int64_t)strlen(m));
        return 0;
    }
    char *h = net_cstr(host);
    char pstr[16];
    snprintf(pstr, sizeof pstr, "%lld", (long long)port);
    struct addrinfo hints, *res = NULL;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_STREAM;
    hints.ai_flags = AI_PASSIVE;
    int gai = getaddrinfo(h[0] ? h : "127.0.0.1", pstr, &hints, &res);
    free(h);
    if (gai != 0 || !res) {
        const char *m = gai_strerror(gai);
        str_from(err, (const uint8_t *)m, (int64_t)strlen(m));
        return 0;
    }
    int fd = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
    if (fd < 0) {
        net_set_err(err, "socket");
        freeaddrinfo(res);
        return 0;
    }
    int yes = 1;
    setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
    if (bind(fd, res->ai_addr, res->ai_addrlen) < 0) {
        net_set_err(err, "bind");
        close(fd);
        freeaddrinfo(res);
        return 0;
    }
    freeaddrinfo(res);
    if (listen(fd, 128) < 0) {
        net_set_err(err, "listen");
        close(fd);
        return 0;
    }
    *out_fd = (int64_t)fd;
    return 1;
}

int8_t sg_net_accept(int64_t *out_fd, sg_str *err, int64_t listen_fd) {
    int cfd = accept((int)listen_fd, NULL, NULL);
    if (cfd < 0) {
        net_set_err(err, "accept");
        return 0;
    }
    *out_fd = (int64_t)cfd;
    return 1;
}

int8_t sg_net_connect(int64_t *out_fd, sg_str *err, const sg_str *host, int64_t port) {
    if (port < 1 || port > 65535) {
        const char *m = "port must be in 1..=65535";
        str_from(err, (const uint8_t *)m, (int64_t)strlen(m));
        return 0;
    }
    char *h = net_cstr(host);
    char pstr[16];
    snprintf(pstr, sizeof pstr, "%lld", (long long)port);
    struct addrinfo hints, *res = NULL;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_STREAM;
    int gai = getaddrinfo(h, pstr, &hints, &res);
    free(h);
    if (gai != 0 || !res) {
        const char *m = gai_strerror(gai);
        str_from(err, (const uint8_t *)m, (int64_t)strlen(m));
        return 0;
    }
    int fd = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
    if (fd < 0) {
        net_set_err(err, "socket");
        freeaddrinfo(res);
        return 0;
    }
    if (connect(fd, res->ai_addr, res->ai_addrlen) < 0) {
        net_set_err(err, "connect");
        close(fd);
        freeaddrinfo(res);
        return 0;
    }
    freeaddrinfo(res);
    *out_fd = (int64_t)fd;
    return 1;
}

int8_t sg_net_read(sg_str *out, sg_str *err, int64_t fd, int64_t max_bytes) {
    if (max_bytes <= 0) max_bytes = 65536;
    if (max_bytes > 16 * 1024 * 1024) max_bytes = 16 * 1024 * 1024;
    uint8_t *buf = (uint8_t *)sg_alloc(max_bytes);
    ssize_t n = recv((int)fd, buf, (size_t)max_bytes, 0);
    if (n < 0) {
        free(buf);
        net_set_err(err, "recv");
        return 0;
    }
    if (n == 0) {
        free(buf);
        *out = (sg_str){NULL, 0, 0};
        return 1;
    }
    *out = (sg_str){buf, (int64_t)n, max_bytes};
    return 1;
}

int8_t sg_net_write(sg_str *err, int64_t fd, const sg_str *data) {
    int64_t sent = 0;
    while (sent < data->len) {
        ssize_t n = send((int)fd, data->ptr + sent, (size_t)(data->len - sent), 0);
        if (n <= 0) {
            net_set_err(err, "send");
            return 0;
        }
        sent += (int64_t)n;
    }
    return 1;
}

void sg_net_close(int64_t fd) {
    if (fd >= 0) close((int)fd);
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
