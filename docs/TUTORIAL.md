# Lina Sigra tutorial: the Black Fox desk

This tutorial builds one small program, the **Black Fox desk**, from a first line of output to a
tested, multi-module project that reads its data from a file. The desk looks at a week of risk
readings and decides, for each day, whether to **run**, **watch** or **pause**. Along the way it
covers the parts of Lina Sigra you use every day: types, enums and `match`, structs and methods,
ownership, `Option` and `Result`, effects, contracts, tests, modules, maps, the tools, and a call
into C.

Every program here is checked by the test suite (`compiler/tests/tutorial.rs`): the code is
compiled and run, and the outputs shown are the outputs it gives.

You need the compiler built from this repository (`cd compiler && cargo build --release`, then put
`compiler/target/release` on your `PATH`) and clang.

## 1. A project

```bash
sigra new blackfox
cd blackfox
```

`sigra new` creates `sigra.toml`, which names the project and its entry module, and
`src/main.sg`. Replace `src/main.sg` with:

```sigra
// src/main.sg
fn main() uses console {
    println("Black Fox desk is open")
}
```

and run it with `sigra run`:

```text output
Black Fox desk is open
```

Inside a project, commands need no file name: `sigra run`, `sigra build`, `sigra test` and
`sigra check` use the entry module that `sigra.toml` names.

`uses console` is the first thing that sets Sigra apart: **a function says what it can touch.**
Printing is the `console` effect. A function without a `uses` clause cannot print, read files,
use the network or read the clock, and neither can anything it calls. You will see why that
matters in chapter 7.

## 2. Values, lists and functions

A week of readings is a list of numbers. The desk wants their average:

```sigra
// src/main.sg
fn average(values: List<Int>) -> Float {
    var total = 0
    for v in values {
        total += v
    }
    total.to_float() / values.len().to_float()
}

fn main() uses console {
    let risks = [35, 62, 91, 48, 77]
    println(f"{risks.len()} readings, average {average(risks):.1}")
}
```

```text output
5 readings, average 62.6
```

- `let` names a value that does not change; `var` one that does.
- Types are inferred inside a function (`risks` is a `List<Int>`) and written in signatures.
- The last expression of a function is its result.
- `f"..."` is a format string: `{expr}` inserts a value, `{expr:.1}` a `Float` with one decimal.
- **Numbers never convert by themselves.** `total` is an `Int` and the result is a `Float`, so the
  conversion is written out: `to_float()`. Integer arithmetic is checked: an overflow stops the
  program with a message instead of wrapping around silently.

## 3. Decisions: enums and `match`

The desk's decision is one of three things, so it is an enum:

```sigra
// src/main.sg
enum Decision {
    Pause,
    Watch,
    Run,
}

fn decide(risk: Int) -> Decision {
    if risk >= 80 {
        Decision.Pause
    } else if risk >= 50 {
        Decision.Watch
    } else {
        Decision.Run
    }
}

fn label(d: Decision) -> String {
    match d {
        Pause => "PAUSE",
        Watch => "WATCH",
        Run => "RUN",
    }
}

fn main() uses console {
    let days = ["mon", "tue", "wed", "thu", "fri"]
    let risks = [35, 62, 91, 48, 77]
    for i in 0..days.len() {
        println(f"{days[i]}: {label(decide(risks[i]))}")
    }
}
```

```text output
mon: RUN
tue: WATCH
wed: PAUSE
thu: RUN
fri: WATCH
```

A `match` must handle every case. Forget one, and the program does not compile:

```sigra
// try.sg
enum Decision {
    Pause,
    Watch,
    Run,
}

fn label(d: Decision) -> String {
    match d {
        Pause => "PAUSE",
        Watch => "WATCH",
    }
}

fn main() {}
```

```text error=E0408 check=try.sg
error[E0408]: non-exhaustive match: `Decision.Run` is not covered
```

If someone adds a fourth decision later, every `match` that does not handle it is reported. There
is no `null` in Sigra and no "default" that hides a new case unless you write `_ => ...`.

## 4. Readings: structs and methods

A reading is a day and a risk. A `struct` keeps them together, and an `impl` block gives it
methods:

```sigra
// src/main.sg
enum Decision {
    Pause,
    Watch,
    Run,
}

fn decide(risk: Int) -> Decision {
    if risk >= 80 {
        Decision.Pause
    } else if risk >= 50 {
        Decision.Watch
    } else {
        Decision.Run
    }
}

fn label(d: Decision) -> String {
    match d {
        Pause => "PAUSE",
        Watch => "WATCH",
        Run => "RUN",
    }
}

struct Reading {
    day: String,
    risk: Int,
}

impl Reading {
    fn decision(self) -> Decision {
        decide(self.risk)
    }
}

fn main() uses console {
    let week = [
        Reading { day: "mon", risk: 35 },
        Reading { day: "tue", risk: 62 },
        Reading { day: "wed", risk: 91 },
        Reading { day: "thu", risk: 48 },
        Reading { day: "fri", risk: 77 },
    ]
    var pauses = 0
    for r in week {
        println(f"{r.day}: {label(r.decision())}")
        if r.decision() == Decision.Pause {
            pauses += 1
        }
    }
    println(f"days paused: {pauses} of {week.len()}")
    println(week[2])
}
```

```text output
mon: RUN
tue: WATCH
wed: PAUSE
thu: RUN
fri: WATCH
days paused: 1 of 5
Reading { day: "wed", risk: 91 }
```

Every value can be printed and compared with `==`; you do not write that code yourself.

## 5. Ownership: who may change what

Sigra frees memory without a garbage collector and without `free`, by knowing who owns each
value. A parameter is **borrowed** unless it says otherwise: the function can read it but not
change it, and the caller keeps it. A `mut` parameter may be changed, and the call says so too:

```sigra
// src/main.sg
struct Reading {
    day: String,
    risk: Int,
}

fn correct(mut week: List<Reading>, day: String, risk: Int) {
    for i in 0..week.len() {
        if week[i].day == day {
            week[i].risk = risk
        }
    }
}

fn main() uses console {
    var week = [Reading { day: "mon", risk: 35 }, Reading { day: "tue", risk: 62 }]
    correct(mut week, "tue", 70)
    println(week)
}
```

```text output
[Reading { day: "mon", risk: 35 }, Reading { day: "tue", risk: 70 }]
```

Seeing `mut week` at the call tells a reader, and a reviewer, which arguments a call can change.

A `String` or a `List` has one owner. Giving it to someone else **moves** it, and the old name can
no longer be used:

```sigra
// try.sg
fn main() uses console {
    let note = "check wednesday"
    let sent = note
    println(note)
}
```

```text error=E0501 check=try.sg
error[E0501]: use of moved value `note`
```

Write `let sent = note.clone()` when you need two copies. The compiler never copies a string or a
list behind your back, so the cost of a program is the cost you can see in its source.

## 6. Missing and wrong data: `Option`, `Result` and `?`

Real readings come as text, such as `"wed 91"`, and text can be wrong. Sigra has no exceptions: a
function that can fail returns a `Result`, and one that can come up empty returns an `Option`.
`parse_int()` returns an `Option<Int>`:

```sigra
// src/main.sg
struct Reading {
    day: String,
    risk: Int,
}

fn parse_reading(line: String) -> Result<Reading, String> {
    let parts = line.split(" ")
    if parts.len() != 2 {
        return Err(f"expected `day risk`, found `{line}`")
    }
    let risk = match parts[1].parse_int() {
        Some(r) => r,
        None => return Err(f"`{parts[1]}` is not a number"),
    }
    Ok(Reading { day: parts[0].clone(), risk: risk })
}

fn parse_week(text: String) -> Result<List<Reading>, String> {
    var week: List<Reading> = []
    for line in text.split("\n") {
        let line = line.trim()
        if !line.is_empty() {
            week.push(parse_reading(line)?)
        }
    }
    Ok(week)
}

fn main() uses console {
    println(parse_week("mon 35\ntue 62"))
    println(parse_week("mon 35\ntue sixty"))
}
```

```text output
Ok([Reading { day: "mon", risk: 35 }, Reading { day: "tue", risk: 62 }])
Err("`sixty` is not a number")
```

`parse_reading(line)?` means: if this is an `Err`, return it from `parse_week` now; otherwise take
the value out. The type of every function says whether it can fail, and the compiler checks that
every failure is handled or passed on.

## 7. Reading the week from a file: effects

The readings now come from a file. Save this as `week.txt` next to `sigra.toml`:

