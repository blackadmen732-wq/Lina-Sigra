#!/usr/bin/env python3
# Copyright (c) 2026 Jahf Mark Aldonza
# SPDX-License-Identifier: Apache-2.0
"""Writes the hidden tests of the agent benchmark: tasks/<id>/tests.json.

The inputs are fixed cases plus cases from a seeded generator; the expected outputs come from the
Python reference solution. The runner checks that every reference solution, in every language,
passes them. Run it again only when a task changes, and commit the result.
"""
import json
import random
import subprocess
import sys
from pathlib import Path

TASKS = Path(__file__).resolve().parent / "tasks"


def rpn(r):
    def expr(depth):
        if depth == 0 or r.random() < 0.3:
            return [str(r.randint(-20, 20))]
        return expr(depth - 1) + expr(depth - 1) + [r.choice("+-*/")]

    cases = ["2 3 4 * +\n10 2 - 3 -\n", "7 -2 /\n-7 -2 /\n0 5 /\n", "5 0 /\n", "1 2\n+\n\n", "1 x +\n--1\n-\n", "9223372036854775807\n3 -4 *\n"]
    for _ in range(6):
        cases.append("\n".join(" ".join(expr(3)) for _ in range(r.randint(1, 4))) + "\n")
    return cases


def rle(r):
    cases = ["a\n", "\n", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n", "abba\n!!??\n"]
    for _ in range(3):
        lines = []
        for _ in range(r.randint(1, 6)):
            lines.append("".join(r.choice("ab c") * r.randint(1, 12) for _ in range(r.randint(0, 6))))
        cases.append("\n".join(lines) + "\n")
    return cases


def brackets(r):
    cases = ["()\n", "\n", "([)]\n", "{[()()]}\nx(y]z\n", "]\n", "(((())))\n((((()))\n", "a{b}c[d]e(f)\n"]
    for _ in range(4):
        lines = []
        for _ in range(r.randint(3, 8)):
            lines.append("".join(r.choice("()[]{}x") for _ in range(r.randint(0, 10))))
        cases.append("\n".join(lines) + "\n")
    return cases


def primes(r):
    cases = ["0 0\n", "2 3\n", "4 4\n", "97 97\n100 100\n", "0 100000\n", "99990 100000\n", "1 2\n9 11\n"]
    for _ in range(3):
        lines = []
        for _ in range(r.randint(2, 5)):
            a = r.randint(0, 100000)
            b = r.randint(a, min(100000, a + r.randint(0, 5000)))
            lines.append(f"{a} {b}")
        cases.append("\n".join(lines) + "\n")
    return cases


def median(r):
    cases = ["3\n1\n2\n", "5\n", "", "2\n1\n", "-1\n-2\n", "-3\n0\n", "\n4\n  \n2\n", "10\n-10\n7\n7\n"]
    for _ in range(4):
        n = r.randint(1, 15)
        cases.append("".join(f"{r.randint(-50, 50)}\n" for _ in range(n)))
    return cases


def caesar(r):
    cases = ["1\nZebra Yak!\n", "0\nHello, World\n", "26\nAbc\n", "-27\nAbc Xyz\n", "53\nzZ\n", "3\n\nThe Quick Brown Fox\n", "-3\nABC xyz 123\n"]
    for _ in range(3):
        n = r.randint(-100, 100)
        lines = ["".join(r.choice("abcxyzABCXYZ .,!") for _ in range(r.randint(0, 20))) for _ in range(r.randint(1, 4))]
        cases.append(f"{n}\n" + "\n".join(lines) + "\n")
    return cases


def dedupe(r):
    cases = ["a\nb\n", "a\nb\nb\n", "", "x\nx\nx\n", "a\nb\na\n", "\n\nq\n", "1\n2\n2\n3\n3\n3\n4\n"]
    for _ in range(3):
        cases.append("".join(r.choice(["a\n", "b\n", "\n"]) for _ in range(r.randint(1, 12))))
    return cases


def sum_lines(r):
    cases = ["\n", "\n\n\n", "  7  \n", "-5\n5\n", "100\n\n200\n\n", "0\n"]
    for _ in range(3):
        cases.append("".join(r.choice([f"{r.randint(-1000, 1000)}\n", "\n", "   \n"]) for _ in range(r.randint(1, 10))))
    return cases


def longest_word(r):
    cases = ["", "\n", "a bb cc\n", "one\tthree  five\n", "x\ny\nzz\n", "   lead  \n", "aaa bbb ccc\n"]
    words = ["a", "to", "the", "word", "words", "tiger", "longest", "sigra", "ab"]
    for _ in range(3):
        cases.append("\n".join(" ".join(r.choice(words) for _ in range(r.randint(0, 6))) for _ in range(r.randint(1, 4))) + "\n")
    return cases


def count_vowels(r):
    cases = ["\n", "AaEeIiOoUu\n", "y Y\n", "Programming in Sigra\n", "12345!\n"]
    for _ in range(3):
        cases.append("\n".join("".join(r.choice("abeiouxyzAEIOUXYZ ") for _ in range(r.randint(0, 25))) for _ in range(r.randint(1, 4))) + "\n")
    return cases


def main():
    for name, gen in [("rpn", rpn), ("rle", rle), ("brackets", brackets), ("primes", primes), ("median", median), ("caesar", caesar), ("dedupe", dedupe), ("sum_lines", sum_lines), ("longest_word", longest_word), ("count_vowels", count_vowels)]:
        r = random.Random(name)
        tests = []
        for inp in gen(r):
            p = subprocess.run([sys.executable, str(TASKS / name / "reference/main.py")], input=inp, capture_output=True, text=True, check=True)
            tests.append({"input": inp, "output": p.stdout})
        (TASKS / name / "tests.json").write_text(json.dumps(tests, indent=1) + "\n")
        print(f"{name}: {len(tests)} hidden tests")


if __name__ == "__main__":
    main()
