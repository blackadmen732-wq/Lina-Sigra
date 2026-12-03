# The Sigra Agent Interface

Coding agents, editors and review tools should not guess what a Sigra program means from its
text. The compiler already knows: the types, the effects each function may perform, who calls
whom, and which errors exist and how to fix them. These commands give that knowledge out as data.

The intended workflow follows one rule: **understand before changing, change only what is
necessary, verify before declaring success.**

1. **Find your way:** `sigra index` once, or `sigra symbols` and `sigra graph`.
2. **Before changing something:** `sigra impact NAME` lists the callers, the entry points, the
   contracts that must keep holding and the files to recheck.
3. **After the change:** `sigra check --json`, then `sigra fix` for machine-applicable fixes, then
   `sigra test`.
4. **Before declaring success:** `sigra gate --test` reports what the change did, compared with
   the last commit, and fails it without approval if:
   - the tests fail;
   - it gained permissions or trusted new foreign code;
   - it weakened a contract;
   - it deleted or edited an existing test.
5. **Stop when the objective is achieved:** a task created with `sigra task init` names the tests
   that define "done". `sigra task check` answers DONE, CONTINUE or STOP. An agent works until it
   says DONE, and hands back to a person when it says STOP.

| Command | Answers |
| --- | --- |
| `sigra check [--json] FILE` | Which errors and warnings exist, where, and how to fix them |
| `sigra fix FILE` | Applies the fixes the compiler is sure of, then checks again |
| `sigra fmt [--check] PATH...` | Lays files out the one canonical way, so an edit's diff shows only what changed in meaning; `--check` changes nothing and exits 1 if a file would change |
| `sigra repair [--apply] [--json] FILE` | The smallest verified change that makes the failing tests pass, or where the fault probably is when there is none |
| `sigra review [--base REV] [--all] [--json \| --markdown \| --annotations]` | A review of a change: errors explained, new effects with their call paths, contract and test changes, failing tests marked as regressions or not, the likely fault and a verified fix; it never edits, commits or pushes |
| `sigra explain CODE [--lang es]` | What an error code means, with examples (`--list` for all codes); in Spanish with `--lang es` or `SIGRA_LANG=es` |
| `sigra inspect [--json] FILE [NAME]` | Functions and types with parameter modes, effects, contracts, callers and callees |
| `sigra effects [--json] FILE` | Everything the program can touch, and the foreign functions it trusts |
| `sigra symbols [--json] FILE [QUERY]` | Every module, function, method, type, field, variant and constant, with location and extent |
| `sigra graph [--json \| --dot] FILE` | Imports, calls with call sites, which types each function uses, which types contain which |
| `sigra impact [--json] FILE NAME` | What a change to a function or type can affect |
| `sigra deadcode [--json] [--min LEVEL] FILE` | What can be deleted or narrowed, with how sure the compiler is |
| `sigra index [--out PATH] [--check] FILE` | All of the above in one file, and whether that file is still current |
| `sigra test [options] FILE` | Runs the tests, each in its own process: which pass, which fail and why |
| `sigra gate [options] FILE` | What a change did, compared with a git revision or an older copy, and whether to accept it |
| `sigra task init / check / show` | The stop protocol: what "done" means for a task, and whether to continue or stop |
| `sigra lsp` | The same facts for an editor, over the Language Server Protocol: diagnostics as the text changes (saved or not), hover with signatures and effects, go to definition, the outline of a file, formatting and completion |

## Common rules

- **Projects.** Inside a directory with a `sigra.toml` (or below one), every command that takes a
  source file can be given none: the project's entry module is used, with the project's link
  arguments and granted effects. A mistake in `sigra.toml` is reported with its line, and stops
  the command (exit status 2).

- **Analysis past errors.** `symbols`, `graph`, `impact` and `index` also work on programs that do
  not compile yet. Items that do not parse are left out, and later stages run on what remains. The
  output then says `"complete": false`, and a note on standard error points to `sigra check`. The
  diagnostics are always exactly the ones `sigra check` reports.
- **Names.** Items of the entry file are named plainly (`main`, `Account`, `Account.withdraw`);
  items of imported modules carry the module name (`ledger.Book.record`). Fields and variants are
  named through their type (`Account.balance`, `Level.High`). `impact` also accepts a unique
  suffix (`withdraw`), and a field or variant stands for its type.
