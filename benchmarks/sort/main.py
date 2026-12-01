def main():
    x = 42
    xs = []
    for _ in range(1000000):
        x = (x * 1103515245 + 12345) % 2147483648
        xs.append(x)
    xs.sort()
    print(xs[0], xs[500000], xs[999999])


main()
