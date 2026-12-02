# Lina Sigra: design rationale

This document explains *why* Sigra is built the way it is. The rules themselves are in
[`spec/SPEC.md`](../spec/SPEC.md). What exists and what was kept is in [`AUDIT.md`](AUDIT.md).
The order of work is in [`PLAN.md`](../PLAN.md).

## 1. What Sigra is

**Lina Sigra is a general-purpose, compiled systems language in which the effects a program can
have on the world are part of its type.** It is meant for the same software as Rust and C++:
engines, servers, databases, tools and embedded control. It adds one thing they do not offer
together: the compiler knows, and the host controls, exactly what each part of a program is allowed
to touch.

Sigra is organised as four tracks around one core:

| Track | What it is | Depends on |
| --- | --- | --- |
| **A. Lina Sigra Core** | The language: compiler, type system, memory model, runtime, standard library, and Sigra Bridge (interop with C, C++ and Rust through the C ABI) | Nothing |
| **B. Sigra Robotics** | ROS 2 client library through `rcl`, physical-quantity types, real-time profile, embedded targets | Core |
| **C. Sigra Intelligence Fabric** | Typed judgments from models, capabilities and budgets, Code-Mode-style execution, decision records and replay | Core |
| **D. Developer ecosystem** | Agent interface, code intelligence, quality gate, repair and PR review tools, formatter, language server, package manager, debugger, benchmark lab | Core |

**Sigra Wire** (the Eldorian message codec) is a protocol component used by Track C. The order of
work in each track is in [`PLAN.md`](../PLAN.md).

Two rules keep the tracks honest:

1. **Core must be a complete language with no AI involved.** It must compile ordinary software,
   manage memory and produce reliable executables on its own. Tracks B and C are libraries and
   runtimes built *on* Core's features. They are never special cases inside the compiler.
2. **Core never depends on ROS, on a model provider or on any one protocol.**

## 2. The thesis: effects in the type, everything else deterministic

The key decision is this. A function that can touch the world says so in its signature:

```sigra
fn load_prices(path: String) -> Result<List<Float>, String> uses fs.read {
    ...
}

fn average(xs: List<Float>) -> Float {      // no `uses`: pure and deterministic
    ...
}
```

The checker enforces that a function only calls functions whose effects are covered by its own
`uses` clause. Three properties follow, and each one is a pillar of the direction:

| Pillar | Mechanism | What the developer gets |
| --- | --- | --- |
| **Safety and control** | `uses` is checked at compile time. The host grants effects at run time (`sigra run --allow fs.read`). | Two layers of enforcement. You can read a program's whole permission footprint (`sigra effects app.sg`) without running it, and `fs.read` never implies `fs.delete`. |
| **Predictable execution** | Everything outside an effect is deterministic: defined evaluation order, checked arithmetic, defined float rules, no undefined behaviour in safe code, deterministic destruction. | **Replay becomes a runtime feature, not a framework.** Record the results of effect calls and feed them back, and the run reproduces exactly. |
| **Intelligence** | An agent is a set of functions plus a grant of effects plus a budget. A tool is a typed function with declared effects. | Agent permissions are the same mechanism as every other permission, checked by the same compiler. A Code-Mode program written by a model is type-checked and effect-checked *before* it runs. |

This matches the "compiler-enforced capability and execution system" in the owner's direction.
The compile-time layer checks types, declared permissions and correctness. The runtime layer
checks actual credentials, budgets and approvals, because the compiler cannot vouch for an
external service.

**Why effects and not capability objects?** Pure object-capability designs (pass an `Fs` value
into every function that needs it) are precise but noisy, and they do not give a static footprint
you can audit by reading signatures. Sigra uses declared effects for the static layer. At run
time the grant behaves like a capability: a host can attenuate it, for example by limiting
`fs.read` to one directory, without changing the program. Effect names are hierarchical:
`uses fs` covers `fs.read`, `fs.write` and `fs.delete`.

## 3. The memory model: values, ownership and scoped borrows

The owner's requirements: ownership, borrowing, lifetime checking, safe references, predictable
destruction, compile-time checks, explicit allocation, a controlled unsafe escape hatch, and
investigating regions.

### What 0.3 implements

- **Every value has exactly one owner**: a variable, a field or element of an owned value, or a
  temporary. When the owner goes out of scope, the value is destroyed, in reverse declaration
  order. No garbage collector, no reference counting, no pauses.