- **Locations.** `{"file", "line", "column"}`, with 1-based lines and columns, and file names
  relative to the entry file's directory with `/` separators. `"lines": [first, last]` gives a
  definition's full extent, so a tool can read or replace it exactly.
- **Order.** Lists follow declaration order. Calls follow source order. Output is deterministic.
- **Versions.** JSON output carries `"version": 1`. Later versions may add fields; the fields
  documented here keep their meaning. `check --json` predates this rule and is a bare array.
- **Exit status.** 0 when output was produced, even for an incomplete program; 1 when `impact`
  cannot resolve a name, `index --check` finds the index missing or stale, `test` has a failing
  test or a program that does not compile, or `gate` fails the change; 2 for usage errors and
  unreadable files.

The examples below are real output for a small program with three modules: `app.sg` (the entry
file), `ledger.sg` and `util/numbers.sg`. It is the project in `compiler/tests/intel.rs`.

## `sigra check --json`

An array of diagnostics. Each one has `severity` (`error` or `warning`), a stable `code`, `title`,
`message`, `span` (`file`, `line`, `column`, `end_line`, `end_column`, `byte_start`, `byte_end`),
`label`, `related` spans, `notes`, `help`, and `fix` when the compiler is sure of the repair:
`{"span", "replacement", "message"}`. Codes never change meaning; `sigra explain CODE` documents
each one.

The JSON is always in English. The terminal output is localized: with `SIGRA_LANG=es`, messages,
labels, notes and help are in Spanish, and the code (`error[E0501]`) stays the same, so a person
and an agent can talk about one diagnostic in two languages. A message without a translation
keeps its English text under the Spanish title of its code. `sigra explain CODE --lang es` gives
the explanation in Spanish. The system locale is not consulted, so scripts see the same output on
every machine.

## `sigra symbols --json`

```json
{
  "version": 1,
  "complete": true,
  "symbols": [
    {"name": "Account.withdraw", "kind": "method", "module": "app", "container": "Account", "signature": "fn withdraw(mut self, amount: Int) -> Result<Int, String>", "public": false, "effects": [], "location": {"file": "app.sg", "line": 25, "column": 8}, "lines": [25, 34]}
  ]
}
```

`kind` is one of `module`, `function`, `method`, `associated function`, `foreign function`,
`struct`, `enum`, `field`, `variant` and `constant`. `container` is present for methods, fields
and variants; `effects` (declared) for functions. A `QUERY` keeps the symbols whose name contains
it, ignoring case.

## `sigra graph --json`

```json
{
  "version": 1,
  "complete": true,
  "modules": [
    {"name": "app", "file": "app.sg", "entry": true, "imports": ["ledger", "numbers"]},
    ...
  ],
  "functions": [
    {"name": "main", "kind": "function", "module": "app", "public": false, "root": true, "reachable": true, "effects": ["console"], "effects_used": ["console"], "location": {"file": "app.sg", "line": 45, "column": 4}},
    ...
  ],
  "types": [
    {"name": "Account", "kind": "struct", "module": "app", "public": false, "copy": false, "location": {"file": "app.sg", "line": 4, "column": 8}},
    ...
  ],
  "calls": [
    {"from": "main", "to": "Account.withdraw", "sites": [{"file": "app.sg", "line": 49, "column": 23}]},
    ...
  ],
  "type_uses": [
    {"function": "main", "types": ["Account", "Level", "ledger.Book"]},
    ...
  ],
  "type_contains": [
    {"type": "ledger.Book", "contains": ["ledger.Entry"]}
  ]
}
```

- `functions` holds the program's own functions and its foreign functions. Built-in functions
  and the prelude are not nodes; their effects appear in `effects_used`, the effects a function
  performs directly.
- `root` marks `main` and the public functions of imported modules, which other programs may call.
- `reachable` says whether a root can reach the function.
- `type_uses` lists the types a function mentions in its signature or body.
- `sigra graph --dot` prints the call graph for Graphviz (`dot -Tsvg`), with one cluster per
  module. Roots are drawn bold, functions nothing calls dashed, and foreign functions as hexagons.

## `sigra impact --json NAME`

For a function:

