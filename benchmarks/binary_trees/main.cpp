#include <cstdint>
#include <cstdio>
#include <memory>

struct Tree {
    std::unique_ptr<Tree> l, r;  // both null for a leaf
};

static std::unique_ptr<Tree> make(int64_t depth) {
    auto t = std::make_unique<Tree>();
    if (depth == 0) {
        t->l = std::make_unique<Tree>();
        t->r = std::make_unique<Tree>();
    } else {
        t->l = make(depth - 1);
        t->r = make(depth - 1);
    }
    return t;
}

static int64_t check(const Tree* t) {
    if (!t->l) return 0;
    return 1 + check(t->l.get()) + check(t->r.get());
}

int main() {
    const int64_t max_depth = 16, min_depth = 4, stretch = max_depth + 1;
    std::printf("stretch tree of depth %lld\t check: %lld\n", (long long)stretch, (long long)check(make(stretch).get()));
    auto long_lived = make(max_depth);
    for (int64_t d = min_depth; d <= max_depth; d += 2) {
        int64_t iterations = int64_t(1) << (max_depth - d + min_depth);
        int64_t sum = 0;
        for (int64_t i = 0; i < iterations; i++) sum += check(make(d).get());
        std::printf("%lld\t trees of depth %lld\t check: %lld\n", (long long)iterations, (long long)d, (long long)sum);
    }
    std::printf("long lived tree of depth %lld\t check: %lld\n", (long long)max_depth, (long long)check(long_lived.get()));
}
