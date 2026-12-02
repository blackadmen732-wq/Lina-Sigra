# The Sigra benchmark lab

Seven workloads, each written in Lina Sigra, Rust, C++, Go and Python with the same algorithm and
the same output. `run.py` builds every version, refuses to report a time for a program whose
output differs from the others, and measures run time (median of 5 runs), peak memory (maximum
resident set size, through `measure.c`), build time and executable size. The latest numbers are
in [RESULTS.md](RESULTS.md).

```bash
(cd compiler && cargo build --release)
python3 benchmarks/run.py                  # everything, writes RESULTS.md
python3 benchmarks/run.py --runs 1 --only fib,sort --langs sigra,cpp
```

| Workload | What it stresses |
| --- | --- |
| `fib` | function calls, integer arithmetic (fib(35)) |
| `sieve` | a 10-million-element `List<Bool>`, indexing, bounds checks |
| `nbody` | structs in a list, floating point, `sqrt` (500,000 steps) |
| `binary_trees` | millions of small heap allocations and frees (depth 16) |
| `strings` | building, splitting and parsing a 2 MB string |
| `sort` | sorting a million integers |
| `matmul` | 200×200 matrix product over nested lists |

## Comparable settings

Build times are measured with Sigra's build cache off (`SIGRA_NO_CACHE=1`), so they are real
compiles; with the cache, an unchanged program builds in about 5 ms.