```json
{
  "version": 1,
  "complete": true,
  "target": {"name": "numbers.double", "kind": "function", "signature": "fn double(x: Int) -> Int", "location": {"file": "util/numbers.sg", "line": 1, "column": 8}, "lines": [1, 3]},
  "effects": [],
  "requires": [],
  "ensures": [],
  "callers": [
    {"name": "level", "depth": 1, "location": {"file": "app.sg", "line": 37, "column": 4}},
    {"name": "main", "depth": 2, "location": {"file": "app.sg", "line": 45, "column": 4}}
  ],
  "callees": [],
  "entry_points": ["main", "numbers.double"],
  "types": [],
  "files": ["app.sg", "util/numbers.sg"]
}
```

- `callers` are transitive. `depth` is the number of calls between the function and the target.
- `entry_points` are the roots that reach the target.
- `files` are the files that hold the target and its callers.

For a type, the report has `used_by` (functions that mention the type), `callers` (their
transitive callers), `containing_types` (types that hold it, directly or not), `contains`,
`entry_points` and `files`. When NAME is a field or variant, `note` says that the report is about
its type.

## `sigra deadcode`

Dead code is a cost: it has to be read, kept compiling and reviewed, and it hides what a
program really does. `sigra deadcode FILE` lists what can be deleted or narrowed, and how sure
the compiler is about each finding:

| Confidence | Meaning | Findings |
| --- | --- | --- |
| **high** | Nothing depends on it. Deleting it, together with other dead code it uses, cannot change what the program does. | A function nothing reachable calls; a foreign declaration never called; a type, constant or import nothing uses; a `uses` clause that is never needed or is broader than needed (`uses fs` where `fs.read` is enough) |
| **medium** | Nothing in the program needs it, but it is observable in a way the compiler does not track. | An enum variant no code creates (its match arms never run); a field no code reads by name (printing or comparing the whole value still includes it) |
| **low** | This program does not use it, but other programs may. | Public items of imported modules that this program never uses |

"Reachable" starts from `main`, every test, and the public functions of imported modules. Each
finding has a reason. A function called only by other dead code says so: "only called by code
that never runs (unused_helper); delete them together". A dead function's own `uses` clause is
not reported separately, because it goes with the function.

The test suite checks the promise behind **high**: deleting every high-confidence finding
leaves a program that compiles, prints the same output and passes the same tests.

```text
high    app.sg:2     import extra in app: nothing from `extra` is used in app.sg
high    app.sg:26    foreign function labs: only called by code that never runs (unused_helper); delete them together
high    app.sg:50    effect uses net of main: never needed: nothing `main` does or calls performs `net`; remove it from the `uses` clause
medium  app.sg:12    variant Level.Extreme: no code that can run creates it, so match arms for it never run
low     ledger.sg:5  function ledger.unused_api: public, but this program never calls it; other programs may
```

`--min high` or `--min medium` keeps only the surer findings. `--json` lists `findings`, each with:

- `kind`: `function`, `foreign function`, `type`, `variant`, `field`, `constant`, `import` or
  `effect`;
- `name`, `confidence` and `reason`;
- `location` and `lines`.

The report also has a `summary` count per confidence. Narrowing `uses` clauses is the
least-privilege half of the report: a program should be able to do no more than it needs.

## `sigra index`

Writes `.sigra/index.json` next to the entry file (`--out PATH` elsewhere, `--out -` to standard
output). It holds one document:

| Key | Contents |
| --- | --- |
| `format`, `version`, `compiler` | `"sigra-index"`, `1` and the compiler version |
| `entry`, `complete` | The entry file, and whether analysis completed without errors |
| `files` | Every source file: `path`, `module`, `hash` (FNV-1a, 64 bits) and `lines` |
| `modules`, `functions`, `types`, `calls`, `type_uses`, `type_contains` | As in `sigra graph --json` |
| `symbols` | As in `sigra symbols --json` |
| `effects` | `footprint` (effects reachable from `main`) and `trusted_foreign_functions` |
| `diagnostics` | `severity`, `code`, `message`, `file`, `line` and `column` of every diagnostic |

Each record is on its own line, so `grep` finds a symbol, call or diagnostic directly. The file
is deterministic: the same sources and compiler always produce the same bytes.

`sigra index --check FILE` rebuilds the index in memory and compares it with the file. It exits
with 0 if they match, and with 1 if they differ, naming the source files that changed. CI can
use it to keep a committed index honest. `.sigra/` is otherwise a cache that can be deleted at
any time.

## `sigra test`

