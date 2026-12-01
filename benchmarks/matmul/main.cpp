#include <cstdio>
#include <vector>

int main() {
    const int n = 200;
    std::vector<std::vector<double>> a, b;
    for (int i = 0; i < n; i++) {
        std::vector<double> ra, rb;
        for (int j = 0; j < n; j++) {
            ra.push_back(double((i * j) % 7) / 7.0);
            rb.push_back(double((i + j) % 5) / 5.0);
        }
        a.push_back(ra);
        b.push_back(rb);
    }
    double total = 0.0;
    for (int i = 0; i < n; i++) {
        for (int j = 0; j < n; j++) {
            double s = 0.0;
            for (int k = 0; k < n; k++) s += a[i][k] * b[k][j];
            total += s;
        }
    }
    std::printf("%.6f\n", total);
}
