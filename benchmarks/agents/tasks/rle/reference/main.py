import sys

for line in sys.stdin.read().splitlines():
    out = []
    i = 0
    while i < len(line):
        j = i
        while j < len(line) and line[j] == line[i]:
            j += 1
        out.append(f"{line[i]}{j - i}")
        i = j
    print("".join(out))
