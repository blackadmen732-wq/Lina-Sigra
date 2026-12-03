import sys

total = 0
for line in sys.stdin.read().splitlines():
    if line.strip() != "":
        total += int(line.strip())
print(total)
