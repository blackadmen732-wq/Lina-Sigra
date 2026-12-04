# Lina Sigra: the plan

Goal: make Lina Sigra a compiled, statically typed systems language that is fast and memory-safe,
whose effects are visible and enforced, and whose compiler is the source of truth for both people
and AI agents. The reasons behind the design are in [`docs/DESIGN.md`](docs/DESIGN.md). The rules
of the language are in [`spec/SPEC.md`](spec/SPEC.md).

Three rules apply to every milestone:

1. **Each milestone ends with something that works and is tested.** Nothing moves on with
   failing tests, and every language rule has conformance cases.
2. **No claim without a measurement.** Performance, safety and "easier for agents" claims wait
   for a benchmark that anyone can rerun.
3. **Core stands on its own.** The language, compiler and runtime never depend on an AI model,
   on ROS or on any one protocol. Those are tracks built on top of Core.

## Where it stands (2026-12-02)

The 0.3 foundation is built and tested. Python is no longer on the execution path. The work of
0.4 is done on this branch, and its exit criterion is met (see below); it is released when the
owner has reviewed and merged it.

| Area | State |
| --- | --- |
| Language | Draft specification (0.3, plus the 0.4 parts done): static types with local inference, sized numbers (`Int8`..`UInt64`, `Float32`) with checked conversions, structs, enums, generics with bounds, exhaustive `match`, `Option`/`Result`/`?`, modules, ownership with scoped borrows (`mut`/`own` parameters, partial moves, exclusivity), effects (`uses`), contracts (`requires`/`ensures`) |
| Compiler | Rust, no third-party dependencies. Front end, type, ownership and effect checking, Sigra IR (independent of LLVM), optimizer, textual LLVM IR, clang at `-O2`, small C runtime |
| Agent interface | `sigra check --json` (diagnostics with stable codes and machine-applicable fixes), `sigra fix`, `sigra explain`, `sigra inspect --json`, `sigra effects`, code intelligence (`sigra symbols`, `sigra graph`, `sigra impact`, `sigra deadcode`, `sigra index`), the test runner `sigra test`, the quality gate `sigra gate` and the stop protocol `sigra task` (see [`docs/AGENT_INTERFACE.md`](docs/AGENT_INTERFACE.md)) |
| Sigra Bridge | `extern "C"` calls into C, C++ and Rust with numbers of every size, `Bool`, strings, lists of numbers, C structs, raw pointers inside `unsafe`, and callbacks both ways, tested (C structs against clang's own calling convention, in calls and in callbacks); `sigra bind` writes the declarations from a C header |
| Tests | 21 unit tests, 545 conformance programs (valid and invalid), C ABI tests against clang (calls and callbacks), a sort test against a reference, a binding-generator test, example programs, 5,000 fuzzed programs, interop, code intelligence, dead-code, gate, stop-protocol and test-runner tests, and 26 tests of the 0.2 preview |
| Performance | 0.50× to 1.73× the run time of C++ on seven workloads (2026-12-02), while checking overflow and bounds everywhere. Slower on recursion-heavy integer code, where an opt-in `wrapping_add` closes the gap ([`benchmarks/README.md`](benchmarks/README.md)); executables of 17–21 KiB |
| License | Apache-2.0, with a DCO sign-off for contributions |

## Track A: Lina Sigra Core

### 0.3 "foundation" (done on this branch)

- Audit of the 0.2 code, design rationale, draft specification.
- The compiler pipeline and runtime described above, with panics that name the source location
  and exit with status 101.
- Conformance suite, fuzzing, benchmark lab, examples.
- **Still to do before 0.3 is released:** owner review and merge; tests running on every push
  (blocked on GitHub Actions billing, see Owner actions); a tagged release with prebuilt
  binaries for Linux x86-64.

### 0.4 "real programs"

Ordered by the owner's priorities: types and compiler first, then interop, then the agent
interface.

1. **Sized numbers** (done): `Int8`, `Int16`, `Int32`, `UInt8`..`UInt64` and `Float32`, with
   `Int64` and `Float64` as other names for `Int` and `Float` (spec §3.6). Literals take the type
   the context expects; types never mix; conversions are explicit and checked (`to_uint8()`
   panics, `try_to_uint8()` returns an `Option`); overflow panics in every type, and
   `wrapping_add`/`sub`/`mul` wrap on request. Constants, patterns, the C ABI (`int8_t` ..
   `uint64_t`, `float`) and display (shortest `Float32` form) follow. 50 conformance cases.
   Left for later: ranges over sized integers, `checked_add`-style methods, `Decimal`.
2. **Standard library** (done): files behind `fs.read`/`fs.write`/`fs.delete` (`read_file`,
   `write_file`, `append_file`, `create_dir`, `delete_file`, `file_exists`, `list_dir`, failing
   with an `Err` that names the path); `Map<K, V>` and `Set<T>` (hash tables that keep insertion
   order, any key type, `m[key]` as a place); dates and durations in `std.time`, the first
   standard module (`import std.time`, written in Sigra, checked against Python's `datetime`
   over years 1 to 9999); `List.extend`; `String.with_capacity` and `push_byte` (a `String` is
   its own builder); `env_var`.
3. **Sigra Bridge step 2:** strings and byte buffers across the C ABI (done: a `String`
   parameter is a `const char *`, a `List` of numbers a pointer and a length, writable with
   `mut`; `String` and `Option<String>` results copy a C string; tested with C, Rust and libc),
   structs with C layout (done: `struct` items inside `extern "C"` blocks, passed and returned by
   value exactly as clang does on x86-64 System V, or as a pointer when `mut`; a test compares
   the declarations with clang's for random structs and round-trips their values through C), a
   binding generator that reads C headers (done: `sigra bind`, using clang to read the header;
   the bindings of 18 system headers compile, and what cannot be bound is listed with the
   reason), raw pointers inside `unsafe { }` (done: `Ptr<T>` to C data and opaque C types,
   reads and writes and pointer-taking foreign calls only in `unsafe` blocks, every unsafe block
   stating its effects, `mut` out-parameters, and `sigra gate` asking approval for new unsafe
   code; `sigra bind` now also binds pointers, so `stdio.h` gives 77 functions), and callbacks
   (done: `extern "C" fn(...)` types; a Sigra function handed to C gets a C entry point and its
   effects count where it is handed over; function pointers from C are called inside `unsafe`;
   `Option<extern "C" fn>` for null; `sigra bind` binds function-pointer parameters, results and
   fields; tested with libc's `qsort`, `bsearch`, `atexit` and `signal`, with C and Rust, and
   with 240 random struct signatures that C passes to Sigra callbacks). Rust through
   `extern "C"`, C++ through C shims. Compatibility tests for every supported shape run in the
   test suite. **Step 2 is done.**
4. **The costs the benchmarks found:** a specialised sort per element type (done: one stable
   sort per `Ord` element type in the runtime, radix for numbers; the `sort` benchmark went from
   130 ms to 34 ms), formatting straight into the destination string (done: `s += f"..."` and
   `s.push(f"...")` append each part to `s` when that cannot change the result, and integers are
   formatted without `snprintf`; the `strings` benchmark went from 48 ms to 34 ms), opt-in wrapping arithmetic
   for proven-safe hot loops (done: `wrapping_add`, `wrapping_sub` and `wrapping_mul` on every
   integer type; one `wrapping_add` takes `fib` from 53 ms to about 30 ms, level with C++).
   **Done.** Each fix ships with before and after numbers (in
   [`benchmarks/README.md`](benchmarks/README.md)). Found on the way: executables went from 57–78
   KiB to 17 KiB by leaving out unused runtime code, long constant list literals compile about
   90× faster, `List.filled` no longer calls `memcpy` per element (the `sieve` benchmark went from
   about 100 ms to 57 ms), and the expected type now fixes a generic call's type arguments
   (`let xs: List<Float32> = List.filled(3, 1.5)`).
5. **Projects and tools:** a project file (done: `sigra.toml` names the entry module, the
   output, link arguments and granted effects; every command works without a file name inside a
   project; `sigra new` starts one; mistakes are reported with the line and a suggestion),
   `sigra fmt` (done: one canonical
   layout that keeps lines and comments; it never changes the tokens or where statements end,
   which the tests check on every conformance program and on 1,500 scrambled layouts of them),
   multi-file builds with caching (done: an executable is cached by the SHA-256 of everything
   that goes into it, the LLVM IR of all modules, the runtime, flags, C compiler, link
   arguments and the files they name; an unchanged program builds in about 5 ms instead of about
   110 ms, and a change to any module or linked file rebuilds it). **Done.** (`sigra test` is done: `test` items, each run in its own process, with `--json`.)
6. **Documentation:** a tutorial built around the Black Fox desk example (done:
   [`docs/TUTORIAL.md`](docs/TUTORIAL.md), thirteen chapters from a first line to a tested,
   multi-module project that reads a file and calls C; a test runs every program in it and
   compares every output, error and test result it shows).

**Done when:** a multi-module program reads a file, calls a C library and a Rust library through
the Bridge, passes `sigra test`, and the benchmark lab shows no regressions. **Met on
2026-12-02:** [`examples/desk`](examples/desk) is a project of two modules that reads its week
from a file and calls a C library (statistics) and a Rust library (a trend); it passes its seven
tests, and `compiler/tests/acceptance.rs` builds it from a clean copy and checks its tests, its
output and its effects. In the benchmark lab, no workload is slower than on 2026-12-01 beyond
the run-to-run noise, and `sort`, `strings` and `sieve` are faster by measured fixes
([`benchmarks/README.md`](benchmarks/README.md)).

### 0.5 "references, regions and concurrency"

- First-class references with lifetimes inferred inside functions and declared only at API
  boundaries (spec §15.2).
- Regions (`region r { ... }`), shipped with the allocation benchmark that justifies them.
- Structured concurrency (`scope { spawn ... }`) on the same ownership rules, with multithreaded
  benchmarks.
- A WebAssembly backend and an IR interpreter (for replay and testing), both from Sigra IR.

### Later in Core

Verification of contracts (static proof of simple `requires`/`ensures`), a debugger, debug
information, incremental compilation, more targets (ARM64, then microcontrollers for Track B).

## Track D: developer platform and agent tools

The compiler is the source of truth: agents read facts from it instead of guessing. The order
follows the owner's latest direction: understand the code first, then gate changes, then review
and repair. The principle for every tool: **understand before changing, change only what is
necessary, verify before declaring success, stop when the objective is achieved.**

| Step | What | State |
| --- | --- | --- |
| D1 | Agent interface: JSON diagnostics with fixes, `explain`, `inspect`, `effects`, `fix` | Done (0.3) |
| D2 | **Sigra Code Intelligence:** `sigra symbols`, the call and dependency graph with call sites (`sigra graph`, also as Graphviz), change impact (`sigra impact`), and a deterministic project index with a staleness check (`sigra index`), all working on code that does not compile yet. `sigra deadcode` reports what can be deleted or narrowed with a confidence (high: nothing depends on it, proven by deleting every high finding in the tests; medium: observable but unused; low: public API), including `uses` clauses broader than needed | Done |
| D3 | **Quality Gate (Sigra Gate):** `sigra gate` compares the program with a git revision or an older copy and reports what the change did: files and lines, functions and types added, removed or changed (bodies compared as tokens), new effects with the call path that explains them, newly trusted foreign code, contract clauses gained or lost, new warnings. It fails changes that add errors, effects or foreign code, or weaken contracts, unless approved, with optional API, warning and size budgets. With `--test` it runs the tests, and it fails changes that delete or edit existing tests unless approved | Done |
| D4 | **Stop protocol:** `sigra task init` records what "done" means: acceptance tests (fingerprinted), the base commit (pinned), what the change may do without asking, its budget and attempts. `sigra task check` answers DONE (including "no change was needed"), CONTINUE with what remains, or STOP when only a person can help: an edited or deleted acceptance test, a change that needs approval, a budget overrun, exhausted attempts, or no progress for three attempts. Tests that already failed are reported but not counted | Done |
| D5 | **Repair engine:** `sigra repair` applies the compiler's certain fixes first; otherwise it runs the tests with coverage, ranks functions by Ochiai suspiciousness (spectrum-based fault localization), tries single-token changes in the most suspicious ones (comparisons, off-by-one literals, range ends, `&&`/`||`, negated conditions, `min`/`max`, `+`/`-`), and accepts only a change after which every test passes and effects and foreign code are unchanged; it never edits tests or contracts, writes only with `--apply`, and stops with the ranked functions when nothing is found. Tested on a corpus of seven kinds of bug and five cases where the right result is to stop. Still to do: a tier where a model proposes larger patches from the same localization, checked the same way | Done |
| D6 | **PR Guardian:** `sigra review` reviews a change against its merge base with the compiler's facts: errors with the compiler's diagnostic and the error index's explanation (ownership errors included), new effects with their call paths, foreign and `unsafe` code, contract clauses lost or added, tests removed or edited, and the test results, each failing test marked as a regression, new, or failing already (which is not blamed on the change). For failing tests it gives the repair engine's localization and a verified fix, or partial fixes for independent faults. Output as text, JSON, a Markdown comment or GitHub annotations. `integrations/github/sigra-review.yml` runs it on every pull request (a template the owner turns on): the job that runs the code has a read-only token, a separate job keeps one comment up to date, and nothing is ever merged or pushed. Tested on real git repositories: a regression with its fix, a new effect, a lost contract, a use after move, a test that was already failing, a clean change, and only the touched projects reviewed | Done |
| D7 | **Localized diagnostics:** with `SIGRA_LANG=es`, terminal diagnostics are in Spanish (messages, labels, notes, help and fixes, through templates keyed by error code), and `sigra explain --lang es` gives every code's title and explanation in Spanish; the codes and the JSON stay the same. Every diagnostic the conformance suite produces is checked to have a translation. **Language server:** `sigra lsp` speaks LSP over standard input and output: diagnostics as the text changes, saved or not (an open file replaces the file on disk, also where another file imports it), hover with the signature and effects, go to definition across modules, the outline of a file, formatting with `sigra fmt`, and completion of names, keywords and members; a file without `main` is checked as a module. Tested by driving the server as an editor does. **VS Code extension** (`integrations/vscode`): highlighting (checked with VS Code's TextMate engine against every keyword of the lexer) and a client that starts `sigra lsp`, with settings for the compiler's path and the language of diagnostics; not on the Marketplace, which needs the owner's publisher account. **Package manager:** `[dependencies]` in `sigra.toml` (a path, or git with a tag, branch or commit), `import NAME` for a dependency's library module, `sigra add`, and `sigra fetch`, which checks out git dependencies (their own included) and pins each to a commit in `sigra.lock`; builds never fetch and refuse a checkout that is not the pinned commit. Tested with local git repositories. Not yet: a registry of published packages and version ranges, which wait for a decision on hosting | Done |

The **agent benchmark** ([`benchmarks/agents`](benchmarks/agents/README.md)) gives the same ten
coding tasks to an agent in Sigra, Rust, C++ and Python: four to implement, three to fix, and three
where the right result is to change nothing. It measures compile rate, hidden-test pass rate,
check runs and failed ones (repair rounds), tokens, and whether the agent leaves a correct program
alone. Every task has a reference solution in all four languages that passes every hidden test,
checked on each `cargo test`, together with a floor agent that changes nothing. A Claude adapter
is included. It has not been run with a model yet: that costs money and is the owner's step. "Easier
for agents" is claimed only once it shows that.

### Improvement rounds

Each round takes the weakest point the agent benchmark or the tests show, fixes it, and records the
measurement. Until the benchmark has been run with a model, the evidence is what writing the
benchmark's own solutions showed, labelled as such.

| Round | Weak point found | Change | Measured |
| --- | --- | --- | --- |
| 1 (2026-12-03) | Writing the ten Sigra reference solutions: `'('` was a lexer error whose hint (double quotes) led to a type error, since `byte(i)` is an `Int`; there was no `split_whitespace`, and the suggested fix for it was `split`, which takes a separator, so applying the fix caused the next error; `'text'` (Python's quotes) gave two errors and no fix | Character literals (`'a'`, `'\n'`: an ASCII byte as an `Int`, §1.6, E0107 for the rest, with a fix to double quotes for text); `String.split_whitespace()`; a misspelt method is fixed only to one taking the same number of arguments | Each of the three habits went from one or two errors with no working fix to compiling, or to one error whose fix compiles (`tests/habits.rs`). The Sigra reference solutions shrank from 5,672 to 5,468 bytes, with no byte codes like `40` for `(` left in them |
| 2 (2026-12-03) | `for word in line.split_whitespace() { best = word }` was E0502 (moving out of a loop variable that borrows), although the list is a temporary nothing else can see; the fix (`.clone()`) worked, but cost a repair round and a copy | A `for` over a temporary list (a call, method call or list literal) consumes it and the loop variable owns each element (§8 O4). It is lowered as one reverse, then taking the last element each time, so `break` and `return` drop exactly the elements not yet visited | The pattern compiles with no change; a loop over a variable still borrows (E0502), both in the conformance suite. valgrind finds no leak or double free with `break`, `continue`, `return` and nested lists (`tests/habits.rs`). Over 2,000,000 words, median of 5 runs: 166 ms against 170 ms with `.clone()`, the same peak memory: no measurable cost |
| 3 (2026-12-03) | No test checked memory. Ownership promises no leaks and no double frees, but only one test ran a program under valgrind. Running the whole conformance suite under valgrind found two leaks: a consuming `match` that moved a field out of a recursive enum (`Node(l, x, r) => l`) never freed the heap boxes the fields lived in, and moving a recursive field out of a struct (`let rest = n.next`) leaked its box the same way | A `FreeBox` step in the IR frees a boxed field's box after its contents are moved out or dropped (partial moves out of enums and structs, and the end of scope of a struct whose fields are tracked one by one). `conformance_suite_under_valgrind` runs every conformance program under valgrind on each `cargo test` where valgrind is installed: any invalid access fails, and any leak in a program that ends normally | Under valgrind, the suite went from 2 failing cases (`generics.sgt` and `types.sgt`, both recursive enums) to none, across 554 cases, plus a new case covering both leaks. The valgrind run adds about 45 seconds to `cargo test` on 4 cores. The `binary_trees` benchmark borrows in its `match`, so it does not reach this path |
| 4 (2026-12-03) | Six small programs written from Rust and Python habit, before reading the specification (word count, number stats, reversing words, anagram groups, FizzBuzz, closest points). Two built. The other four stopped at an error with no fix (`Map::new()` gave "expected the end of the line, found `:`"; `&String`, `&x`, `let mut`, `.iter()`, `.chars()`), or built and printed `{k}` literally, since a plain string with braces is not an f-string. A `;` on a line also hid that line's other errors, so the next check showed new ones | Fixes for each Rust or Python form whose Sigra form is certain (§14): `::` → `.`, `&T` → `T`, `&mut T` → `mut name: T`, `&x` → `x`, `let mut` → `var`, `.iter()` removed, `.chars()` → `.split("")`, `.length()`/`.size()`/`.count()` → `.len()`, `.append`/`.add` → `.push`, `.clone()` where a bare name was moved; W0108 for `"{x}"` with a fix to `f"{x}"`; `List.sum()` for `Int` and `Float`; a help for `for (k, v) in m`. A lexical error with a fix no longer hides the parser's errors on its line | With the compiler before this round, 2 of the 6 programs built; with this one, all 6 build with `sigra fix` alone and print the right output (`tests/habits/`, checked on each `cargo test`). `reverse.sg`: the first check went from 5 errors with 4 fixes and a second round of errors with none, to 7 errors with 7 fixes in one check |
| 5 (2026-12-03) | Six more programs from habit, on structs, enums, generics and `Option` (a bank account, a generic stack, shape areas, character classes, the longest line, a grade report). Two built. `Vec<&str>`, `println("error: {}", e)` and `ref b` had no fix; the fix for moving a borrowed parameter into a struct, `.clone()`, broke the shorthand `Account { name }` into invalid syntax, and in a generic `push(x: T)` it led to a second error (`T` is not `Clone`); `Some(b) => if line.len() > b.len() { best = Some(line) }` was E0507 although `b` is not used after the assignment | Fixes: Rust collection type names, `ref`/`mut` in patterns, `println` with format arguments or Python's several values (one f-string), clone fixes that keep the field name in shorthand, and `own` instead of `.clone()` for a type parameter without `Clone`. Inside a match arm the matched variable may now be assigned; the arm's borrowing bindings become stale (E0507 on a later use), transitively through matches on them, and the assignment is still refused while a loop borrows from it. A closure gets an E0202 that says Sigra has none | With the compiler of round 4, 2 of the 6 programs built; with this one, 5 do, with `sigra fix` alone and the right output (added to `tests/habits/`); the round-4 six still pass. The stale-binding rule is in the conformance suite (allowed case, use after assignment, a nested match, a loop), all clean under valgrind. Left: the grade report sorts with a closure (`sort_by(|a, b| ...)`); Sigra has no function values, so that needs a language decision (closures, or functions as values for `sort_by`) |
| 6 (2026-12-03, the owner's decision after round 5) | Sorting records by a field could not be written: Sigra had no function values, so `students.sort_by(...)` had nothing to take, and the grade report from round 5 needed a hand-written sort | Functions as values (§3.7): `fn(A, B) -> R` is a type; naming a plain top-level function without calling it gives a value that can be passed, returned, stored in fields, lists and maps, compared and called (`f(x)`, `(v.field)(x)`). Such a function may not perform effects (E0417), so the effect system stays whole. `List.sort_by(before)`, a stable merge sort that asks `before(a, b)`. No closures: a function value captures nothing. The closure error's help now shows the named-function form | The round-5 grade report, written as the closure error's help says, builds and prints the right output (`tests/habits/grades.sg`); 6 of the 6 round-5 programs now pass with `sigra fix` or that one help. New conformance file `functions.sgt` (values in fields, lists and returns, equality, strings and structs through a value, generic `sort_by`, contracts through a value, and each E0417 case) and `sort_by` cases, all clean under valgrind. Cost: on 2,000,000 integers, building and sorting take 244 ms with `sort_by(less)` against 51 ms with `sort()` (median of 5): a call per comparison, so `sort()` stays the choice for numbers and strings |
| 7 (2026-12-03, the owner's request after round 6) | With function values in place, turning a list into another list still needed a hand-written loop with `push`, the step programs from other languages most often write as `map` or `filter` | `List.map(f) -> List<U>` and `List.filter(keep) -> List<T>` (§11.4), taking the same function values as `sort_by`. Both leave the list unchanged; `filter` copies the elements it keeps | New conformance cases: Int to Int and to String, structs, an empty list, the original unchanged, a chain `filter(...).map(...).sum()`, a wrong parameter type and a non-Bool result (E0401), and a function with effects (E0417); all clean under valgrind. Cost: on 2,000,000 integers, `map(double)` plus `filter(even)` with building the list take 39 ms against 25 ms for the same loops written by hand (median of 5): one call per element |
| 8 (2026-12-03, scheduled round) | A new set of six programs written the way Python and Rust programmers write them built with `sigra fix` alone in 1 of 6 cases: Python's `strip`/`upper`, Rust's `parse::<i64>()`, `xs.iter().min()` (lists had no `min`/`max`), `&self`, `vec![...]`, `x as f64` and `for (i, x) in xs.iter().enumerate()` had no fix, and `let s = xs[i]` on a list of strings had no fix either | `List.min()` / `List.max()` (§11.4). Fixes: method names from other languages (`strip`, `upper`, `to_uppercase`, `startswith`, `to_owned`, ... to the Sigra name, only when the receiver has it); `::<T>` removed, and `parse::<i64>()` / `parse::<f64>()` become `parse_int()` / `parse_float()`; `vec![` becomes `[`; `println!(` loses the `!`; `&self` / `&mut self` become `self` / `mut self`; `x as f64` becomes `x.to_float()` (and the other number types to their `to_X()`); a `for (i, x) in xs.iter().enumerate()` or Python `for i, x in enumerate(xs)` header becomes `for i in 0..xs.len()` with `let x = xs[i]`; moving out of a list element gets a `.clone()` fix; `Vec.new()` / `HashMap.new()` as values become `List` / `Map` | The six programs now build with `sigra fix` alone and print the right output: 6 of 6, against 1 of 6 before (`tests/habits/`: upper, sum_lines, minmax, cart, numbered, errcount). All 18 programs of rounds 4 to 8 pass. New conformance cases for `min`/`max` (Int, String, Float, empty, E0409 for an unordered element) and for each new diagnostic; clean under valgrind; Spanish translations for every new text |
| 9 (2026-12-03, scheduled round) | A second new set of six programs in Rust habits built with `sigra fix` alone in 1 of 6 cases: `*m.entry(k).or_insert(0) += 1`, `#[derive(...)]`, `loop { }`, `&'static str`, `s.parse()` without a type, and `println!("{:?}", x)` / `println!("{}", m.get("k").unwrap())` had no fix (the f-string fix refused format specs and string literals inside arguments, although f-strings accept both) | Fixes: a dereference `*` is removed, and `*m.entry(k).or_insert(d) += x` (or `-=`) becomes `m[k] = m.get_or(k, d) + x`; an attribute line is removed (every struct and enum already has `==`, `clone` and printing); `loop {` becomes `while true {` and is read as one, so it causes no further errors; a lifetime after `&` is removed; `s.parse()` becomes `s.parse_int()` (the help names `parse_float`); `.collect()` on a list is removed like `.iter()`; the format-string fix keeps `{:?}` and `{:.N}` holes and accepts string literals in its arguments | The six programs now build with `sigra fix` alone and print the right output: 6 of 6, against 1 of 6 before (`tests/habits/`: entry_count, derive_point, join_lines, loops, map_set, classify). All 24 programs of rounds 4 to 9 pass. Conformance cases for each new diagnostic; Spanish translations for every new text |
| 10 (2026-12-03, scheduled round) | A third new set of six programs, in Python, JavaScript, Go and C++ habits, built with `sigra fix` alone in 1 of 6 cases: Python's `len(x)`, `int(s)`, `str(n)` and `" ".join(xs)`, JavaScript's `const`, `.length`, `===` and `console.log`, Go's `x := 5`, `var y Int = 2` and `fmt.Println`, C-style `for (int i = 0; i < n; i++)` loops (whose semicolons the semicolon fix removed, leaving a broken header), and C++'s `push_back`, `front` and `back` had no fix; strings had no `replace` | `String.replace(from, to)` (§11.3). Fixes: Python built-in functions become the method for the argument's type (`len(x)` to `x.len()`, `int(s)` to `s.trim().parse_int().unwrap()`, `int(f)` to `f.to_int()`, `str(x)` to `x.to_string()`, `float`, `abs`, `min`, `max`); `sep.join(xs)` becomes `xs.join(sep)`; a C-style counting loop becomes `for i in a..b` (`..=` for `<=`); `sigra fix` now drops a fix that lies inside a larger one, so the loop rewrite is not undone by the semicolon fixes in its header; `x := v` becomes `var x = v`; `var y Int` gets its `:`; `const` in a function becomes `let`; `===` / `!==` become `==` / `!=`; `fmt.Println` / `console.log` become `println`; `.length` becomes `.len()`; `push_back` / `emplace_back` become `push`; `v.front()` / `v.back()` become `v[0]` / `v[v.len() - 1]` | The six programs now build with `sigra fix` alone and print the right output: 6 of 6, against 1 of 6 before (`tests/habits/`: py_builtins, js_find, go_sum, cpp_vector, py_strings, find_index). All 30 programs of rounds 4 to 10 pass. Conformance cases for `replace` (overlaps, empty pattern, no match) and for each new diagnostic, clean under valgrind; Spanish translations for every new text |
| 11 (2026-12-03, scheduled round) | Six larger Rust programs (enums with `Op::Add(n)` arms, `impl` blocks with `&mut self`, a generic over `&[T]`, a struct holding a `HashMap`, `Result` handling, string processing) built with `sigra fix` alone in 2 of 6 cases: Rust trait names as bounds (`PartialOrd`), slice types `&[T]`, `for &x in xs`, `m.get(k).copied()` and `format!(...)` had no fix | Fixes: `PartialOrd` / `PartialEq` / `Debug` / `Display` bounds become `Ord` / `Eq` / `Show`; `[T]` and `[T; N]` types become `List<T>`; `for &x in` loses the `&`; `.copied()` / `.cloned()` / `.as_ref()` on an `Option` are removed; `format!("x = {}", x)` becomes `f"x = {x}"` (the `!` first, then the call) | 4 of 6 now build and print the right output, against 2 of 6 before (`tests/habits/`: enum_ops, counter, largest, inventory); all 34 programs of rounds 4 to 11 pass. The other two need tuples (`Result<(i64, i64), String>`, `Ok((a, b))`) and closures (`chars().filter(\|c\| ...)`, `map_err(\|e\| ...)`), which Sigra leaves out by design; whether to add them is a language decision for the owner (see "Owner actions"). Conformance cases and Spanish translations for each new text |
| 12 (2026-12-04, scheduled round) | Nine programs in Sigra syntax with the ownership mistakes a newcomer makes (a string pushed twice, a field used after it was moved, an `own` parameter given the same value twice, a borrowed parameter or `self` changed, a `let` changed) built with `sigra fix` alone in 6 of 9 cases: a moved field, changing a borrowed parameter, changing through a read-only `self` and changing a `let` variable had a help but no fix | Fixes: a use of a field after it was moved clones it where it was moved (`u.name.clone()`); changing a borrowed parameter declares it `mut` (callers then get the existing `mut x` fix); changing through `self` declares the method `mut self`; changing a `let` variable declares it with `var` | 9 of 9 now build with `sigra fix` alone and print the right output, against 6 of 9 before (`tests/habits/own_*.sg`); all 43 programs of rounds 4 to 12 pass. Existing conformance cases cover the diagnostics; Spanish translations for the new fix texts |
| 13 (2026-12-04, scheduled round) | Six programs in Sigra syntax with type mistakes (`10.0 / n` with `n: Int`, an Int expression where a Float is declared or returned, `"count: " + n`, `let n: Int = s.parse_int()`, `return x` in a function returning `Option<Int>`, a Float compared with `len()` and used as an index) built with `sigra fix` alone in 0 of 6 cases: type mismatches and mixed operands had a help but never a fix, and some mismatches were reported twice | Fixes: an Int where a Float is expected becomes `x.to_float()` (`2` becomes `2.0`; `n / 2` becomes `(n / 2).to_float()`, which keeps Sigra's integer division, so the fix text shows exactly what it computes); in `Float op Int` the Int side converts; a number or Bool where a String is expected, or added to a String, gets `.to_string()`; an `Option<T>` where `T` is expected gets `.unwrap()` (the help names `match`, `if let` and `unwrap_or`); a `T` where `Option<T>` is expected becomes `Some(x)`. The type checker reports an identical error at the same place only once | 5 of 6 now build with `sigra fix` alone and print the right output, against 0 of 6 before (`tests/habits/ty_*.sg`); all 48 programs of rounds 4 to 13 pass. The sixth uses a Float as a list index; it is left with a help, because `.to_int()` truncates and could hide a real mistake. Spanish translations for the new texts |
| 14 (2026-12-04, scheduled round) | A probe of list and string methods that agents commonly call found 15 list methods missing (`slice`, `first`, `last`, `any`, `all`, `count`, `find`, `sorted`, `reversed`, `dedup`, `take`, `skip`, `position`, `truncate`, `retain`) and 10 string methods (`trim_start`, `trim_end`, `char_at`, `chars`, `split_once`, `index_of`, `rfind`, `to_list`, `reverse`, `compare`); each was a compile error with no fix | The prelude can now add methods to `List<T>` and `String` in Sigra itself (`impl<T: Bound> List<T>` in `stdlib/prelude.sg`), so library methods no longer each need runtime C and backend code. All 15 list methods and `trim_start`/`trim_end` are written this way, with bounds where they need them (`sorted` needs `Ord + Clone`, `count` needs `Eq`). Static functions in an `impl` still see `Self` | 15 of 15 probed list methods and 2 of 10 string methods now exist, against 0 of 25 before; a Rust-style program using `dedup`, `sorted().reversed().take(2)`, `first`, `any`, `count` and `retain` builds with `sigra fix` alone and prints the right output (`tests/habits/list_tools.sg`); all 49 programs of rounds 4 to 14 pass. New conformance cases cover each method, a panic for `slice` out of range and E0409 for `sorted` on unordered elements, all clean under valgrind. The other 8 string methods are left for a later round |
| 15 (2026-12-04, scheduled round) | Six programs with habits from Rust, Python, JavaScript and Java (`m.contains_key(k)`, `set.add(x)`, set union and intersection, `x.clamp(lo, hi)`, `signum`, `rfind`, `indexOf`, `charAt`, `compareTo`-style comparison, counting substrings, reversing a string, `s.chars().rev().collect()`, and `a.insert(1); a.insert(2)` on one line) built with `sigra fix` alone in 0 of 6 cases | Prelude methods can now go on `Int`, `Float`, `Set<T>` and `Map<K, V>` as well as `List<T>` and `String`. New methods: `clamp` and `signum` on Int, `clamp` on Float; `union`, `intersection`, `difference` and `is_subset` on sets; `char_at`, `index_of`, `rfind`, `count`, `reversed` and `compare` on strings. A method synonym can now point to one of several methods, the first the receiver has (`add` is `push` on a list and `insert` on a set); new synonyms include `contains_key`, `rev`, `indexOf`, `lastIndexOf`, `charAt` and `compareTo`. A `;` followed by another statement on the same line now becomes a line break instead of being deleted, and a `List<String>` where a `String` is expected gets a `.join("")` fix | 6 of 6 now build with `sigra fix` alone and print the right output, against 0 of 6 before (`tests/habits/seen_set.sg`, `set_ops.sg`, `clamp.sg`, `str_find.sg`, `str_misc.sg`, `palindrome.sg`); all 55 programs of rounds 4 to 15 pass. Conformance cases cover each method, the `char_at` and `clamp` panics and the two new fixes, clean under valgrind. Spanish translations for the new texts. `split_once` and map entries still wait on the tuples decision (Owner actions) |
| 16 (2026-12-04, scheduled round) | Six programs using operators from Python, C and JavaScript (`2 in xs and not (5 in xs)`, `2 ** 10`, `True` with `elif`, `i++` and `i--`, `n % 2 == 0 ? "even" : "odd"`, `w not in words`) and Rust's `while let` built with `sigra fix` alone in 1 of 6 cases: `and`, `or`, `not` and `elif` had a help but no fix, and `in`, `**`, `++` and `? :` stopped the parse with no fix | The parser reports each of these with a fix and then reads the code as the fix writes it, so the rest of the line is still checked: `and`/`or`/`not` become `&&`/`\|\|`/`!`, `x in xs` becomes `xs.contains(x)` (`not in` adds `!`), `a ** b` becomes `a.pow(b)`, `elif` becomes `else if`, `i++` becomes `i += 1` (the lexer joins a line ending in `+` to the next one, so the end of the statement is found in the text), and `c ? a : b` becomes `if c { a } else { b }` | 6 of 6 now build with `sigra fix` alone and print the right output, against 1 of 6 before (`tests/habits/py_ops.sg`, `py_elif.sg`, `js_incr.sg`, `ternary.sg`, `not_in.sg`, `while_let.sg`); all 61 programs of rounds 4 to 16 pass. Two test programs were corrected after the first measurement: Python's `7 // 2` became `7 / 2` (`//` starts a comment in Sigra, so it cannot be recognised), and `let none = None` got a type, which Rust requires as well. Conformance cases for each operator; Spanish translations for the new texts |
| 17 (2026-12-04, scheduled round) | Six Rust programs using enums, traits, `Result` handling, `impl Display`, a constructor and range patterns built with `sigra fix` alone in 1 of 6 cases. One problem was a wrong fix: `match s.parse::<i64>() { Ok(n) => Ok(n), ... }` on Sigra's `Option` left `n` unbound, and the similar-name fix then rewrote `Ok(n)` in the arm body as `Ok(s)`, a program with a different meaning | A pattern that does not match the value's type still binds its names, so their uses are not reported as unknown. A one- or two-letter unknown name gets a "did you mean" help but no fix, because such names are close to many others. `Ok(x)` / `Err(_)` arms on an `Option` get a fix to `Some(x)` / `None`, and `Some(x)` / `None` on a `Result` to `Ok(x)` / `Err(_)`. A range pattern `90..=100 =>` on a matched name becomes the guard `_ if n >= 90 && n <= 100 =>`. `u32`, `isize` and `long` get the `Int` fix, `println()` becomes `println("")`, and `use std::...` lines are removed. `trait`, `interface` and `impl X for Y` get a help that says what to write instead | 3 of 6 now build with `sigra fix` alone and print the right output, against 1 of 6 before (`tests/habits/result_match.sg`, `range_match.sg`, `counter_new.sg`); all 64 programs of rounds 4 to 17 pass, and the wrong `Ok(s)` fix no longer happens. The other 3 need user-defined traits, a custom display or enum variants with named fields; whether Sigra gets them is a language decision, added to Owner actions. Conformance cases and Spanish translations for the new texts |
| 18 (2026-12-04, scheduled round) | After round 17 found a fix that changed a program's meaning, 20 method names an agent might use by mistake were checked against the "did you mean" fix. 5 got a fix that builds but does something else: `pop_front` became `pop` (the other end), `push_front` became `push`, `trim_left` became `trim` (both sides), `sort_desc` became `sort` (ascending), `last_index` became `last` (a value, not an index); `max_by_key` became `max`, which does not build. 8 got a right fix | A similar name is now only a help, not a fix, when the written name has a word the suggestion lacks that changes the meaning (`front`, `left`, `desc`, `index`, `by`, `key` and similar). Exact fixes where Sigra has the method: `push_front(x)` / `unshift(x)` become `insert(0, x)`; `trim_left` / `lstrip` / `trimStart` become `trim_start`, and the right-hand ones `trim_end`; `substring` becomes `slice`. `pop_front` / `shift` get a help naming `remove(0)` and its panic on an empty list, but no fix, because `remove(0)` does not return an `Option` | Of the 20 names, 0 now get a fix that changes the meaning, against 5 before, and 12 get a right fix, against 8 before. The rest get a help only. New tests check that `pop_front`, `sort_desc`, `last_index` and `max_by_key` get no fix, that a one-letter name is never rewritten, and that the exact fixes build and print the right output; all 64 habit programs still pass. The fuzz test also found a crash that predates this round: `f = 3`, where `f` is a function, passed the type checker and stopped code generation; assigning to a function or a constant is now E0205, with conformance cases for both |
| 19 (2026-12-04, scheduled round) | Round 18's fuzz test found a crash that its fixed seed had missed for many rounds, so the fuzz test was run longer: 60,000 mutated programs over four other seeds found 2 more crashes in 1 of the 4 runs. An unterminated string ending in a non-ASCII letter (`"é`) made the lexer cut the text inside a character; `[1, 2].swap(0, 1)`, a method that changes its receiver called on a temporary, passed the checks and stopped code generation | The lexer steps back to a character boundary there. A method that takes `mut self` called on something that is not a variable, field, list element or map entry is now E0504, like a `mut` argument (the change would be lost with the temporary). The fuzz test takes `SIGRA_FUZZ_SEED` and `SIGRA_FUZZ_ROUNDS` for longer searches, mutates the habit programs as well (they reach the newest fix paths), and its noise now includes a non-ASCII letter, a tab and a single quote | 4 further runs of 15,000 mutations each (new seeds, the new noise) and the run that had crashed: no crashes. The default run stays at 2,500 mutations so the test suite keeps its time. Conformance cases for both crashes |

Next candidate: the agent benchmark itself. Its numbers come only from the reference and floor
agents until the owner runs it with a model; the next rounds should take their weak points from
those runs (which tasks fail in Sigra and not elsewhere, which diagnostics precede the failed
checks).

Tools in this track study open projects (SWE-agent, AutoCodeRover, Agentless, Semgrep,
OpenReviewer and open-weight code models) through their published papers, code and licenses.
They never use proprietary model weights or private source code without permission.

## Track C: Sigra Intelligence Fabric

Models make judgments; code makes decisions. A model call returns a typed value that the program
checks, and the decision is ordinary, testable, replayable code.

| Step | What |
| --- | --- |
| C1 | **Typed judgments (Sigra Judge):** a model call returns a declared type, such as a choice from an enum, a score in a range or a yes/no, validated before the program sees it. It runs under `uses model`, with existing model providers first |
| C2 | **Decision records and replay:** effect results, including model outputs, are recorded; replay reruns a decision exactly. Records are hash-chained and signed by the host (old problems #18, #19) |
| C3 | **Grants and budgets at run time:** limits on tokens, money and time; narrowing a grant, such as `fs.read` for one directory only |
| C4 | **Model router:** picks a model per judgment by measured accuracy and cost. Its own overhead is measured, not assumed |
| C5 | **Work graph:** tasks with dependencies, owners and verification steps, built on C1 to C4 |
| C6 | **Sigra Intelligence models:** an own model family only after C1 to C5 produce verified data. Training data is used only with consent |

**Sigra Rules** (bot decisions with receipts and replay, from the 0.2 plan) become ordinary Sigra
functions with contracts, running on C1 and C2, instead of a separate engine.

**Sigra Wire** (the Eldorian message codec) stays a protocol component. It is ported from Python
to a Sigra library, keeps its format, and uses the registry byte-for-byte as EdgeBot does.

## Track B: Sigra Robotics and embedded

Separate packages built on Core. ROS is never a dependency of Core.

1. `sigra-ros2`: a ROS 2 client library through `rcl`, on Sigra Bridge.
2. Physical-quantity types (units checked at compile time).
3. A real-time profile: no allocation in marked functions, bounded loops, deadline monitoring.
   This gives bounded behaviour, not certification.
4. Actuator effects (`uses actuator.motor`) so a program's physical authority is visible, and a
   digital twin that replays recorded runs.
5. Embedded targets: a runtime without the C library, cross-compiled through LLVM.

## Every known problem from the 0.2 plan

None is dropped. Status as of 2026-12-02:

| # | Problem (0.2 plan) | Now |
| ---: | --- | --- |
| 1 | Can't join text and a number | Fixed in 0.2; in 0.3, f-strings and `to_string()` (`+` stays strict) |
| 2 | No length of a list or text | Fixed in 0.2; `len()` in 0.3 |
| 3 | Lists can't be joined | Fixed in the 0.2 preview; in 0.3, `extend` comes with the 0.4 standard library |
| 4 | Fixed step limits the host can't set | Fixed in 0.2; native code has no step limits, and host budgets come in C3 |
| 5 | A user function can take a name the language needs | Fixed; 0.3 reserves planned keywords (E0207) |
| 6 | No version number | Fixed; `sigra --version` |
| 7 | Stress test not in the suite | Fixed; fuzzing runs in `cargo test` |
| 8 | No `stop`/`next` in loops | Fixed; `break`/`continue` |
| 9 | No records | Fixed; structs and enums |
| 10 | No declared input types | Fixed; static types |
| 11 | No modules | Fixed; `import`, `pub` |
| 12 | `es` and `o` mean different things in Code and Rules | Resolved by design: code uses familiar keywords, Rules become Sigra functions (Track C), Eldorian words stay in Wire and the registry |
| 13 | Error messages are English only | Done: Spanish with `SIGRA_LANG=es`, keyed by the stable error codes (D7) |
| 14 | Input arrives only as text | Fixed; `parse_int`, `parse_float` |
| 15 | No error handling | Fixed; `Result`, `Option`, `?` |
| 16 | No outside security review | Open: owner action before any sandbox claim |
| 17 | Rules engine lives in EdgeBot, with two copies of the codec | Open: Track C (Rules as Sigra functions, Wire as a Sigra library) |
| 18 | Receipts not chained or signed | Open: C2 |
| 19 | Replay not run daily, no approval step | Open: C2 and the D3 Gate |
| 20 | Rules can't use time windows, amounts or lists | Lists and amounts done in 0.3; dates and durations in the 0.4 standard library |
| 21 | Wire doesn't check sender, age or repeats | Open: Wire |
| 22 | Wire is text, so not small | Open: Wire binary form, measured |
| 23 | `pesa` can't send or receive | Open: Wire transport under the `net` effects |
| 24 | No shared table or router | Open: C4 router; the shared table on Wire |
| 25 | Decoder lower-cases words and drops punctuation | Open: Wire |
| 26 | No install and no `sigra` command | `sigra` command done; prebuilt release binaries with the 0.3 release |
| 27 | No written specification | Done: `spec/SPEC.md`, draft 0.3 |
| 28 | No tutorial or website | Open: tutorial in 0.4, website later |
| 29 | No editor support | Done: `sigra lsp` and the VS Code extension (D7); other editors can use the server directly |
| 30 | No automatic tests on GitHub | Open: owner action (Actions billing), then a workflow running `cargo test` |
| 31 | No contributor agreement or security policy | `CONTRIBUTING.md` (DCO) and `SECURITY.md` done; whether to add a CLA is an owner decision |
| 32 | Dictionary has no process for new words | Process in `CONTRIBUTING.md`; the registry has 440 entries, and the duplicate `starline` (4045 and 9018) awaits an owner decision |
| 33 | Voice mode not built | Later, on top of the language server |
| 34 | Trademark only claimed | Owner action |

## Owner actions

- Review this branch and merge it.
- Fix GitHub Actions billing, so tests run on every push here and in EdgeBot; merge EdgeBot
  PR #35 (Decision Replay).
- Have a lawyer review the relicensing to Apache-2.0 (any past contributor's consent) and decide
  between the DCO and a CLA.
- Publish a contact address for the Code of Conduct and for security reports.
- Decide on trademark registration (USPTO, about $350 per class).
- Decide on the `starline` duplicate in the registry, together with EdgeBot.
- Set the consent policy for any data used to train Sigra Intelligence models.
- Run the agent benchmark with a model (`benchmarks/agents/README.md`, "With Claude"); it is paid
  API use, so it waits for the owner's key and budget.
- Decide whether Sigra gets closures and tuples. They are the two habits the improvement rounds
  cannot fix: in round 11, 2 of 6 realistic Rust programs failed only on them
  (`map_err(|e| e.to_string())`, `chars().filter(|c| ...)`, `Result<(Int, Int), String>`).
  Function values (§3.7) cover the closure cases that capture nothing; a struct replaces a tuple.
- Decide whether Sigra gets user-defined traits (`trait Named { ... }`, `impl Named for Dog`,
  `impl Display for Point`) and enum variants with named fields (`Rect { w: f64, h: f64 }`).
  In round 17, 3 of 6 Rust programs failed only on these. Today the methods go in
  `impl Type { ... }`, the built-in bounds are `Eq`, `Ord`, `Clone` and `Show`, every type prints
  by its fields, and a variant holds positional values (`Rect(Float, Float)`).

## Honest limits

- Sigra is young. It has no package ecosystem yet, and models have seen far less Sigra than
  Rust or Python.
- Checked arithmetic costs time in tight integer recursion (about 1.9× C++ on `fib`). Sorting
  and string formatting are slower than C++ and Rust today.
- Borrows are scoped: references cannot be stored in structs yet, so some data structures need
  indices instead of pointers until 0.5.
- No concurrency yet. Tested on Linux x86-64 only; building programs needs clang.
- Effects make a program's authority visible and enforced by the compiler. They are not a
  sandbox until the runtime has had an outside review.
