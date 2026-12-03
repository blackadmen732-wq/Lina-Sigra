import sys

previous = None
for line in sys.stdin.read().splitlines():
    if line != previous:
        print(line)
    previous = line
