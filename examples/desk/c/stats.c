// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
// Statistics for the desk, in C: the mean and the standard deviation of the readings.
#include <math.h>
#include <stdint.h>

double stats_mean(const int64_t *xs, int64_t n) {
    double sum = 0;
    for (int64_t i = 0; i < n; i++) sum += (double)xs[i];
    return n ? sum / (double)n : 0.0;
}

double stats_stddev(const int64_t *xs, int64_t n) {
    if (n < 2) return 0.0;
    double m = stats_mean(xs, n), sq = 0;
    for (int64_t i = 0; i < n; i++) sq += ((double)xs[i] - m) * ((double)xs[i] - m);
    return sqrt(sq / (double)(n - 1));
}
