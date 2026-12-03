import sys

LIMIT = 100000
sieve = [True] * (LIMIT + 1)
sieve[0] = sieve[1] = False
for i in range(2, LIMIT + 1):
    if sieve[i] and i * i <= LIMIT:
        for j in range(i * i, LIMIT + 1, i):
            sieve[j] = False

for line in sys.stdin.read().splitlines():
    a, b = (int(x) for x in line.split())
    print(sum(1 for n in range(a, b + 1) if sieve[n]))