Tests are items: `test "what it checks" { ... }`, optionally with `uses` effects and
`panics "text"` for a test that must panic. `sigra test FILE` runs every test of the program,
from every module. Each test runs in its own process, in parallel, so one failing or crashing test
cannot disturb another. The language rules are in the specification, §4.5.

```text
running 3 tests from bank.sg
test "the fee is one percent" ... ok (1 ms)
test "small amounts pay no fee" ... FAILED (2 ms)
    panicked at bank.sg:12:5: assertion failed: fee(50) == 1
    the test is at bank.sg:11
test "negative amounts break the contract" ... ok (panicked as expected) (2 ms)

2 passed, 1 failed, 0 skipped in 0.06 s
```

- `--filter TEXT` runs the tests whose name contains the text, ignoring case.
- `--timeout SECS` stops a test that runs too long; the default is 10 seconds.
- `--allow EFFECTS` or `--allow-all` grants effects to the tests. `console` is always granted,
  and a test that needs an effect that was not granted is skipped, with the flag that grants it.
- `--link ARG` passes ARG to the linker, for tests that call foreign functions.

The exit status is 0 when no test failed, 1 when one did or the program does not compile, and 2
for usage errors. `--json` gives the report:

```json
{
  "version": 1,
  "file": "bank.sg",
  "compiled": true,
  "verdict": "fail",
  "summary": {"passed": 2, "failed": 1, "skipped": 0, "filtered_out": 0, "duration_ms": 69},
  "tests": [
    {"name": "small amounts pay no fee", "module": "bank", "location": {"file": "bank.sg", "line": 11}, "status": "fail", "duration_ms": 2, "message": "panicked at bank.sg:12:5: assertion failed: fee(50) == 1", "panic": {"message": "assertion failed: fee(50) == 1", "location": "bank.sg:12:5"}, "stdout": "", "stderr": "panic at bank.sg:12:5: assertion failed: fee(50) == 1\n"},
    ...
  ]
}
```

- `status` is `pass`, `fail` or `skip`.
- `message` says why a test failed or was skipped.
- `panic` holds the panic message and its location.
- `expected_panic` is the text a `panics` test looks for.
- `stdout` and `stderr` are the test's own output.

When the program does not compile, the report has `"compiled": false` and an `errors` list
instead of `tests`.

Tests take part in the other tools:
- `sigra symbols` lists them with the kind `test`.
- `sigra graph` shows what they call.
- `sigra impact NAME` lists the tests that reach a function or type (`tests`, "tested by"). These
  are the tests to run after changing it.

## `sigra gate`

`sigra gate FILE` compares the program with a baseline, `HEAD` by default. `--base REV` names
another revision, such as `main` for a branch's pull request. `--base-file OLD.sg` names an older
copy of the entry file, for code outside git. It reports what the change did and decides whether
to accept it. The exit status is 0 when the change passes, 1 when it fails and 2 when the gate
cannot run.

```text
sigra gate: app.sg compared with HEAD

What the change did
  files      app.sg (+7 -2), ledger.sg (+3 -1)
  functions  added net_send, report_out; changed Account.withdraw (contract), main (effects, body), ledger.Book.record (body)
  types      changed ledger.Entry (field `pub note: String` added, no longer Copy)
  effects    new net.connect (main -> report_out -> net_send)
  foreign    now trusts net_send
  contracts  Account.withdraw lost `ensures self.balance >= 0`
  calls      2 added, 0 removed

Verdict: FAIL
  - the change gives the program the effect `net.connect` (main -> report_out -> net_send); approve it with --allow-effect net.connect
  - the program now trusts foreign code it did not trust before: net_send; approve it with --allow-foreign
  - `Account.withdraw` lost `ensures self.balance >= 0`; approve it with --allow-contract-changes
```

What counts as a change:

- **Functions:** a function changes when its signature, visibility, declared effects, contract
  clauses or body change. Bodies are compared as tokens, so layout and comments are not
  changes. Above, a comment added to `ledger.Book.total` is not reported.
- **Types:** a type changes when a field or variant is added, removed or retyped, or when its
  visibility or its Copy status changes.
- **Effects:** effects are the program's footprint, what `main` can reach. Each new effect comes
  with a shortest call path from `main` to the built-in or foreign function that performs it.

The change **fails** the gate when:

