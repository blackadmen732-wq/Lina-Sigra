<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/sigra-emblem-white.png">
    <img src="assets/brand/sigra-emblem-black.png" alt="The Lina Sigra logo" width="128">
  </picture>
</p>

# Lina Sigra

Lina Sigra is a compiled, statically typed systems language in which the effects a function can
have on the world are part of its type. Memory is managed by ownership with scoped borrows: no
garbage collector, no reference counting, no lifetime annotations. Programs compile through Sigra's
own intermediate representation and LLVM to native executables.

The compiler is written for two readers: people and AI agents. Every diagnostic has a stable code,
a precise location and, where possible, a fix that a tool can apply. `sigra check --json` reports
them as data, so an agent learns facts from the compiler instead of guessing.

**Status: 0.3, an early compiler, with the first parts of 0.4.** The language follows a
[draft specification](spec/SPEC.md) and may change before 1.0.

```sigra
struct Account {
    owner: String,
    balance: Int,
}

impl Account {
    fn withdraw(mut self, amount: Int) -> Result<Int, String>
        requires amount > 0
        ensures self.balance >= 0
    {
        if amount > self.balance {
            return Err(f"{self.owner} has only {self.balance}")
        }
        self.balance -= amount
        Ok(self.balance)
    }
}

test "withdrawing more than the balance is refused" {
    var account = Account { owner: "fox", balance: 10 }
    assert(account.withdraw(20).is_err())
    assert(account.balance == 10)
}

test "a withdrawal must be positive" panics "precondition failed" {
    var account = Account { owner: "fox", balance: 10 }
    account.withdraw(0)
}

fn main() uses console {
    var account = Account { owner: "fox", balance: 100 }
    for amount in [30, 90] {
        match account.withdraw(amount) {
            Ok(left) => println(f"withdrew {amount}, {left} left")
            Err(e) => println(f"refused: {e}")
        }
    }
}
```

`withdraw` takes `mut self`, so it may change the account, which must therefore be a `var`. It
states what it requires and guarantees, and those contracts are checked at run time. The tests
are part of the language: `sigra test` runs each one in its own process, and the second test
passes only if the contract stops the call. It has no `uses`
clause, so it cannot print, read files or touch the network. `main` declares `uses console`, and
the compiler rejects any function that performs an effect it has not declared.

## What the language gives you

- **Memory safety without a collector.** Every value has one owner. Parameters borrow by default;
  a parameter that may change its argument is declared `mut` and passed as `mut x`, so the call
  site shows it. The compiler rejects use after move, aliasing of mutable arguments and changes to
  a list while it is being iterated over.
- **Visible authority.** Effects such as `console`, `fs.read`, `fs.delete`, `net.connect` and
  `model` are declared in signatures and checked through every call. Reading files never implies
  deleting them. `sigra effects app.sg` prints everything a program can touch, and `sigra run`
  grants only `console` unless told otherwise.
- **No undefined behaviour in safe code.** Integer overflow, out-of-bounds indexing and failed
  contracts stop the program with a message naming the source location. Evaluation order and
  float printing are defined.
- **Familiar syntax.** Braces, `fn`, `let`/`var`, `match`, `Option`/`Result` with `?`, generics with
  bounds, f-strings. No semicolons, no null, no exceptions.
- **Numbers of every size.** `Int` and `Float` by default; `Int8` to `Int32`, `UInt8` to `UInt64`
  and `Float32` for data formats, hashing and C libraries. A literal takes the type it needs
  (`x + 1` with `x: UInt8`), types never mix silently, and conversions are explicit and checked:
  `n.to_uint8()` stops the program if `n` does not fit, `n.try_to_uint8()` returns an `Option`.
- **Tests in the language.** `test "what it checks" { ... }` items are type-checked with the code
  and run by `sigra test`, each in its own process. `panics "text"` tests that a contract or a
  check stops a bad call.
- **A standard library.** Files behind the `fs.read`, `fs.write` and `fs.delete` effects; `Map`
  and `Set` that keep insertion order; dates, times and durations in `std.time`.
- **Interop through the C ABI.** `extern "C"` blocks call C, C++ and Rust libraries with numbers
  of every size, booleans, strings (as C strings), lists of numbers (as a pointer and a length),
  C structs (by value, as clang passes them, or by pointer) and out-parameters. Raw pointers to
  C data (`Ptr<T>`, opaque handles such as `FILE *`) are read and written only inside `unsafe`
  blocks, and every `unsafe` block states its effects. Callbacks go both ways: a Sigra function
  handed to C (`qsort`, `atexit`, a struct of handlers) is an `extern "C" fn(...)`, and its
  effects count where it is handed over. `sigra bind` writes the declarations from a C header.

