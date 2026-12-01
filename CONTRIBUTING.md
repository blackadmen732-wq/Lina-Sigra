# Contributing to Lina Sigra

Thank you for helping. This file explains how contributions are licensed, how to build and test,
and the few rules that keep the language trustworthy.

## How your contribution is licensed

- Lina Sigra is licensed under the Apache License, Version 2.0 (`LICENSE`).
- **You keep the copyright in your contribution.** By submitting it, you license it under the same
  Apache-2.0 terms. That is section 5 of the license: "inbound = outbound".
- **Sign off every commit** with `git commit -s`. The `Signed-off-by:` line certifies the
  [Developer Certificate of Origin 1.1](https://developercertificate.org/): you wrote the change,
  or otherwise have the right to submit it under the project's license.
- No Contributor License Agreement is required at this time. If the project owner adopts one,
  it will be announced in this file before it applies to new contributions.
- Do not submit code copied from projects under incompatible licenses. Say where any third-party
  code comes from and list it in `NOTICE`.
- The names "Lina Sigra", "Sigra Code" and "Sigra Wire" are trademarks of Jahf Mark Aldonza and
  are not licensed by contributing (see `README.md`).

## Build and test

Requirements: Rust (stable), and clang with LLVM for building Sigra programs.

    cd compiler
    cargo build --release
    cargo test                   # unit tests + the conformance suite in ../tests/conformance

    ./target/release/sigra run ../examples/hello.sg

The Python preview has its own tests:

    cd preview && python3 -m unittest discover -s tests

## Rules for changes

1. **Language changes come with the specification and tests.** A change to syntax or meaning
   updates `spec/SPEC.md` and adds conformance cases in `tests/conformance/`: at least one valid
   program and one invalid program with its expected error code.
2. **Error codes are permanent.** Never reuse or renumber a code. Every new code gets an
   explanation in `compiler/src/codes.rs`, which is what `sigra explain` prints.
3. **The compiler never crashes on bad input.** Any input must produce a diagnostic. If you find a
   panic, add the input to the test suite.
4. **Performance claims need measurements.** Changes that claim to be faster include before and
   after numbers from `benchmarks/`.
5. **No new third-party dependencies in the compiler** without discussion in an issue first.
6. **Eldorian words follow the dictionary process.** The registry in
   `preview/lina_eldoria_lexicon.json` is shared byte-for-byte with EdgeBot. New words are
   proposed in an issue, reviewed, approved by the owner, then frozen.

## Reporting problems

- Bugs: open an issue with the smallest program that shows the problem and the output of
  `sigra --version`.
- **Security vulnerabilities: do not open a public issue.** Use GitHub's private vulnerability
  reporting ("Report a vulnerability" under the Security tab).

Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
