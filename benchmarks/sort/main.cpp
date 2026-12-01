#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <vector>

int main() {
    int64_t x = 42;
    std::vector<int64_t> xs;
    xs.reserve(1000000);
    for (int i = 0; i < 1000000; i++) {
        x = (x * 1103515245 + 12345) % 2147483648LL;
        xs.push_back(x);
    }
    std::stable_sort(xs.begin(), xs.end());
    std::printf("%lld %lld %lld\n", (long long)xs[0], (long long)xs[500000], (long long)xs[999999]);
}
