def main():
    n = 200
    a = []
    b = []
    for i in range(n):
        a.append([((i * j) % 7) / 7.0 for j in range(n)])
        b.append([((i + j) % 5) / 5.0 for j in range(n)])
    total = 0.0
    for i in range(n):
        ai = a[i]
        for j in range(n):
            s = 0.0
            for k in range(n):
                s += ai[k] * b[k][j]
            total += s
    print(f"{total:.6f}")


main()
