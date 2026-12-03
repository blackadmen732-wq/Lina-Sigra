import sys


def is_number(tok):
    digits = tok[1:] if tok.startswith("-") else tok
    return digits != "" and all("0" <= c <= "9" for c in digits)


def evaluate(line):
    stack = []
    for tok in line.split():
        if is_number(tok):
            stack.append(int(tok))
        elif tok in ("+", "-", "*", "/"):
            if len(stack) < 2:
                return None
            b = stack.pop()
            a = stack.pop()
            if tok == "+":
                stack.append(a + b)
            elif tok == "-":
                stack.append(a - b)
            elif tok == "*":
                stack.append(a * b)
            else:
                if b == 0:
                    return None
                q = abs(a) // abs(b)
                stack.append(q if (a < 0) == (b < 0) else -q)
        else:
            return None
    return stack[0] if len(stack) == 1 else None


for line in sys.stdin.read().splitlines():
    r = evaluate(line)
    print("error" if r is None else r)
