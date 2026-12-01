// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
// C++ code exposed to Sigra through an extern "C" boundary.
#include <algorithm>
#include <cstdint>

extern "C" int64_t cpp_median3(int64_t a, int64_t b, int64_t c) {
    int64_t v[3] = {a, b, c};
    std::sort(v, v + 3);
    return v[1];
}
