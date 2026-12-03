import sys

lines = sys.stdin.read().splitlines()
current = lines[0] if lines else None
for line in lines[1:]:
    if line != current:
        print(current)
        current = line