```text file=week.txt
mon 35
tue 62
wed 91
thu 48
fri 77
```

Reading a file is the `fs.read` effect. Try to read it from a function that does not say so:

```sigra
// try.sg
fn main() uses console {
    let text = read_file("week.txt")
    println(text)
}
```

```text error=E0601 check=try.sg
error[E0601]: `main` performs the effect `fs.read`, which its signature does not declare
```

The fix the compiler offers is the honest one: write `uses console, fs.read`. Effects travel up
the call graph, so `main`'s signature lists everything the program can touch. `sigra effects`
prints that list, and a reviewer, or a tool, can see a change that adds network access without
reading every line.

Running a program grants it only `console` by default. A project grants more in `sigra.toml`:

```toml file=sigra.toml
[package]
name = "blackfox"
version = "0.1.0"
main = "src/main.sg"

[run]
allow = ["fs.read"]

[test]
allow = ["fs.read"]
```

Now the desk reads its week from the file:

```sigra
// src/main.sg
enum Decision {
    Pause,
    Watch,
    Run,
}

fn decide(risk: Int) -> Decision {
    if risk >= 80 {
        Decision.Pause
    } else if risk >= 50 {
        Decision.Watch
    } else {
        Decision.Run
    }
}

fn label(d: Decision) -> String {
    match d {
        Pause => "PAUSE",
        Watch => "WATCH",
        Run => "RUN",
    }
}

struct Reading {
    day: String,
    risk: Int,
}

fn parse_reading(line: String) -> Result<Reading, String> {
    let parts = line.split(" ")
    if parts.len() != 2 {
        return Err(f"expected `day risk`, found `{line}`")
    }
    let risk = match parts[1].parse_int() {
        Some(r) => r,
        None => return Err(f"`{parts[1]}` is not a number"),
    }
    Ok(Reading { day: parts[0].clone(), risk: risk })
}

fn parse_week(text: String) -> Result<List<Reading>, String> {
    var week: List<Reading> = []
    for line in text.split("\n") {
        let line = line.trim()
        if !line.is_empty() {
            week.push(parse_reading(line)?)
        }
    }
    Ok(week)
}

fn main() -> Result<(), String> uses console, fs.read {
    let week = parse_week(read_file("week.txt")?)?
    for r in week {
        println(f"{r.day}: {label(decide(r.risk))}")
    }
    Ok(())
}
```

```text output
mon: RUN
tue: WATCH
wed: PAUSE
thu: RUN
fri: WATCH
```

`main` returns a `Result`: if the file is missing or a line is wrong, the program prints the error
and exits with status 1.

## 8. Contracts

A risk is a percentage. `decide` can say so, and Sigra checks it on every call:

```sigra
// try.sg
enum Decision {
    Pause,
    Watch,
    Run,
}

fn decide(risk: Int) -> Decision
    requires 0 <= risk && risk <= 100
{
    if risk >= 80 {
        Decision.Pause
    } else if risk >= 50 {
        Decision.Watch
    } else {
        Decision.Run
    }
}

fn main() uses console {
    println(decide(120))
}
```

`requires` states what the caller must guarantee, and `ensures` what the function guarantees about
its `result`. They are part of the signature, so tools and readers see them, and a contract is
checked at run time. `sigra run try.sg` stops at the call:

```text panic run=try.sg
precondition failed in `decide`: requires 0 <= risk && risk <= 100
```

The message names the function and the condition, and the program exits with status 101. A
contract is pure: it cannot print or read files.

## 9. Tests

Tests live next to the code they test. A test that expects a panic says which:

```sigra
// src/main.sg
enum Decision {
    Pause,
    Watch,
    Run,
}

fn decide(risk: Int) -> Decision
    requires 0 <= risk && risk <= 100
{
    if risk >= 80 {
        Decision.Pause
    } else if risk >= 50 {
        Decision.Watch
    } else {
        Decision.Run
    }
}

fn label(d: Decision) -> String {
    match d {
        Pause => "PAUSE",
        Watch => "WATCH",
        Run => "RUN",
    }
}

fn main() uses console {
    println(label(decide(91)))
}

test "high risk pauses" {
    assert(decide(91) == Decision.Pause)
    assert(decide(80) == Decision.Pause)
}

test "the middle band is watched" {
    assert(decide(50) == Decision.Watch)
    assert(decide(79) == Decision.Watch)
}

test "a risk above 100 is refused" panics "precondition failed" {
    decide(120)
}

test "the week file is complete" uses fs.read {
    let text = read_file("week.txt").unwrap()
    assert(text.split("\n").len() >= 5)
}
```

