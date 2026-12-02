# The Sigra Agent Interface

Coding agents, editors and review tools should not guess what a Sigra program means from its
text. The compiler already knows: the types, the effects each function may perform, who calls
whom, and which errors exist and how to fix them. These commands give that knowledge out as data.

The intended workflow follows one rule: **understand before changing, change only what is
necessary, verify before declaring success.**

1. **Find your way:** `sigra index` once, or `sigra symbols` and `sigra graph`.
2. **Before changing something:** `sigra impact NAME` lists the callers, the entry points, the
   contracts that must keep holding and the files to recheck.
3. **After the change:** `sigra check --json`, then `sigra fix` for machine-applicable fixes, and
   `sigra effects` to see whether the program's permissions changed.

| Command | Answers |
| --- | --- |
| `sigra check [--json] FILE` | Which errors and warnings exist, where, and how to fix them |
| `sigra fix FILE` | Applies the fixes the compiler is sure of, then checks again |
| `sigra explain CODE` | What an error code means, with examples (`--list` for all codes) |
| `sigra inspect [--json] FILE [NAME]` | Functions and types with parameter modes, effects, contracts, callers and callees |
| `sigra effects [--json] FILE` | Everything the program can touch, and the foreign functions it trusts |
| `sigra symbols [--json] FILE [QUERY]` | Every module, function, method, type, field, variant and constant, with location and extent |
| `sigra graph [--json \| --dot] FILE` | Imports, calls with call sites, which types each function uses, which types contain which |
| `sigra impact [--json] FILE NAME` | What a change to a function or type can affect |
| `sigra index [--out PATH] [--check] FILE` | All of the above in one file, and whether that file is still current |

## Common rules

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
  cannot resolve a name or `index --check` finds the index missing or stale; 2 for usage errors
  and unreadable files.

The examples below are real output for a small program with three modules: `app.sg` (the entry
file), `ledger.sg` and `util/numbers.sg`. It is the project in `compiler/tests/intel.rs`.

## `sigra check --json`

An array of diagnostics. Each one has `severity` (`error` or `warning`), a stable `code`, `title`,
`message`, `span` (`file`, `line`, `column`, `end_line`, `end_column`, `byte_start`, `byte_end`),
`label`, `related` spans, `notes`, `help`, and `fix` when the compiler is sure of the repair:
`{"span", "replacement", "message"}`. Codes never change meaning; `sigra explain CODE` documents
each one.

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

## What comes next

The plan (Track D in [`PLAN.md`](../PLAN.md)):

- Dead-code reports with a deletion confidence.
- A quality gate that compares two indexes and reports new effects, changed signatures and
  changed contracts.
- A stop protocol built on acceptance tests.
- A repair engine.
- A PR reviewer that uses these facts.
