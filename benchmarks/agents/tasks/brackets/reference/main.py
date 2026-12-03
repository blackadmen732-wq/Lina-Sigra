import sys

PAIRS = {")": "(", "]": "[", "}": "{"}

for line in sys.stdin.read().splitlines():
    stack = []
    ok = True
    for c in line:
        if c in "([{":
            stack.append(c)
        elif c in PAIRS:
            if not stack or stack.pop() != PAIRS[c]:
                ok = False
                break
    print("yes" if ok and not stack else "no")
