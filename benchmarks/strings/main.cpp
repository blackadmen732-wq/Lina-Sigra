#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

int main() {
    std::string s;
    for (int64_t i = 0; i < 300000; i++) {
        s += std::to_string(i);
        s += ',';
    }
    std::vector<std::string> parts;
    size_t start = 0;
    for (;;) {
        size_t at = s.find(',', start);
        if (at == std::string::npos) break;
        parts.push_back(s.substr(start, at - start));
        start = at + 1;
    }
    parts.push_back(s.substr(start));
    int64_t total = 0;
    for (const std::string& p : parts) {
        if (p.empty()) continue;
        char* end = nullptr;
        long long v = std::strtoll(p.c_str(), &end, 10);
        if (*end == 0) total += v;
    }
    std::printf("%zu %zu %lld\n", s.size(), parts.size(), (long long)total);
}
