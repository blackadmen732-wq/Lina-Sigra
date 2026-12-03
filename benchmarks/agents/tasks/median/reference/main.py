import sys

values = [int(line) for line in sys.stdin.read().splitlines() if line.strip() != ""]
values.sort()
n = len(values)
if n == 0:
    print("none")
elif n % 2 == 1:
    print(values[n // 2])
else:
    total = values[n // 2 - 1] + values[n // 2]
    if total % 2 == 0:
        print(total // 2)
    else:
        sign = "-" if total < 0 else ""
        print(f"{sign}{abs(total) // 2}.5")