| Rule | Approve with |
| --- | --- |
| the program has errors | (fix them: `sigra check`) |
| the program gains an effect | `--allow-effect E` (repeat, or `E1,E2`; `net` covers `net.connect`) |
| the program starts trusting a foreign function | `--allow-foreign` |
| a function gains an `unsafe` block (listed in `unsafe_added`) | `--allow-unsafe` |
| a function loses or changes a `requires` or `ensures` clause | `--allow-contract-changes` |
| an existing test is deleted, or its body, effects or expected panic change | `--allow-test-changes` |
| a test fails (only with `--test`, which runs them; `--test-allow E` grants effects to the tests) | (fix the code) |

Deleting a failing `ensures` is not a fix, and neither is editing a test until it agrees with a
bug. A change that alters contracts or tests on purpose says so with the flag, and the report
shows what was lost. New tests are always welcome. Optional rules make the gate
stricter:

- `--no-api-changes` fails on changes to public items of imported modules: removals, signature or
  visibility changes, new effects.
- `--no-new-warnings` fails on new warnings.
- `--max-files N`, `--max-lines N` and `--max-functions N` set a change budget. A one-line bug
  fix that edits nine files is suspicious.

`--json` gives the full report:
- `verdict` and `reasons`;
- `summary`;
- `files` (`status`, `lines_added`, `lines_removed`);
- `effects`: `added` with `via` paths, and `removed`;
- `foreign`;
- `functions_added`, `functions_removed` and `functions_changed`, each with a `changed` list of
  `signature`, `visibility`, `effects`, `contract` and `body`, plus the before and after values;
- `types_added`, `types_removed` and `types_changed`;
- `constants`;
- `tests`: `added`, `removed`, `changed` (with what changed), and `run` (passed, failed, skipped,
  failures) when the gate ran them;
- `calls` added and removed;
- `newly_unreachable`;
- `diagnostics`: `errors`, `new_warnings`, `fixed`.

A CI job for pull requests runs `sigra gate --test --base origin/main app.sg`. An agent runs
`sigra gate --test app.sg` before it reports a task as done.

## The stop protocol: `sigra task`

An agent has to know when to stop. Stopping too early leaves the work undone. Stopping too late
gold-plates, drifts away from the task, or loops on a problem it cannot solve. The stop
protocol makes the decision mechanical.

**A person defines the task.** Usually that means writing a test that fails until the work is
done, committing it, and running:

```bash
sigra task init --goal "Refuse withdrawals larger than the balance" --accept "withdrawing more than the balance is refused" bank.sg
```

The task file, `.sigra/task.json` (`--task PATH` elsewhere), records:

- **The acceptance tests:** the definition of done (`--accept`, repeatable). Each is
  fingerprinted, so an edit to it is noticed.
- **The base commit:** `HEAD` by default, or `--base REV`. It is pinned as a hash, so the agent's
  own commits do not move it.
- **What the change may do without asking:** `--allow-effect`, `--allow-foreign`,
  `--allow-unsafe`, `--allow-contract-changes` and `--allow-test-changes`, as for the gate. `--test-allow` grants
  effects to the tests.
- **Its budget:** `--max-files`, `--max-lines`, `--max-functions`, and `--attempts` (default 5).
- **The tests that already fail:** they are reported later, but not counted against the task.

`init` runs the acceptance tests once. If they already pass, it says **"Nothing to do"**: the
right result is to change nothing.

**The agent works, then asks.** `sigra task check` compares the program with the base. It runs
every test, applies the gate, and answers with an exit status:

| Verdict | Exit | Meaning |
| --- | --- | --- |
| DONE | 0 | The acceptance tests pass, no other test fails, and the change passes the gate. `no_change_needed` is true when nothing changed. Stop and report. |
| CONTINUE | 1 | Not done; `reasons` lists what remains: compile errors, failing acceptance tests, other tests that now fail. |
| STOP | 3 | Going on cannot help or is not allowed. Hand the reasons to a person. |

STOP happens when:

- an acceptance test was **edited or deleted**: only a person changes the definition of done;
- the change **needs a person's approval**: a new effect, newly trusted foreign code, a lost
  contract clause, or an edited existing test;
- the change is **larger than its budget**;
- the **attempts are used up**: each check of changed sources is one attempt, and checking
  unchanged sources is free;
- there is **no progress**: the same tests or errors failed for three attempts in a row.