- **Copy types** (`Int`, `Float`, `Bool`, and structs or enums built only from them) are copied
  bitwise. All other types **move**. A moved-from variable is dead, and the compiler rejects any
  later use (error `E0501`, use of moved value).
- **Copies are explicit.** `.clone()` is the only way to duplicate a `String` or `List`. Sigra
  never allocates behind your back.
- **Borrowing is the default way to pass a value.** A parameter is a read-only borrow unless
  marked otherwise:

  ```sigra
  fn total(xs: List<Int>) -> Int        // borrow: read-only, no copy, no move
  fn add(mut xs: List<Int>, x: Int)     // mutable borrow: caller writes `add(mut list, 4)`
  fn keep(own s: String)                // ownership transfer: the caller's `s` is moved
  ```

  A mutable borrow is marked at the call site too. A reader can see which arguments a call may
  modify without opening the callee.
- **Borrows are scoped, so lifetimes are checked without annotations.** A borrow exists only
  for the duration of a call, a `for` loop or a `match` arm, and it cannot be stored or returned.
  While a borrow is alive, its owner is *frozen*: it cannot be moved, assigned or mutably
  borrowed (`E0507`). The same argument cannot be passed mutably together with any other access
  to it (`E0506`, exclusivity). Together these rules rule out use-after-free, iterator
  invalidation and data races, and the compiler checks them locally, one function at a time.

This is **ownership plus scoped borrowing**, sometimes called *mutable value semantics*. It is
the model of Hylo (formerly Val) and of Swift's law of exclusivity, and it is close to Mojo's
argument conventions. Rust's borrow checker proves the same safety for the subset of programs
expressible this way. Sigra reaches it without lifetime parameters, which are the hardest part
of learning Rust and of generating correct Rust with a model.

### What comes next, and why not first

| Feature | Plan | Reason for the order |
| --- | --- | --- |
| **First-class references** (stored in structs, returned from functions) | 0.5: `ref` types with lifetimes inferred inside a function and declared only at API boundaries | Scoped borrows cover the overwhelming majority of code. First-class references are the expensive part of Rust's design, so we add them only where benchmarks or real APIs (iterators, zero-copy parsers) show they are needed. |
| **Regions** (arena allocation) | 0.5: `region r { ... }` allocates values that are all freed together when the block ends. References into a region use the same scoping rules. | It is not obviously faster, so it ships with the benchmark that justifies it (allocation-heavy workloads in `benchmarks/`). |
| **`unsafe` and the C ABI** | 0.3 has `extern "C"` blocks for `Int`, `Float` and `Bool` arguments (Sigra Bridge, step 1). 0.4 (done): numbers of every size, strings and buffers, C structs laid out and passed as clang does, raw pointers inside `unsafe { }`, and callbacks (`extern "C" fn(...)`) | This is the escape hatch for hardware, OS interfaces, ROS 2's `rcl` and existing C/C++/Rust libraries. Unsafe code must state its effects; the declaration is the trust boundary. A callback's effects count where it is handed to C, because C may call it at any time after that: the effect system stays sound without effect annotations on function types. |
| **Concurrency** | 0.5: structured concurrency (`scope { spawn ... }`). Tasks receive owned values or read-only borrows that outlive the scope. | Without shared mutable references there are no data races to prevent. Shared mutable state needs explicit synchronisation types. |

### Alternatives considered

- **Tracing GC (Go, Java):** pauses and unpredictable memory use, which is wrong for control
  loops and game frames.
- **Reference counting (Swift classes, Koka, Lobster):** simple, but it adds a cost on every
  copy, needs cycle handling, and destruction is predictable only per reference. It may come
  later as an explicit `Shared<T>` library type, never as the default.
- **Rust's full borrow checker on day one:** maximally expressive, but it is the biggest
  learning cost and the biggest implementation cost. Scoped borrows can be extended toward it.
  Going the other way, removing lifetimes later, would be impossible.

## 4. Syntax: familiar on purpose

The owner chose (2026-12-01) **familiar keywords with braces** over the preview's Eldorian
keywords. A language becomes important for what it enables, not for unusual keywords.
Developers and coding agents can read Sigra on day one, and braces survive copy-paste and
patch-based edits, where indentation-sensitive code breaks. The Eldorian vocabulary lives on in
Sigra Wire, the word registry and the brand.

Choices that follow from "familiar":

- `fn`, `let` (immutable), `var` (mutable), `if`/`else`, `while`, `for x in xs`, `match`,
  `return`, `struct`, `enum`, `impl`, `import`, `pub`.
