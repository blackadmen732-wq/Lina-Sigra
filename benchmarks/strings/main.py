def main():
    s = ""
    for i in range(300000):
        s += f"{i},"
    parts = s.split(",")
    total = 0
    for p in parts:
        if p:
            total += int(p)
    print(len(s), len(parts), total)


main()