```text
Task: Refuse withdrawals larger than the balance
  program bank.sg, measured against 56388bca7f00; attempt 1 of 4

Acceptance tests
  FAIL     test "withdrawing more than the balance is refused": panicked at bank.sg:22:5: assertion failed: a.withdraw(20).is_err()

Other tests: 1 passed, 0 failed
Change so far: none

Verdict: CONTINUE
  Not done yet: keep working on what remains, then check again.
  - make test "withdrawing more than the balance is refused" pass: panicked at bank.sg:22:5: assertion failed: a.withdraw(20).is_err()
```

`--json` gives the same information:

- `verdict`, `no_change_needed`, `summary` and `reasons`;
- `attempt`, `max_attempts` and `unchanged_since_last_check`;
- `task`;
- `acceptance`: each test with `status` `pass`, `fail`, `skip`, `not run`, `missing` or
  `edited`;
- `other_tests`: `passed`, `failed`, `failures` and `known_failures`;
- `errors`;
- `change`: files, lines and the functions changed, added or removed;
- `gate`: its verdict, reasons and reason kinds.

`sigra task show` prints the task and the history of its attempts, which is kept next to the
task (`.sigra/task.state.json`).

An agent's loop is then simple:

```text
check; while CONTINUE: work on the reasons, check again; if DONE: report the change; if STOP: report the reasons
```

The agent never approves its own permissions and never redefines "done": every way around the
protocol ends in STOP, in front of a person.

## `sigra fmt`

There is one layout for any Sigra program, so an agent never has to choose one, and formatting
changes never mix with real changes in a diff. Sigra ends statements at line breaks, so `sigra
fmt` keeps the lines as written and changes only indentation (four spaces per open bracket, four
more for a continued statement), the spaces between tokens, blank lines (at most one in a row,
none at the start or end of a block) and trailing space. Comments stay where they are.

- It never changes the meaning: the output has exactly the tokens of the input and ends
  statements at the same places, and formatting again changes nothing. The test suite checks
  this on every conformance program, and that 1,500 randomly scrambled layouts of them all
  format to the same text.
- A file with syntax errors is not touched: the errors are printed and the exit status is 2.
- `--check` prints the files that would change and exits 1 (0 when all are formatted);
  `--stdout` prints the formatted text instead of writing it. A directory means every `.sg` file
  in it.

An agent formats the files it edited before `sigra gate`, so the gate's line counts measure the
change itself.

## `sigra repair`

The repair engine follows the rule of this interface: understand, change only what is
necessary, verify, stop. It never edits a test or a contract, and it writes nothing without
`--apply`.

1. **Certain fixes first.** A program that does not compile is repaired with the compiler's
   machine-applicable fixes for its errors, if they make it compile and pass its tests.
2. **Nothing to do** is an answer: when every test passes, it says so and changes nothing (exit 0).
   A program without tests is not repaired, since nothing says what "working" means (exit 1).
3. **Fault localization.** The tests run with coverage: each test records which functions it ran.
   Every function gets its Ochiai suspiciousness, `failing(f) / sqrt(failing * (failing(f) +
   passing(f)))`, so functions that the failing tests run and the passing tests do not come first;
   among equals, the function where a failing test panicked comes first.
4. **Search.** In the five most suspicious functions, single-token changes are tried, the most
   common kinds of mistake first: a comparison operator (`>` and `>=`), an integer one up or down,
   a range with or without its end (`..` and `..=`), `&&` and `||`, a negated condition, `min` and
   `max`, `+` and `-`. At most 300 changes (`--max`), each with a short time limit per test, since a
   changed loop condition can loop forever.
5. **Verification.** A change is accepted only if the program compiles, every test that failed
   now passes, every test that passed still passes, and the program's effects and trusted foreign
   code are unchanged. The first accepted change is printed as a diff (exit 0); when none is
   found, the ranked functions are the hand-over to a person or an agent (exit 1).
6. **Independent faults.** When no single change fixes every failing test, a change that makes
   some of them pass, and changes no other test's result, is kept as a partial fix. When the
   partial fixes together cover every failing test and sit on different lines, they are applied
   together and verified like a single change; otherwise they are reported (`partial` in the
   JSON), and `--apply` writes nothing.

