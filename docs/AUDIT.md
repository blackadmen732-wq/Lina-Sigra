# Lina Sigra repository audit

Date: 2026-12-01. Scope: everything on `main` at commit `1c43c4e` (Sigra Code 0.2.0, Sigra Wire
`crc16-ccitt-v1`, the 440-entry word registry). Every claim below was checked by running the code;
the reproductions are included so anyone can re-check them.

## 1. Summary

The repository contains a careful, well-tested **prototype**: a Python tree-walking interpreter for
an Eldorian-keyword scripting language (Sigra Code), a text codec for Eldorian sentences (Sigra
Wire), and the shared word registry. It does what its README says and refuses what it should
refuse. It cannot grow into the language described in the new direction. There is no static
semantics to build on, many of its rules are Python's rules, and its architecture is capped by
design (300-line programs, 1,000-element lists). It is about 160 times slower than the Python it
runs on.

Recommendation, now carried out on this branch:

- Keep the prototype running, unchanged, in `preview/`.
- Carry its good parts forward: Wire, the registry, its testing discipline, and host-set limits.
- Build the permanent language as a compiled, statically typed language with its own
  specification (`spec/SPEC.md`), its own IR, and an LLVM-based native compiler (`compiler/`, `runtime/`, `stdlib/`).
- Number the new milestone **0.3**. `VERSION = "0.2.0"` has already shipped in the preview, so
  reusing "0.2" would give two different things the same version number.

## 2. Inventory

| File (now under `preview/`) | Lines | What it is |
| --- | ---: | --- |
| `sigra.py` | 242 | Interpreter: evaluates the parsed statements, step/output/depth budgets, CLI |
| `sigra_parser.py` | 267 | Line-based tokenizer and Pratt-style expression parser, indentation blocks |
| `sigra_runtime.py` | 50 | `sigra` / `pesa` statements: builds and verifies Wire packets |
| `lina_sigra.py` | 173 | Sigra Wire codec: encode/decode/gloss/binary, CRC-16/CCITT |
| `lina_eldoria_lexicon.json` | 3,104 | Word registry: 440 entries in 10 classes |
| `tests/test_sigra.py` | 233 | 26 tests, including 6,000 randomly broken programs and frames |
| `examples/*.sg` | 73 | `sela`, `fibonacci`, `desk_week` (Black Fox desk) |

The test suite passes (26/26, 0.5 s). PLAN.md reports 94% coverage.

## 3. What is good and carries forward

1. **Refusal discipline.** The interpreter never falls back to Python `eval`. Unknown names,
   Python built-ins and attribute access are rejected. The fuzz tests prove that broken input
   produces a `SigraError`, never a raw Python crash. The compiled language keeps this rule: every
   input gets a diagnostic with an error code, never a compiler crash (the compiler's test suite
   fuzzes the front end the same way).
2. **Errors point at the user's source line.** The new compiler goes further, with
   `file:line:column`, a code excerpt and a stable error code.
3. **The host sets the limits.** `run(source, steps=, output=, depth=)` makes the embedding
   program, not the script, the authority. This is the seed of the new language's central idea:
   **effects**. A function can touch the outside world only through effects declared in its
   signature (`uses console`). Whoever runs the program grants those effects. See `DESIGN.md` §3.
