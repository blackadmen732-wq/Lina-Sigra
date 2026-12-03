import sys

lines = sys.stdin.read().splitlines()
shift = int(lines[0]) % 26
for line in lines[1:]:
    out = []
    for c in line:
        if "a" <= c <= "z":
            out.append(chr((ord(c) - ord("a") + shift) % 26 + ord("a")))
        elif "A" <= c <= "Z":
            out.append(chr((ord(c) - ord("A") + shift) % 26 + ord("a")))
        else:
            out.append(c)
    print("".join(out))