## Quick start

You need Rust (to build the compiler) and clang (the compiler's backend). Sigra is tested on
Linux x86-64.

```bash
cd compiler && cargo build --release
```

```bash
./target/release/sigra run ../examples/hello.sg
```

New to Sigra? The [tutorial](docs/TUTORIAL.md) builds a small project step by step.

A project is a directory with a `sigra.toml`. Inside one, commands need no file name:

```bash
sigra new hello && cd hello
sigra run        # builds and runs src/main.sg
sigra test       # runs its tests
sigra build      # writes build/hello
```

```toml
[package]
name = "hello"
version = "0.1.0"
main = "src/main.sg"          # the entry module

[build]
output = "build/hello"
link = ["c/rates.o", "-lm"]   # C, C++ or Rust code to link; paths are relative to the project

[run]
allow = ["fs.read"]           # effects `sigra run` grants (console always is)

[test]
allow = ["fs.read"]           # effects `sigra test` grants
timeout = 10                  # seconds per test

[dependencies]                # other Sigra projects, imported by name: `import geometry`
geometry = { path = "../geometry" }
money = { git = "https://example.com/money.git", tag = "v1.2.0" }
```

Command-line options add to these (`--link`, `--allow`) or replace them (`-o`, `--timeout`).
Unknown tables and keys are errors, with a suggestion for a misspelt one.

`sigra add` adds a dependency; `sigra fetch` clones the git ones into `.sigra/deps/` and pins
each to a commit in `sigra.lock`, which you commit. Building never touches the network, and
later fetches give the pinned commits until `sigra fetch --update`. A dependency's code is
checked like your own, so its effects show in your functions' signatures and in `sigra effects`.

| Command | What it does |
| --- | --- |
| `sigra new PATH` | Start a project: `sigra.toml`, `src/main.sg` with a test, `.gitignore` |
| `sigra add NAME --path DIR` / `--git URL [--tag T]` | Add a dependency to `sigra.toml` and fetch it |
| `sigra fetch [--update]` | Fetch the git dependencies at the commits `sigra.lock` pins (`--update` pins them again) |
| `sigra run FILE [ARGS]` | Compile and run. `--allow fs.read,clock` or `--allow-all` grants effects |
| `sigra test FILE` | Run the `test "..." { }` items, each in its own process; `--filter`, `--json` |
| `sigra build [-o OUT] FILE` | Build an executable. `--emit-ir` and `--emit-llvm` print the intermediate forms; `--link` passes a library to the linker |
| `sigra check [--json] FILE` | Report errors and warnings, with fixes |
| `sigra fix FILE` | Apply the machine-applicable fixes |
| `sigra fmt [--check] PATH...` | Lay out source files the one canonical way (`--check` reports instead of writing) |
| `sigra repair [--apply] FILE` | The smallest change that makes the failing tests pass, found by fault localization and verified by the tests; or where the fault probably is |
| `sigra review [--all] [--base REV]` | Review a change: errors explained, new effects with their call paths, contract and test changes, regressions, the likely fault and a verified fix. Never edits or pushes; `--markdown` is a pull request comment, and [`integrations/github`](integrations/github/README.md) runs it on every pull request |
| `sigra explain E0501` | Explain an error code (`--list` lists them all; `--lang es` in Spanish) |
| `sigra lsp` | A language server for editors: diagnostics as you type, hover, go to definition, outline, formatting and completion. [`integrations/vscode`](integrations/vscode/README.md) is the VS Code extension |
| `sigra inspect [--json] FILE [NAME]` | Signatures, effects, contracts, callers and callees |
| `sigra effects [--json] FILE` | The program's effect footprint, per function |
| `sigra symbols [--json] FILE [QUERY]` | Every module, function, type, field and constant, with its location |
| `sigra graph [--json \| --dot] FILE` | Imports, calls with call sites, and which types each function uses |
| `sigra impact [--json] FILE NAME` | What a change to a function or type can affect |
| `sigra deadcode [--json] FILE` | What can be deleted or narrowed (including `uses` clauses broader than needed), with a confidence |
| `sigra bind [--all] HEADER.h [-o OUT.sg]` | Sigra Bridge declarations from a C header, read by clang; what cannot be bound yet is listed with the reason |
| `sigra index [--check] FILE` | All of this in one deterministic file (`.sigra/index.json`), and whether it is current |
| `sigra task init / check` | The stop protocol: a task names the tests that define "done"; `check` says DONE, CONTINUE or STOP |
| `sigra gate [--test] [--base REV] FILE` | What a change did since a git revision, and a pass or fail verdict: failing tests fail it; new permissions, foreign code, weakened contracts and edited or deleted tests must be approved |

The commands for tools and agents, and their JSON formats, are described in
[`docs/AGENT_INTERFACE.md`](docs/AGENT_INTERFACE.md). They also work on programs that do not
compile yet. Set `SIGRA_CC` to choose the clang binary. Tests: `cd compiler && cargo test --release`.

## Status in numbers

- **Tests:** 545 conformance programs (valid and invalid, each with its expected output or exact
  error codes), 5,000 fuzzed programs with no compiler crash, C/C++/Rust interop with callbacks
  both ways, C ABI tests against clang, and unit tests.
- **Performance:** on seven workloads (2026-12-02), Sigra takes 0.50× to 1.73× the run time of
  C++ compiled with clang `-O2`, while checking overflow and bounds everywhere. Sorting a million
  integers went from 130 ms to 34 ms (a radix sort), string building from 48 ms to 34 ms, and the
  sieve from about 100 ms to 57 ms. It is slower on tight integer recursion, where one opt-in
  `wrapping_add` makes it as fast as C++; [`benchmarks/README.md`](benchmarks/README.md) explains
  why. We make no claim to be faster than C++ or Rust.
- **Size:** executables of about 17 KiB (unused runtime code is left out); builds of a benchmark take
  about 0.1 s, and about 5 ms when nothing has changed (builds are cached by the SHA-256 of
  everything that goes into them; `SIGRA_NO_CACHE=1` turns that off).

## Repository

| Path | Contents |
| --- | --- |
| [`docs/TUTORIAL.md`](docs/TUTORIAL.md) | A tutorial: the Black Fox desk, from a first line to a tested project (every example in it is run by the tests) |
| [`spec/SPEC.md`](spec/SPEC.md) | The language specification (draft 0.4) |
| [`docs/DESIGN.md`](docs/DESIGN.md) | Why the language is designed this way |
| [`docs/AGENT_INTERFACE.md`](docs/AGENT_INTERFACE.md) | The commands for agents and tools, and their JSON formats |
| [`docs/AUDIT.md`](docs/AUDIT.md) | Audit of the 0.2 preview and what was kept |
| [`PLAN.md`](PLAN.md) | The roadmap: Core, developer tools, Intelligence Fabric, Robotics |
| `compiler/` | The compiler, in Rust, without third-party dependencies |
| `runtime/` | The C runtime linked into every program |
| `stdlib/` | The prelude (`Option`, `Result`) and the standard modules (`std/time.sg`), written in Sigra |
| `tests/conformance/` | The conformance suite |
| `examples/` | Example programs with their expected output, and `examples/desk`, a project that reads a file and calls C and Rust |
| `interop/` | Sigra Bridge examples in C, C++ and Rust |
| `benchmarks/` | The benchmark lab: Sigra, Rust, C++, Go and Python |
| [`preview/`](preview/README.md) | The original 0.2 preview: Python interpreter, Sigra Wire and the word registry |
| `assets/brand/` | The logo: the mark and the emblem on black, and the emblem on transparent backgrounds |

The 0.2 preview still runs and keeps its tests:

```bash
cd preview && python3 -m unittest discover -s tests
```

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md). Contributions are signed off under the Developer
Certificate of Origin. Report security problems privately, as described in
[`SECURITY.md`](SECURITY.md). Everyone taking part follows the
[Code of Conduct](CODE_OF_CONDUCT.md).

## License

Copyright (c) 2026 Jahf Mark Aldonza.

Licensed under the Apache License, Version 2.0; see `LICENSE` and `NOTICE`. In short, you may use,
change and share this code, including in commercial and closed-source products, provided you keep
the copyright and license notices and mark files you changed. The license includes an express
patent grant. Programs you write in Sigra and compile with this compiler are yours, under any
license you choose.

Contributors keep the copyright in their contributions and license them under the same terms; see
`CONTRIBUTING.md`.

License history: until 2026-12-01 this repository was published under AGPL-3.0-only (and briefly
under MIT). Copies obtained under those licenses keep those terms. From 2026-12-01 the repository
is licensed under Apache-2.0.

This covers this repository only (the compiler, runtime, standard library, specification, Sigra
Wire, the word registry and the preview). EdgeBot, its strategies and its Decision Replay are not
part of it.

## Trademark

"Lina Sigra", "Sigra Code" and "Sigra Wire", and the Lina Sigra logo in `assets/brand/`, are
trademarks of Jahf Mark Aldonza. The Apache License does not grant permission to use these names
or the logo (section 6): a changed version must not be presented as the official Lina Sigra.