4. **Sigra Wire.** The framing is good: an end marker, an explicit marker for unknown words, an
   order-sensitive CRC, strict decoding that never guesses, and a stated scope ("checks damage,
   not who sent it"). In the new architecture it becomes its own component, ported to the
   compiled language once the standard library can carry it.
5. **The word registry** stays the single source of Eldorian vocabulary for Wire and EdgeBot.
6. **The examples** are ported to the new language as conformance tests
   (`tests/conformance/examples.sgt`), so the Black Fox desk still produces "days paused: 1 of 5".

## 4. Why it cannot become the permanent language

These are design limits, not bugs. Fixing them would mean rewriting the prototype anyway.

| Limit | Where | Consequence |
| --- | --- | --- |
| Dynamically typed; no checks before running | whole interpreter | A type error in a branch that never ran is never found. Phase 2 of the old plan ("mismatches caught before running") needs a static semantics that does not exist. |
| Tree-walking interpreter in Python | `sigra.py` | fib(22): **0.254 s** in the preview vs **0.0016 s** in plain CPython (about 160× slower), and native code is roughly 50–100× faster than CPython again. |
| Line-based parser with hard caps | `sigra_parser.py` | At most 300 lines per program, 160 tokens per line, 32,000 characters. Fine for rules, impossible for applications. |
| Values are Python objects | `limit_value` | Integers silently become big-ints (capped at 256 bits). Text is capped at 4,000 characters, lists at 1,000 scalar values. Lists cannot hold lists, and there are no records. |
| Functions exist only after their `fora` line runs | `execute("fora")` | `sava f(1)` before `fora f` fails at run time: "unknown function 'f'". |
| No modules, no error handling, no records, no types | grammar | These were planned for v0.3 in the old PLAN. They are now part of the 0.3 compiler. |

## 5. Defects found (Python semantics leaking into Sigra)

The README states "no Python expression fallback", and that holds for *syntax*. But the
*semantics* are Python's in many places, so the language's behaviour is defined by CPython
rather than by Sigra. Each line below is a real run of the preview:

| Program | Output | Problem |
| --- | --- | --- |
| `sava 1 = 1` / `sava nul` | `True` / `None` | Sigra's literals are `vora`/`falsa`/`nul`, but printing shows Python's spelling. Meanwhile `letra(vora)` gives `vora`: the two disagree. |
| `sava 1 = vora` | `True` | Python's `bool` is an `int`, so a number equals a boolean. |
| `sava [10, 20, 30][-1]` | `30` | Negative indexing works but is undocumented. Python's rule leaked in. |
| `sava -7 // 2` / `sava -7 % 2` | `-4` / `1` | Python's floor-division and modulo signs, nowhere specified. |
| `se 0:` / `se "":` | take the else branch | Python truthiness: conditions accept numbers and text. |
| `sava 0 o "x"` | `x` | `o`/`e` return an operand, not a boolean (Python `or`/`and`). |
| `sava ["a", "b"]` | `['a', 'b']` | Lists print as Python reprs. `pesa` prints a Python `dict` repr. |
| `sava "\x41\N{BULLET}"` | `A•` | String literals go through `ast.literal_eval`, so all of Python's escape syntax is accepted. |
| `sava 1 < "a"` | `'<' not supported between instances of 'int' and 'str'` | Python's internal type names appear in Sigra error messages. |
| `fora f:` assigning `n es 99` | the global `n` is unchanged | Python's local-scope rule, unstated. |

None of these is dangerous. Together they mean the preview has no specification of its own,
which is why the new language starts from a written spec and a conformance suite.

Word registry:

- The registry's `note` still says "353-word working lexicon", but the file now has **440
  entries**: 71 control/Tekna, 30 names, and 339 in classes 1–8.
- `starline` appears twice, as `4045` (class 4) and as the registered name `9018`. The encoder
  substitutes names first, so `4045` can never be produced by `encode`. Either retire 4045 or
  document it as decode-only.

Neither of these is fixed on this branch. The registry must stay byte-identical to EdgeBot's copy,
so changes go through the owner's dictionary process.

## 6. Component decisions

| Existing component | Decision | Why |
| --- | --- | --- |
| Python lexer and parser | **Kept and runnable** in `preview/`. Their properties carry forward into the new Rust front end: errors at the user's line, refusal of anything outside the grammar, input limits. | The owner chose familiar keywords with braces for the permanent language (2026-12-01). The line-based Eldorian grammar cannot be extended into that grammar, and a compiler front end in Python would keep Python as a dependency. |
| Python interpreter | **Kept** for the preview's programs and as the reference for Rules-style evaluation | It is not the production execution path. Native code is. |
| Preview tests and resource limits | **Kept** (26 tests pass in `preview/`). Limits become host-granted effects and budgets | See §3.3 |
| Sigra Wire | **Kept** as a separate protocol component, to be ported out of Python | It works and EdgeBot depends on the format |
| Word registry | **Kept**, byte-identical with EdgeBot | Changes go through the dictionary process |
| Type checking | **Built properly**: static types, generics, ownership, effects | There was none |
| Intermediate representation | **Built from scratch**: Sigra IR, independent of LLVM | There was none |
| Native backend | **Built on LLVM**: Sigra IR to LLVM IR, then clang/LLVM to machine code | Removes Python from the execution path |
| Runtime and standard library | **Built**: a small C runtime now, the Sigra standard library growing on top | There was none |

Retired: Eldorian keywords as *code* syntax (they live on in Wire, the registry and the brand),
Python as the language's runtime, and Python truthiness, big-ints and reprs as language semantics.

## 7. Status of the old PLAN.md items

The 34 problems listed in the old `PLAN.md` are mapped into the new roadmap. None is dropped:

- **Fixed in 0.2:** #1–#7.
- **Solved by the 0.3 compiled language:** #8 `break`/`continue`, #9 records (structs), #10
  declared types, #11 modules, #14 typed input parsing (`parse_int`), #15 error handling
  (`Result` and `?`), #27 written grammar spec.
- **Moved to their component's track in the new PLAN:** Rules #12, #16–#20; Wire #21–#25;
  ecosystem #13 (translated diagnostics), #26, #28–#32; voice #33; owner #34.