`sigra test` runs each test in its own process, so tests cannot disturb each other:

```text test
test "high risk pauses" ... ok
test "the middle band is watched" ... ok
test "a risk above 100 is refused" ... ok (panicked as expected)
test "the week file is complete" ... ok

4 passed, 0 failed, 0 skipped
```

A test that uses an effect declares it, like any function, and runs only when the effect is
granted (here by `[test] allow` in `sigra.toml`).

## 10. Modules

The desk's rules deserve their own file. Every file is a module; `pub` marks what other modules
may use:

```sigra
// src/risk.sg
pub enum Decision {
    Pause,
    Watch,
    Run,
}

pub fn decide(risk: Int) -> Decision
    requires 0 <= risk && risk <= 100
{
    if risk >= 80 {
        Decision.Pause
    } else if risk >= 50 {
        Decision.Watch
    } else {
        Decision.Run
    }
}

pub fn label(d: Decision) -> String {
    match d {
        Pause => "PAUSE",
        Watch => "WATCH",
        Run => "RUN",
    }
}
```

`import risk` loads `risk.sg` from the importing file's directory:

```sigra
// src/main.sg
import risk

fn main() uses console {
    for r in [35, 62, 91] {
        println(f"{r}: {risk.label(risk.decide(r))}")
    }
}
```

```text output
35: RUN
62: WATCH
91: PAUSE
```

## 11. A summary with a map

How many days of each kind? A `Map` keeps keys in the order they were first inserted, so the
summary comes out the same on every run:

```sigra
// src/main.sg
import risk

fn main() uses console {
    let risks = [35, 62, 91, 48, 77, 83, 20]
    var counts: Map<String, Int> = Map.new()
    for r in risks {
        let l = risk.label(risk.decide(r))
        counts[l] = counts.get_or(l, 0) + 1
    }
    println(counts)
    println(f"paused on {counts.get_or("PAUSE", 0)} of {risks.len()} days")
}
```

```text output
{"RUN": 3, "WATCH": 2, "PAUSE": 2}
paused on 2 of 7 days
```

## 12. Calling C

Sigra calls C, C++ and Rust through the C ABI. A foreign function is declared in an
`extern "C"` block; here the C library's `labs`:

```sigra
// src/main.sg
import risk

extern "C" {
    fn labs(x: Int) -> Int
}

fn main() uses console {
    let monday = 35
    let tuesday = 62
    println(f"the risk moved by {labs(tuesday - monday)} points, to {risk.label(risk.decide(tuesday))}")
}
```

```text output
the risk moved by 27 points, to WATCH
```

A declaration is a promise the compiler cannot check, so it must state the foreign function's
effects truthfully, and `sigra effects` lists every foreign function a program trusts. Strings,
lists of numbers, C structs, raw pointers (inside `unsafe` blocks that state their effects) and
callbacks cross the boundary too; `sigra bind header.h` writes the declarations from a C header.
See chapter 13 of the [specification](../spec/SPEC.md).

## 13. The tools

The compiler knows the whole program, and its tools say what it knows:

```bash
sigra fmt                 # lay out every file the one canonical way
sigra check --json        # errors and warnings as JSON, each with a fix where one is certain
sigra effects             # everything the program can touch
sigra symbols decide      # where `decide` is, and its signature
sigra impact risk.decide  # what a change to `decide` can affect
sigra deadcode            # what can be deleted, and how sure that is
sigra gate --test         # what a change did since the last commit, and whether to accept it
```

These are built for people and for AI agents alike. `sigra gate` fails a change that adds an
effect, trusts new foreign code, weakens a contract or edits a test without approval, and
`sigra task` tells an agent when its work is done and when to stop. They are described in
[`AGENT_INTERFACE.md`](AGENT_INTERFACE.md).

## Where to go next

- The [specification](../spec/SPEC.md) defines the language precisely.
- [`examples/`](../examples) has more programs, and [`interop/`](../interop) a program that calls
  C, C++ and Rust.
- [`benchmarks/`](../benchmarks) compares Sigra with Rust, C++, Go and Python, with the
  numbers.
