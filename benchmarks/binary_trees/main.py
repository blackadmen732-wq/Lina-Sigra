LEAF = None


def make(depth):
    if depth == 0:
        return (LEAF, LEAF)
    return (make(depth - 1), make(depth - 1))


def check(t):
    if t is None:
        return 0
    return 1 + check(t[0]) + check(t[1])


def main():
    max_depth, min_depth = 16, 4
    stretch = max_depth + 1
    print(f"stretch tree of depth {stretch}\t check: {check(make(stretch))}")
    long_lived = make(max_depth)
    d = min_depth
    while d <= max_depth:
        iterations = 1 << (max_depth - d + min_depth)
        total = 0
        for _ in range(iterations):
            total += check(make(d))
        print(f"{iterations}\t trees of depth {d}\t check: {total}")
        d += 2
    print(f"long lived tree of depth {max_depth}\t check: {check(long_lived)}")


main()
