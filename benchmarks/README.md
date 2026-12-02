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

Sigra always checks integer overflow and list bounds. Rust in release mode checks bounds but not
overflow, so the lab also runs **`rust-checked`** (`-C overflow-checks=on`), the closest match to
Sigra's guarantees. C++ checks neither. Sigra and C++ both go through clang 18 at `-O2`;
`-ffp-contract=off` keeps C++ floating point identical to Sigra's, which never fuses operations.
The sorts are all stable sorts (Sigra's `sort` is stable).

## What the 2026-12-01 results show

From [RESULTS.md](RESULTS.md), on one 4-core cloud machine:

- **Sigra runs at 0.84× to 1.94× the time of C++**, and 0.96× to 3.2× the time of overflow-checked
  Rust. It is faster than C++ on `binary_trees` and within about 10% on `nbody` and `matmul`.
- **Sigra is 17× to 58× faster than CPython on numeric code** (`fib`, `sieve`, `nbody`, `matmul`),
  but only 3× to 4× on `binary_trees` and `sort` and 2× on `strings`, where CPython spends its
  time in its own C code (allocation, Timsort, string methods).
- **Peak memory is the lowest, or within 0.1 MiB of the lowest,** in five of seven workloads.
  Sigra uses more than the best on `strings` and `sort`.
- **Executables are 31–35 KiB** (dynamically linked to libc). **Builds take 0.08–0.13 s**, faster
  than rustc and clang++ on the same programs. Only Go, with its build cache warm, builds faster.

### Where Sigra is slower, and why

| Gap | Cause | Planned fix |
| --- | --- | --- |
| `fib`: 1.9× C++ | Checked addition. Without the check clang turns one of the two recursive calls into a loop; with it (in Sigra, and in Rust with overflow checks) it cannot. This is the price of R1 (no silent overflow). | Opt-in wrapping arithmetic (`wrapping_add`) for code that has proved it cannot overflow. |
| `sort`: 1.5× C++, 3.2× Rust | The runtime's merge sort calls the element comparison through a function pointer once per comparison; Rust and C++ inline it. | **Fixed** (see below): 130 ms → 34 ms. |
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