```text
1 of 3 tests fail:
  "the middle band is watched": panicked at main.sg:37:5: assertion failed: decide(50) == Decision.Watch
where the fault probably is (Ochiai suspiciousness from the tests' coverage):
  0.58  decide  main.sg:7
  0.00  label  main.sg:19
this change makes every test pass (candidates tried: 2):
  main.sg in decide: `>` -> `>=`
--- a/main.sg
+++ b/main.sg
@@ -12,1 +12,1 @@
-    } else if risk > 50 {
+    } else if risk >= 50 {
verified: it compiles, every test passes, and the program's effects and trusted foreign code are unchanged
```

With `--json` the report has `outcome` (`patched`, `nothing_to_do`, `no_tests`,
`does_not_compile` or `not_found`), the failing tests, the ranked `suspects` (function, file, line,
score, failing and passing tests that ran it, and whether a failing test panicked in it), and for
a patch the `changes` (file, byte range, original and replacement text, kind) and the `diff`.

A test that passes only after a change is evidence, not proof: the patch is shown for review,
and a wrong test is never "fixed" by bending the code to it when no single change does that,
nor by editing it. The test suite runs the engine on a corpus of seven kinds of bug, and on
programs where the right result is to stop: no tests, a fault no single change fixes, a wrong
test, a contract the tests contradict, and a program that already works.

## `sigra review`

The PR Guardian. `sigra review` reviews a change the way the gate measures it, then explains
what is wrong with it. It reads, builds and tests; it never edits a file, commits, pushes or
merges, and a fix it finds is a suggestion that a person applies.

```bash
sigra review                                   # the project here, against HEAD
sigra review --all --base $(git merge-base origin/main HEAD)   # every project a branch touches
```

For each program, with files and lines from the top of the repository:

- **Errors**, each with the compiler's whole diagnostic (where a value moved, the help) and the
  first paragraph of the error index's explanation; ownership and borrowing errors included. When
  the compiler's machine-applicable fixes make the program compile and pass its tests, they are
  the suggested fix.
- **Authority**: effects the program gains, each with the call path from `main` and reported at
  the function the change added or changed on that path; foreign functions it starts to trust;
  new `unsafe` code.
- **Contracts and tests**: clauses removed (an error unless approved) or added (a notice); tests
  removed or edited.
- **Tests.** The tests run once, with coverage. Each failing test is checked against the base: it
  *passed* (a regression), is *new*, or *failed* already. A test that failed before the change is
  reported as a notice and is not the change's doing; the base's tests run only when a test fails.
- **The fault**: the repair engine's ranked functions, each marked when the change touched it,
  and a verified fix or partial fixes as diffs (`--max N` candidates, 100 by default, `--fix-time
  SECS`, 120 by default).
- **What the change does**: the gate's facts.

The verdict is `looks good` (exit 0) or `needs attention` (exit 1), with the gate's reasons and
the review's own (`regression`, `test-failure`, `tests-not-run`); 2 is an error. The gate's
policy flags approve what the review flags. Formats:

| Flag | Output |
| --- | --- |
| (none) | text for a terminal |
| `--json` | `verdict`, and per program `reasons` (kind, text), `tests` (with `failing`, each with `before`), `suspects`, `fixes` (with `complete`, `fixes`, `diff`), `findings` (level, kind, file, line, title, message, detail) and `facts` (the gate's report) |
| `--markdown` | a pull request comment, under 60,000 characters, starting with `<!-- sigra-review -->`; text from the program appears as inline code, so it cannot mention people or add HTML |
| `--annotations` | GitHub workflow commands: in a GitHub Actions job, the findings appear on the lines of the pull request |
| `--markdown-file PATH` | also writes the comment to PATH |

`--all` reviews every project (a directory with a `sigra.toml` that git tracks) below the current
directory that the change touches, and names the others. Each project's tests run with the
effects, link arguments and time limit in its `sigra.toml`.

[`integrations/github`](../integrations/github/README.md) has a GitHub Actions workflow that
runs the review on every pull request and keeps one comment up to date. It is a template that
does nothing until a person turns it on. It runs the pull request's code with a read-only token,
and posts from a separate job that never runs it.

## What comes next

The plan (Track D in [`PLAN.md`](../PLAN.md)):

- Running the agent benchmark ([`benchmarks/agents`](../benchmarks/agents/README.md)) with real
  models. The harness, the tasks (including ones where the right result is to change nothing) and
  a Claude adapter are done. Running it is paid API use, so the owner does it.
- A tier of the repair engine where a model proposes larger patches from the same localization,
  checked by the same verification.
