# Security policy

## Reporting a vulnerability

Please do not open a public issue for a security problem. Use GitHub's private vulnerability
reporting instead: the **Security** tab of this repository, then **Report a vulnerability**.

Include the smallest program or input that shows the problem, the output of `sigra --version`,
and what you expected to happen. You will get an answer as soon as the maintainer can review it.

## What counts

- A program that compiles without errors but uses memory after it is freed, reads or writes out
  of bounds, or performs an effect its signature does not declare.
- Input that makes the compiler crash, hang or write files it should not.
- Problems in the runtime (`runtime/sigra_rt.c`) or in the code the compiler generates.

## What does not count yet

The effect system makes a program's authority visible and checked by the compiler. It is not a
sandbox: Sigra 0.3 does not claim to contain hostile code, and foreign functions declared with
`extern "C"` are trusted as declared. Reports about these limits are still welcome as issues.
