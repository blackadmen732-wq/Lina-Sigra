# VERUM — experimental scalar verification
This is the first isolated implementation from the Sigra Nexus research roadmap. It is an original integration with the existing typed frontend, not a port of Rattle's compiler or an implementation of AnTT.

## Try
Install a compatible Z3 executable on PATH, then build the compiler with Rust:
    cd compiler
    cargo build --release
    ./target/release/sigra prove --json ../examples/verum.sg bounded_add
    ./target/release/sigra prove --json ../examples/verum.sg overflow
    cargo test --test verum

The command requires a normal Sigra program with main; it selects user functions with contracts, or an explicitly named user function. Exit 0 means every selected function passed in the restricted source model; exit 1 includes counterexamples, unsupported syntax, inconsistent requires, absent solver and empty selection.

## Scope
Only pure non-generic free functions with borrowed Int (signed 64-bit) or Bool arguments and scalar return types. Supports literal and local expressions, immutable local bindings, checked addition/subtraction/multiplication, comparisons, boolean short circuit, conditional and block expressions, and final return. Unsupported constructs fail closed. The checker translates arithmetic into unbounded mathematical integers and adds signed 64-bit bounds to each evaluated arithmetic operation. It checks safety of evaluating preconditions, requires feasibility (not vacuous), then searches for a violating input under the requires. Counterexamples include a parameter map and solver output when available.

## Trust
Z3 and the typed frontend, expression translation, driver, and source language semantics are trusted. UNSAT is solver evidence, not an independently checked certificate. There is no proof of IR or LLVM transformations, ABI, runtime, assembly, memory safety, effects, concurrency, availability or performance. No runtime check is removed. Proofs are not cached or persisted as authorization artifacts. Do not rely on this preview for production security. Missing proof capabilities are unknown, not passed.

## Research and next steps
Study Rattle's proof obligations, mathematical models, separate proof checker and transparent assumptions (https://github.com/anthropics/rattle). Investigate AnTT and Lean via adapters after defining Sigra IR semantics and adding differential checks. Keep third-party licensing and notices when porting actual code. Add loop invariants, function composition, independently checked certificates, IR translation checks, and trust manifests before expanding to the proposed Nexus runtime authority layer. Benchmark false acceptance, unknown rate, solver latency and compiler regressions. Never use tests alone as evidence of a mathematical theorem.

## Independent runner
You do not need GitHub Actions or a paid runner. With Rust, Z3 and (for native regression tests) clang installed in any Linux environment:

    bash scripts/test-verum.sh
    bash scripts/test-verum.sh --regression

The script uses Cargo offline, forces the solver tests to run, and exercises the actual CLI. The GitHub workflow is manual-only, not automatically triggered by pushes. No account token or cloud credentials are required by the independent test script.
