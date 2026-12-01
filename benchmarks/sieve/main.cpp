#include <cstdint>
#include <cstdio>
#include <vector>

int main() {
    const int64_t n = 10000000;
    std::vector<char> flags(n + 1, 1);
    int64_t count = 0;
    for (int64_t i = 2; i <= n; i++) {
        if (flags[i]) {
            count++;
            for (int64_t j = i * i; j <= n; j += i) flags[j] = 0;
        }
    }
    std::printf("%lld\n", (long long)count);
}