- Statements end at the end of a line. Semicolons are not used.
- Types are capitalised (`Int`, `String`, `List<T>`); values and functions are lower case.
- `f"total: {x}"` for string formatting, which models already write correctly.
- `Option` and `Result` instead of null and exceptions. `?` propagates errors.
- Error codes look like Rust's (`error[E0501]`), and every code has a long explanation
  (`sigra explain E0501`).

**Numbers** (0.4). `Int` (64-bit) and `Float` are the defaults, so most code never names a width.
The sized types (`Int8` to `UInt64`, `Float32`) exist for data formats, hashing and C libraries.
Three rules keep them safe and easy to read. A literal takes the type its context expects, so
`x + 1` needs no suffix or cast. Two different number types never meet in one operator, so a
reader never has to work out a promotion rule. Every conversion is a named method whose failure
is visible: `to_uint8()` stops the program when the value does not fit, and `try_to_uint8()`
returns an `Option`. Overflow stops the program in every type, and the `wrapping_*` methods ask
for modular arithmetic explicitly. This is stricter than C, which promotes and wraps silently, and
close to Rust, without Rust's `as` casts, which truncate silently.

## 5. Compiler architecture

```
source (.sg)
  -> frontend   lexer -> parser -> AST, with spans                    compiler/src/frontend
  -> semantic   name resolution -> type inference & checking ->       compiler/src/semantic
                ownership & borrow checking -> effect checking
  -> ir         lowering to Sigra IR: typed, monomorphic,              compiler/src/ir
                explicit temporaries, moves and drops
  -> optimizer  passes on Sigra IR (constant propagation and          compiler/src/optimizer
                folding, branch folding, dead code)
  -> backend    Sigra IR -> LLVM IR -> clang/LLVM -> native code       compiler/src/backend
  + runtime     small C runtime: allocation, String/List, panics       runtime
```

Decisions:

- **Sigra IR is independent of LLVM.** It is the contract between the language and every
  backend. LLVM is the first native backend, and the same IR will feed a WebAssembly backend
  (`wasm-ld` is already in the toolchain), an IR interpreter for replay and testing, and later
  perhaps Cranelift for fast debug builds. `sigra build --emit-ir` prints it.
- **We emit textual LLVM IR and let clang compile it.** This means no linking against LLVM's C++
  libraries, no network dependencies, a compiler that builds in seconds, and an IR format that
  stays stable across LLVM releases. If we need finer control later (JIT, debug info, custom
  passes), we can move to the LLVM API behind the same backend interface.
- **The compiler has no third-party Rust dependencies.** It is small, auditable and fast to
  build, which matters for a project that sells trust.
- **Every stage is testable on its own.** Each module has unit tests, and the conformance suite
  in `tests/conformance/` checks the language end to end, so a failure points at a stage.
- **Diagnostics are data.** Every diagnostic has a stable code, a primary span, labels and a
  suggestion. `sigra check --json` emits exactly that, which is the first piece of the **Sigra
  Agent Interface**: the compiler, not the model, is the source of truth.

## 6. What we will not claim

- That Sigra is faster than C++ or Rust. `benchmarks/RESULTS.md` publishes measured numbers,
  losses included, with the exact commands and machine used.
- That compile-time checks give hard real-time guarantees. Hardware, operating system and
  scheduler matter. The real-time profile (Track B) will give bounded allocation and deadline
  monitoring, not certification.
- That the effect system makes a program safe to run unreviewed. It makes the program's
  authority *visible and enforceable*. It is not a sandbox until the runtime layer has been
  independently reviewed.
- That Sigra is easier for AI agents than Python or Rust. Models have seen far less Sigra. The
  planned agent benchmark (compile rate, hidden-test pass rate, correction attempts, tokens)
  will measure this before anyone says it.

## 7. Prior art we build on

Rust (ownership, error codes, `Result`/`?`); Swift (law of exclusivity); Hylo/Val (mutable value
semantics); Mojo (argument conventions in a systems language); Koka and Unison (effect types and
abilities); Roc (pure functions with platform-provided effects); Austral and Pony (capabilities);
Deno (host-granted permissions); rr, Temporal and Restate (record and replay, durable execution);
Cloudflare Code Mode and Anthropic's programmatic tool calling (models writing code against
typed tool APIs); F# (units of measure, for Track B's physical types). Sigra's contribution is not
any one of these. It is putting them in one compiler, so that the guarantees compose.