Sigra always checks integer overflow and list bounds. Rust in release mode checks bounds but not
overflow, so the lab also runs **`rust-checked`** (`-C overflow-checks=on`), the closest match to
Sigra's guarantees. C++ checks neither. Sigra and C++ both go through clang 18 at `-O2`;
`-ffp-contract=off` keeps C++ floating point identical to Sigra's, which never fuses operations.
The sorts are all stable sorts (Sigra's `sort` is stable).

## What the 2026-12-02 results show

From [RESULTS.md](RESULTS.md), on one 4-core cloud machine, after the fixes listed below:

- **Sigra runs at 0.50× to 1.73× the time of C++**, and 0.95× to 1.84× the time of
  overflow-checked Rust. It is faster than C++ on `sort` and `binary_trees`, and within about 10%
  on `sieve`, `nbody` and `strings`. `matmul` takes about 10 ms in every compiled language, where
  1–2 ms is noise.
- **Sigra is 20× to 50× faster than CPython on numeric code** (`fib`, `sieve`, `nbody`,
  `matmul`), 12× on `sort`, but only 3× on `binary_trees` and 2.8× on `strings`, where CPython
  spends its time in its own C code (allocation, string methods).
- **Peak memory is the lowest, or within 0.1 MiB of the lowest,** in five of seven workloads.
  Sigra uses more than the best on `strings` (every piece of `split` is its own string) and `sort`.
- **Executables are 17–21 KiB** (dynamically linked to libc), about the size of C++'s. **Builds
  take 0.07–0.12 s**, faster than rustc and clang++ on the same programs.
- Runs vary: `sort` took 31 ms in one full run and 39 ms in the next. Read single numbers with a
  10–20% margin, and the fixes below, each measured before and after on the same day, as the
  better guide to what changed.

The first run (2026-12-01) measured 0.84× to 1.94× the time of C++; the fixes below changed
`sort`, `strings` and `sieve`.

### Where Sigra is slower, and why

| Gap | Cause | Planned fix |
| --- | --- | --- |
| `fib`: 1.9× C++ | Checked addition. Without the check clang turns one of the two recursive calls into a loop; with it (in Sigra, and in Rust with overflow checks) it cannot. This is the price of R1 (no silent overflow). | Opt-in wrapping arithmetic (**available**, see below): one `wrapping_add` makes `fib` as fast as C++. The benchmark keeps the checked `+`. |
| `sort`: 1.5× C++, 3.2× Rust | The runtime's merge sort calls the element comparison through a function pointer once per comparison; Rust and C++ inline it. | **Fixed** (see below): 130 ms → 34 ms. |
| `sieve`: 1.3× C++ (1.9× in a noisy run) | `List.filled` called `memcpy` once per element: ten million calls. | **Fixed** (see below): about 100 ms → 57 ms. |
| `strings`: 1.8× overflow-checked Rust, 2.3× its memory | Each `f"..."` builds a temporary string through runtime calls, and `split` copies every piece into its own string, where Rust borrows slices of the original. | Formatting straight into the destination string (**done**, see below: 48 ms → 34 ms); borrowed string slices with first-class references (spec §15.2). |

### Fixes since the first results

Each fix is measured with `run.py --runs 7` on the same machine on the same day, before and after
(median wall-clock time).

| Fix | Before | After | Notes |
| --- | ---: | ---: | --- |
| A sort for each element type (2026-12-02) | `sort` 130 ms | `sort` 34 ms (C++ 80 ms, Rust 41 ms) | Only numbers, `Bool` and `String` can be sorted (`Ord`), so the runtime has one stable sort per element type with the comparison inlined. Numbers from 256 elements up use a least-significant-digit radix sort (linear time, stable), skipping bytes that are equal in every key; shorter lists and strings use insertion-sorted runs and bottom-up merges. Typed merge sort alone measured 71 ms. Rust and C++ use comparison sorts, so this is a different algorithm, not a faster comparison. |
| Unused runtime code left out of executables (2026-12-02) | 57–78 KiB | 17 KiB | The runtime is compiled with one section per function and programs are linked with `--gc-sections`. |
| Formatting straight into the destination string (2026-12-02) | `strings` 48 ms | `strings` 40 ms | `s += f"..."` and `s.push(f"...")` append each part to `s` instead of building a temporary string, copying it and freeing it. The compiler does this only when no part of the f-string mentions `s` and nothing in it can leave early (`?`, or a block that returns), so the result is the same. |
| Integers formatted without `snprintf` (2026-12-02) | `strings` 40 ms | `strings` 34 ms (C++ 31 ms, overflow-checked Rust 20 ms) | `snprintf` parses its format string and consults the locale on every call; the runtime now writes the digits itself. What remains is `split` copying every piece. |
| Opt-in wrapping arithmetic (measured 2026-12-02) | `fib` 53 ms (checked `+`) | 29–31 ms with `fib(n - 1).wrapping_add(fib(n - 2))` (C++ 32 ms) | `wrapping_add`, `wrapping_sub` and `wrapping_mul` exist for every integer type (spec §11.2). LLVM already removes the checks of `n - 1` and `n - 2`, since `n >= 2` is known there; only the addition of the two results needs the opt-in, and then the second call becomes a loop as in C++. Measured with 15 runs each, outside `run.py`, because the benchmark itself keeps the checked `+`: it tests what Sigra does by default. |
| `List.filled` without a call per element (2026-12-02) | `sieve` 95–109 ms | `sieve` 57 ms (C++ 57 ms, overflow-checked Rust 64 ms) | A Copy value is written with `memset` (one byte) or by doubling copies, instead of one `memcpy` call per element. Found while checking a noisy result: the program's own code had not changed since 2026-12-01. |
| Long constant list literals as one constant array (2026-12-02) | 10.3 s to build 12 lists of 1,500 numbers | 0.11 s | A literal of 16 or more number or `Bool` constants is copied from a constant array instead of being stored element by element; LLVM's handling of long store chains was the cost. |

We do not claim Sigra is faster than C++ or Rust. Run time and memory are competitive on these
workloads while checking overflow and bounds everywhere. That is the claim the numbers support.

### Caveats

- Several workloads finish in tens of milliseconds, where process start-up is a real share of the
  time. Treat differences under about 10% as noise.
- One machine, one run of the lab. The table is regenerated by `run.py`; it is not hand-edited.
- Go's `sort.SliceStable` compares through a closure and swaps through reflection, which explains
  its time; `slices.Sort` would be faster but is not stable.
- These are small programs. Large-program effects (code size, compile time at scale, cache
  behaviour) are not measured yet.

## Planned additions

Multithreading and networking workloads (after concurrency, spec §15.5), incremental-build times,
stripped binary sizes, and the **agent benchmark**: the same coding tasks given to AI agents in
Sigra, Rust, C++ and Python, measuring how often the result compiles, passes hidden tests, how many
repair rounds and tokens it takes, and whether the agent stops when nothing needs changing.
