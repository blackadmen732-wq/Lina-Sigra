# Lina Sigra Language Specification

**Draft 0.4** (2026-12-02). Copyright (c) 2026 Jahf Mark Aldonza. Licensed under
Apache-2.0.

This document defines the Lina Sigra programming language as implemented by the compiler in
`compiler/`: the 0.3 language and the additions of 0.4, which are marked *(0.4)*. Sections marked **Normative** are rules a conforming implementation must follow;
the conformance suite in `tests/conformance/` checks them, and every rule below is covered by at
least one case there. Section 15 describes **planned** features and is not normative. The design
reasons behind these rules are in `docs/DESIGN.md`.

Notation: `code` is Sigra source; *italics* name grammar symbols (Appendix A); "error E0501" means
the compiler must reject the program with that diagnostic code (Section 14).

## Contents

0. Design requirements
1. Lexical structure
2. Programs, modules and items
3. Types
4. Declarations
5. Statements
6. Expressions
7. Patterns and matching
8. Ownership and borrowing
9. Effects
10. Contracts
11. Built-in functions and methods
12. Run-time behaviour
13. Foreign functions (Sigra Bridge)
14. Diagnostics
15. Planned features (non-normative)
- Appendix A: Grammar
- Appendix B: Changes from the 0.2 preview

---

## 0. Design requirements (Normative)

These requirements constrain every present and future feature. A feature that violates one is
not added.

| # | Requirement | How 0.3 meets it |
| --- | --- | --- |
| R1 | **Safety by default.** A program without foreign code has no undefined behaviour. | Ownership rules (§8), bounds-checked indexing, checked integer arithmetic, no null, no uninitialised variables. |
| R2 | **Visible authority.** What a function can do to the outside world is part of its signature. | Effects (§9), checked by the compiler and granted by the host. |
| R3 | **Predictable execution.** The same inputs produce the same outputs. | Defined evaluation order (§12.1), defined integer and float semantics (§6.4, §6.5), deterministic destruction (§12.2), stable sorting, deterministic formatting. Code without effects is deterministic. |
| R4 | **Understandable by people and by machines.** One obvious way to write each construct, and everything the compiler knows is available as data. | Familiar syntax (§1), stable diagnostic codes with machine-applicable fixes (§14), `sigra check --json`, `sigra inspect --json`, `sigra effects --json`. |
| R5 | **Verifiable.** Intent can be written down and checked. | Types, effects, contracts (§10), exhaustive matching (§7.4), a public conformance suite. |
| R6 | **Productive.** Common tasks need little code. | Local type inference, f-strings, `?`, a prelude, helpful errors. |
| R7 | **No hidden costs.** Performance is predictable. | No garbage collector, no implicit copies of heap data (`.clone()` is explicit), values laid out inline, generics compiled per type. |

---

## 1. Lexical structure (Normative)

### 1.1 Source text

A source file is UTF-8 text with the extension `.sg`. Identifiers are ASCII; any Unicode text may
appear inside string literals and comments. Tabs and spaces are whitespace.

### 1.2 Statements end at the end of a line

A line break ends a statement when all of the following hold:

1. it is not inside parentheses `( )` or brackets `[ ]` (inside braces `{ }` it does count);
2. the last token before it can end an expression: an identifier, a literal, `true`, `false`,
   `self`, `Self`, `)`, `]`, `}`, `?`, `return`, `break` or `continue`;
3. the next line that is not blank and not only a comment does not start with `.` followed by
   anything other than a second `.` (a method chain continues).

So a line that ends with an operator or a comma continues on the next line, and so does a line
that starts with `.method()`. A block comment that spans lines counts as one line break.
Semicolons are not used: `;` is error E0101 (with a fix that removes it).

Additionally, `else` may start on the line after the `}` it follows, and the parts of a function
signature (`->`, `uses`, `requires`, `ensures` and the body's `{`) may start on new lines.

### 1.3 Comments

`//` starts a comment that runs to the end of the line. `/* ... */` comments nest. An
unterminated block comment is error E0105.

### 1.4 Identifiers and naming

*Identifier* = `[A-Za-z_][A-Za-z0-9_]*`. The identifier `_` alone is the wildcard.

Names of structs, enums, variants and generic parameters must start with an upper-case letter
(error E0206, with a fix). In patterns this is what distinguishes a variant (`Circle`) from a new
binding (`circle`).

### 1.5 Keywords

Keywords: `as const else ensures enum extern false fn for if impl import in let match mut own pub
requires return self Self struct true unsafe uses var while _` and `break continue`.

Reserved for planned features (error E0207 when used as a name): `agent async await defer dyn
loop move ref region scope spawn static super trait type where yield`.

`test` and `panics` are keywords only at the start of a test item (§4.5); elsewhere they are
ordinary names.

### 1.6 Literals

- **Integers**: decimal `42`, `1_000_000`; hexadecimal `0xFF`; octal `0o17`; binary `0b1010`.
  `_` may separate digits. A literal must fit in its type (`Int` unless the context expects a
  sized integer type, §3.6), otherwise E0104 (more than 128 bits) or E0415 (out of range). A `-`
  directly before a literal forms a negative literal, so `-9223372036854775808` is valid;
  `-5.abs()` means `-(5.abs())`.
- **Floats**: digits with a fractional part and/or an exponent: `2.5`, `1e9`, `2.5e-3`. Both
  sides of `.` need digits (`1.` is not a float), so `0..10` is a range.
- **Booleans**: `true`, `false`.
- **Strings**: `"..."` on one line (E0102 otherwise). Escapes: `\n \r \t \0 \\ \" \'` and
  `\u{X}` with 1 to 6 hex digits naming a Unicode scalar value. Anything else after `\` is E0103.
- **Characters** *(0.4)*: one ASCII character or escape in single quotes, such as `'a'`, `'#'`,
  `'\n'` or `'\''`, is an integer literal whose value is that character's byte (`'A'` is `65`), so
  it compares with `String.byte(i)` and goes to `push_byte`. Its type is inferred like any integer
  literal. An empty literal, a character outside ASCII, or more than one character is E0107; more
  than one character in single quotes is read as a string written with the wrong quotes, with a fix
  to double quotes.
- **Format strings**: `f"..."` interpolates expressions in braces: `{expr}` (display form),
  `{expr:?}` (debug form, §12.4) and `{expr:.N}` (a `Float` or `Float32` with N decimals,
  0 ≤ N ≤ 17; E0414 for other types). `{{` and `}}` are literal braces. Unbalanced braces or other specifications are
  E0106.
- **Unit**: `()`.

### 1.7 Operators and punctuation

`+ - * / % == != < <= > >= && || ! & | ^ << >> = += -= *= /= %= -> => . .. ..= , : ? ( ) { } [ ]`

---

## 2. Programs, modules and items (Normative)

### 2.1 Files and modules

Every file is a module. The file given to the compiler is the **entry module** and must contain
`fn main` (E0312). *(0.4)* In a project, the entry module is the one its `sigra.toml` names; the
project file is read by the tools and changes nothing in the language. `main` takes no parameters and returns `()` or `Result<(), E>`. It may declare
effects.

`import a.b` loads the file `a/b.sg` relative to the directory of the importing file and binds it
under the name `b`; `import a.b as c` binds it as `c`. A missing file is E0308; an import cycle is
E0309. A module imported along several paths is loaded once.

*(0.4)* **Dependencies.** When the importing file belongs to a project (the nearest `sigra.toml` above
it) whose `[dependencies]` table lists `NAME`, `import NAME` loads that dependency's library
module (its `[package] lib`, by default `src/lib.sg` or `lib.sg`) and `import NAME.a.b` loads
`a/b.sg` relative to the library module's directory. A dependency is visible only to the files
of the project that lists it. If a file `NAME.sg` (or `NAME/a/b.sg`) also exists next to the
importing file, the import is ambiguous: E0308. A git dependency must have been fetched at the
commit `sigra.lock` pins (`sigra fetch`); otherwise the import is E0308. Analysis never fetches.

*(0.4)* `import std.NAME` imports a module of the **standard library**, which is compiled into
the compiler, so `std` never names a directory of the program. The standard library has one
module so far, `std.time` (§11.8); any other name is E0308. Standard modules are ordinary Sigra:
their private items stay private, and their functions declare their effects.

### 2.2 Items

A module is a sequence of items: `fn`, `struct`, `enum`, `impl`, `import`, `const`,
`extern "C"` blocks and `test` items (§4.5). Statements outside items are E0204. Items may appear in any order; a function
may call functions defined later.

### 2.3 Visibility

Items, methods and struct fields are private to their module unless marked `pub`. Using a
private item, method or field from another module is E0307. Struct literals of a type from
another module need every field to be `pub`.

### 2.4 Names

Items exist only at the top level of a module; declaring one inside a function body is E0201.
Items are visible in the whole module, so functions and types can refer to each other, and to
themselves, in any order. Within a module, item names are unique (E0303). The built-in type
names `Int Float Bool String List Option Result` cannot be redefined. Name lookup in expressions
searches, in order: local variables (innermost first), the module's items, the prelude (`Option`,
`Result`, `Some`, `None`, `Ok`, `Err`), then built-in functions. Unknown names are E0301; the
compiler suggests similar names.

### 2.5 The prelude

The prelude (`stdlib/prelude.sg`) is ordinary Sigra, compiled with every program and visible in
every module. It defines `Option<T>` and `Result<T, E>` and their methods (§11.6).

---

## 3. Types (Normative)

### 3.1 Built-in types

| Type | Values |
| --- | --- |
| `Int` | 64-bit signed integers (two's complement) |
| `Float` | IEEE 754 binary64 |
| `Int8`, `Int16`, `Int32` | signed integers of 8, 16 and 32 bits *(0.4, §3.6)* |
| `UInt8`, `UInt16`, `UInt32`, `UInt64` | unsigned integers of 8, 16, 32 and 64 bits *(0.4)* |
| `Float32` | IEEE 754 binary32 *(0.4)* |
| `Int64`, `Float64` | other names for `Int` and `Float` *(0.4)* |
| `Bool` | `true`, `false` |
| `String` | a sequence of bytes, conventionally UTF-8 (§11.3) |
| `()` | the unit value `()` |
| `List<T>` | a growable sequence of `T` |
| `Map<K, V>` | keys of type `K` with one value of type `V` each, in insertion order *(0.4, §11.7)* |
| `Ptr<T>` | a raw C pointer to C data, for the Sigra Bridge *(0.4, §13)* |
| `fn(A, B) -> R` | a Sigra function as a value *(0.4, §3.7)* |
| `extern "C" fn(A, B) -> R` | a C function pointer, for callbacks *(0.4, §13.2)* |
| `Set<T>` | distinct values of type `T`, in insertion order *(0.4, §11.7)* |
| `Option<T>` | `Some(T)` or `None` (prelude enum) |
| `Result<T, E>` | `Ok(T)` or `Err(E)` (prelude enum) |

There is no null. The type `Never` is the type of expressions that do not produce a value
(`return`, `break`, `continue`, `panic(..)`, `exit(..)`); it fits wherever any type is expected.

### 3.2 Structs and enums

```sigra
struct Point { x: Float, y: Float }          // fields separated by commas or line breaks
enum Shape { Circle(Float), Rect(Float, Float), Empty }
struct Pair<A, B> { first: A, second: B }    // generic
```

A struct or enum may refer to itself directly or indirectly (`enum Tree { Leaf, Node(Tree, Tree) }`).
Such fields are stored behind heap pointers automatically; no `Box` type is needed, and the value
semantics are unchanged. An enum needs at least one variant.

### 3.3 Copy and move types

A type is **Copy** if it is a number type, `Bool`, `()`, a function type, or a struct or enum whose fields are all
Copy, and it is not recursive. `String`, `List<T>`, `Map<K, V>`, `Set<T>` and every type containing
one are **move** types.
Copy values are duplicated when used by value; move values are moved (§8).

### 3.4 Generics and bounds

Functions, structs and enums may have type parameters: `fn first<T>(xs: List<T>) -> Option<T>`.
Type arguments are inferred at each use; generic code is compiled separately for each set of type
arguments used.

A type parameter may require **bounds**, built-in capabilities in Sigra 0.3:

| Bound | Means | Satisfied by |
| --- | --- | --- |
| `Copy` | values are copied, not moved | Copy types (§3.3) |
| `Clone` | `.clone()` makes a deep copy | every type |
| `Eq` | `==` and `!=` | every type |
| `Ord` | `<`, `<=`, `>`, `>=`, sorting | the number types, `String`, `Bool` |
| `Show` | printing and `f"{x}"` | every type |

Inside a generic function, an operation on a type parameter needs the matching bound
(`fn less<T: Ord>(a: T, b: T) -> Bool { a < b }`); otherwise E0409. At a call, every type argument
must satisfy the bounds (E0409). Bounds declared on a struct or enum apply in its impl blocks.

### 3.5 Type inference

Types of local variables, list literals, `None`, `[]` and generic calls are inferred within a
function body by unification. A type that is not determined by the end of the function is E0404
("annotate it"). There are no implicit conversions: `Int` and `Float` never mix (E0401, E0403);
convert with `.to_float()` or `.to_int()`. The same holds for the sized number types (§3.6).

A generic struct or enum value built where a type is expected takes that type's arguments before
its fields are checked: in `let x: Option<UInt8> = Some(3)` the literal is a `UInt8`. A call of a
generic function does the same with the type it is expected to produce, when that type is known:
in `let xs: List<Float32> = List.filled(3, 1.5)` the literal is a `Float32` *(0.4)*.

### 3.6 Sized numbers *(0.4)*

The sized integer types `Int8`, `Int16`, `Int32`, `UInt8`, `UInt16`, `UInt32` and `UInt64` hold
the integers of their range (`Int8`: -128 to 127; `UInt8`: 0 to 255; `UInt64`: 0 to
18446744073709551615). `Float32` holds IEEE 754 binary32 values. `Int` and `Float` stay the
default number types.

- **Literals take the expected type.** A number literal (with or without a leading `-`) has the
  sized type the context expects: the declared type of a variable, constant, parameter, field or
  return value, the element type of a list, or the type of the other operand of a binary operator
  (`x + 1` with `x: UInt8` adds two `UInt8`s). Otherwise an integer literal is an `Int` and a float
  literal a `Float`. A literal outside its type's range is E0415; an integer literal where a
  `Float32` is expected is E0401 (write `1.0`).
- **No mixing.** Both operands of a binary operator have the same type: `Int8 + Int16`,
  `Int + UInt8` and `Float32 * Float` are E0403, and a sized value is never accepted where another
  number type is expected (E0401). Conversions are explicit methods (§11.2).
- **Checked conversions.** `x.to_int8()` ... `x.to_uint64()`, `x.to_int()`, `x.to_float()` and
  `x.to_float32()` convert between any two number types. A value that does not fit in the target
  type panics (§12.3); floats convert to integers by truncation toward zero, and `NaN` fits no
  integer type; integers convert to floats by rounding to the nearest value; a finite `Float`
  beyond `Float32`'s range panics. Each `to_X()` has a `try_to_X()` that returns `None` instead of
  panicking.
- **Arithmetic** follows §6.4 and §6.5 in the operand type: overflow of the type's range panics,
  and `wrapping_add`, `wrapping_sub` and `wrapping_mul` (§11.2) compute modulo 2^bits instead.
- **Ranges** (`a..b`) and list indices are `Int`; convert a sized value with `.to_int()`.
- **Foreign functions** take and return every number type with its C type (§13).

---

### 3.7 Functions as values *(0.4)*

`fn(A, B) -> R` is the type of a function taken as a value (`fn(A)` returns nothing). Naming a
function without calling it gives such a value: `xs.sort_by(by_score)`, `let f: fn(Int) -> Int =
double`. A value can be passed, returned, stored in a variable, a field, a list or a map, compared
with `==` (the same function), and printed (as `fn`). It is Copy. Calling it is `f(x, y)`, or
`(value.field)(x, y)` for one held in a field; its contracts are checked as in a direct call.

A function can be a value when it is a plain top-level function: not a method, a generic
function, a built-in or a foreign function, with plain (borrowed) parameters, and **without
effects** (E0417). The last rule keeps the effect system whole: a value can be called anywhere,
including in functions whose `uses` list does not cover what the function behind it does. Where
C expects an `extern "C" fn(...)`, a function becomes a callback instead (§13.2).

```sigra
struct Student { name: String, score: Int }

fn higher_score(a: Student, b: Student) -> Bool {
    a.score > b.score
}

fn main() uses console {
    var students = [Student { name: "ann", score: 70 }, Student { name: "bob", score: 95 }]
    students.sort_by(higher_score)
    println(students[0].name)    // bob
}
```

The same values drive `map` and `filter` (§11.4): `scores.filter(passed).map(name_of)`.

Sigra has no closures (anonymous functions); a function value cannot capture local variables.

## 4. Declarations (Normative)

### 4.1 Functions

```sigra
fn name<T: Bound>(a: Type, mut b: Type, own c: Type) -> Return uses effect1, effect2
    requires condition
    ensures condition
{
    body
}
```

- A parameter is passed in one of three **modes** (§8): plain (a read-only borrow), `mut` (an
  exclusive, mutable borrow) or `own` (ownership is transferred).
- `-> Return` may be omitted for `()`.
- `uses` lists the function's effects (§9). Without it the function is pure.
- `requires` and `ensures` clauses are contracts (§10).
- The last expression of the body is the return value if the function returns a value. A function
  that returns a value must do so on every path (E0410).

### 4.2 Impl blocks and methods

```sigra
impl<T> Stack<T> {
    fn new() -> Stack<T> { Stack { items: [] } }      // associated function: Stack.new()
    fn len(self) -> Int { self.items.len() }           // borrows self: s.len()
    fn push(mut self, own x: T) { self.items.push(x) } // changes self: s.push(1)
    fn into_items(own self) -> List<T> { self.items }  // consumes self
}
```

An impl block must be in the module that defines the type, and must name the type with exactly
its own generic parameters (E0310). Inside it, `Self` names the type. The first parameter `self`,
`mut self` or `own self` makes a function a method; `self` elsewhere is E0313. Method names are
unique per type (E0303).

### 4.3 Constants

`const NAME: Type = expression` where the expression uses only literals, operators and other
constants (E0416). Constants of a number type, `Bool` and `String` are evaluated at compile time
with the typing rules of code: literals take the declared type, both operands of an operator have
the same type, and a result outside its type's range (or a division by zero) is E0415. A value of
another type than the declared one is E0401. The type annotation may be omitted; the constant then
has its value's type.

### 4.4 Foreign functions

See §13.

### 4.5 Tests

`test "what it checks" [uses effects] [panics "text"] { body }` declares a test: a function
without parameters or result that only `sigra test` calls. It has no name in scope, so nothing
can call it. Its name is a non-empty string literal (E0201 if empty), unique within its module
(E0303); `pub` is not allowed (E0201). The body is checked like a function body:

- types and ownership are checked as in any function;
- a test that prints declares `uses console` (E0601), as any function would;
- `?` is not available, because a test returns nothing (E0406).

Tests are not part of the program. `sigra build` and `sigra run` leave them out, and the
program's effect footprint (§9.3) does not include them. Functions that only tests use are not
reported as unused (W0801). A module that contains tests needs no `main` and is then a test
suite: it can be checked and tested, but not built or run (E0312).

`sigra test` runs every test of the program, in every module, each in its own process:

- A test **passes** when its body returns.
- It **fails** when it:
  - panics (§12.3);
  - calls `exit`;
  - does not finish within the time limit (10 seconds by default).
- With `panics "text"`, a test passes only if it panics with a message that contains `text`. It
  fails if it returns, or if it panics with another message. This is how a contract violation is
  tested: `test "negative amounts are refused" panics "precondition failed" { ... }`.
- A test that uses an effect the run does not grant is **skipped**. `console` is granted; other
  effects are granted with `--allow`, as for `sigra run` (§9.3).

Because every test runs in its own process, tests cannot affect each other, and the order in
which they run does not matter.

---

## 5. Statements (Normative)

| Statement | Meaning |
| --- | --- |
| `let x = e` / `let x: T = e` | immutable binding; `e` is evaluated and moved or copied into `x` |
| `var x = e` | mutable binding |
| `place = e` | assignment to a variable, field or element; the old value is dropped |
| `place op= e` | `+= -= *= /= %=` on `Int` and `Float`; `+=` also appends to a `String` |
| expression | evaluated; its value is dropped |
| `return` / `return e` | leave the function |
| `while c { }` | loop while `c` is `true` |
| `while let p = e { }` | loop while `e` matches `p` |
| `for x in a..b { }` | `x` takes `a, a+1, ..., b-1`; `a..=b` includes `b`; an empty or reversed range runs zero times |
| `for x in list { }` | `x` borrows each element in order (a copy for Copy elements); over a temporary list, `x` owns each element (O4) |
| `break` / `continue` | leave / restart the innermost loop (E0411 outside a loop) |

Every variable is initialised where it is declared. Variables may be shadowed by a later `let`.
Range bounds are evaluated once, before the loop. `for` over a range never overflows, even with
`..= 9223372036854775807`.

`if`, `match` and blocks are expressions (§6.10). Used as statements, their branches' values are
dropped and `if` needs no `else`.

---

## 6. Expressions (Normative)

### 6.1 Precedence

From lowest to highest; binary operators are left-associative except comparisons, which are
non-associative (`a < b < c` is E0201):

| Level | Operators |
| --- | --- |
| 1 | `\|\|` |
| 2 | `&&` |
| 3 | `== != < <= > >=` |
| 4 | `\|` |
| 5 | `^` |
| 6 | `&` |
| 7 | `<< >>` |
| 8 | `+ -` |
| 9 | `* / %` |
| 10 | unary `-` `!` |
| 11 | postfix: call `f(..)`, method `.m(..)`, field `.f`, index `[i]`, `?` |

Struct literals are not allowed directly in the condition of `if`, `while`, `for` and `match`
(parenthesise them).

### 6.2 Operands

| Operator | Operand types | Result |
| --- | --- | --- |
| `+ - * / %` | two numbers of the same type | same |
| `+` | `String, String` | a new `String` |
| `& \| ^ << >>` | two integers of the same type (`Int` or a sized integer) | same |
| `== !=` | `T, T` (any type: structural) | `Bool` |
| `< <= > >=` | numbers of the same type, `String` (byte-wise), `Bool` (`false < true`) | `Bool` |
| `&& \|\| !` | `Bool` | `Bool` |
| unary `-` | `Int`, `Float`, `Int8`, `Int16`, `Int32`, `Float32` | same |

Other combinations are E0403. Conditions (`if`, `while`, guards, contracts) must be `Bool` (E0407):
there is no truthiness.

### 6.3 Logical operators

`a && b` evaluates `b` only if `a` is `true`; `a || b` only if `a` is `false`.

### 6.4 Integer arithmetic

These rules hold for `Int` and, in their own range and width, for every sized integer type.

- `+`, `-`, `*` and unary `-` whose result is outside the type's range **panic** (§12.3): for
  `Int` the 64-bit range, for `UInt8` 0 to 255, and so on. Unsigned types have no unary `-`.
- `/` truncates toward zero: `-7 / 2 == -3`. `%` has the sign of the dividend: `-7 % 2 == -1`.
- Division or remainder by zero panics; the smallest value of a signed type divided by `-1` (or
  its remainder by `-1`) panics (overflow), e.g. `-9223372036854775808 / -1`.
- `<<` and `>>` panic unless the shift amount is between 0 and the type's width minus one (63 for
  `Int`, 7 for `UInt8`); `<<` discards the bits shifted out; `>>` is arithmetic for signed types
  and logical for unsigned ones.
- `&`, `|`, `^` are bitwise on the two's-complement representation.
- Comparisons of unsigned values compare them as unsigned numbers.

### 6.5 Float arithmetic

IEEE 754 binary64 (`Float`) or binary32 (`Float32`, every result rounded to single precision) with
round-to-nearest-even. Operations are not fused (no implicit
multiply-add), so results are the same on every platform. Division by zero gives `inf`, `-inf` or
`NaN`; nothing panics. `NaN == NaN` is `false`; `NaN != NaN` is `true`; ordering with `NaN` is
`false`.

### 6.6 Calls and arguments

Arguments are evaluated left to right, after the receiver. For a `mut` parameter the argument must
be written `mut place`, where the place is mutable (§8.4); a missing or extra `mut` is E0505 (with
a fix). The wrong number of arguments is E0402. A C function pointer is called the same way, inside
`unsafe` (§13.2).

### 6.7 Field access, indexing and methods

`v.f` reads a struct field (E0304 if it does not exist; enums have no fields). `xs[i]` is the
element at `i` of a `List` and panics if `i < 0` or `i >= xs.len()`. *(0.4)* `m[key]` is the value
stored for `key` in a `Map` (the key has the map's key type, E0401) and panics if the key is
absent; it is a place, so it can be read, changed in place (`m[key] += 1`, `m[key].push(x)`) and
borrowed, but not moved out of (E0502). Assigning to it, `m[key] = value`, inserts the key or
replaces its value; the map gets its own copy of a key that is a place. Strings and sets cannot be
indexed (E0412). Method calls `v.m(args)` look up `m` among the methods of `v`'s type, then the
methods every type has (`clone`, `to_string`); unknown methods are E0305. `Type.f(args)` calls an
associated function; `module.f(args)` calls a function from an imported module.

### 6.8 Struct literals and variants

`Point { x: 1.0, y: 2.0 }` creates a struct; `Point { x, y }` is shorthand for `x: x, y: y`. Every
field must be given exactly once (E0311, E0304). Field values are evaluated in the order written.
Variants are created as `Shape.Circle(1.0)` or `Shape.Empty`; `Some(x)`, `None`, `Ok(x)`, `Err(e)`
need no prefix.

### 6.9 Lists

`[a, b, c]` creates a `List`; all elements have one type. `[]` needs its element type to be
inferable (E0404).

### 6.10 Block, if and match expressions

A block `{ ...; e }` evaluates to its last expression. `if c { a } else { b }` evaluates to `a` or
`b`; used for its value it needs an `else` (E0410). `match` evaluates to the selected arm. Arm
bodies may be any statement: `None => return 0`, `Some(n) => total += n`.

### 6.11 Format strings

`f"..."` produces a new `String`: literal parts and the display (or debug, or fixed-decimal) form
of each interpolated value (§12.4), in order. Interpolated values must satisfy `Show`.

### 6.12 The `?` operator

`e?` on a `Result<T, E>` evaluates to the `Ok` value, or returns `Err(e)` from the enclosing
function, which must return `Result<_, E>` with the same `E`. On an `Option<T>` it evaluates to
the `Some` value or returns `None` from a function returning an `Option`. Otherwise E0406.

---

## 7. Patterns and matching (Normative)

### 7.1 Patterns

| Pattern | Matches |
| --- | --- |
| `_` | anything |
| `name` (lower-case) | anything, binding it to `name` |
| `42`, `-1`, `"text"`, `true` | that value (`Int`, `String`, `Bool`; floats are not patterns, E0413) |
| `Variant`, `Variant(p1, p2)` | a variant of the matched enum, with sub-patterns for its fields |
| `Type.Variant(..)`, `module.Type.Variant(..)` | the same, written in full |
| `Some(p)`, `None`, `Ok(p)`, `Err(p)` | prelude variants |

A bare upper-case name is looked up among the variants of the matched value's enum (E0306 if it
is not one). A pattern of the wrong type or arity is E0413. A name bound twice in one pattern is
E0303.

### 7.2 Forms

`match e { pattern => body, ... }` with optional guards `pattern if condition => body`; arms are
separated by line breaks or commas. `if let pattern = e { } else { }` and
`while let pattern = e { }` match a single pattern.

### 7.3 Binding modes

A match **borrows** or **consumes** its value (§8.7). In a borrowing match, bindings of Copy type
are copies and other bindings are read-only borrows of parts of the matched value. In a
consuming match, bindings own the parts they bind, and the unbound parts are dropped.

### 7.4 Exhaustiveness

A `match` must cover every value of its type, including nested patterns (E0408). The error names a
missing pattern, e.g. ``Shape.Rect(_, _)`` or ``Some(None)``. Arms with guards never count as
covering a case. `Int` and `String` matches need a catch-all arm.

---

## 8. Ownership and borrowing (Normative)

Sigra's memory model is **ownership with scoped borrows**. Together the rules below guarantee
that a program without foreign code never reads freed or uninitialised memory, never frees memory
twice, and never has two writers (or a writer and a reader) of the same value at once.

**O1. Owners.** Every value has exactly one owner: a variable, a field or element of an owned
value, or a temporary. When the owner goes out of scope the value is dropped (§12.2).

**O2. Copy and move.** Using a value of Copy type by value copies it. Using a value of move type
by value moves it: in `let`, assignment, `return`, an `own` argument or `own self`, a struct field,
a variant field, a list element, `?`, a consuming match, or the result of a block. Moves are
bitwise; no code runs.

**O3. Use after move.** A variable that has been moved, on any path to a use, cannot be used
(E0501) until it is assigned again. A variable moved inside a loop and not reassigned before the
next iteration is E0508.

**O4. Borrows.** A plain parameter borrows its argument read-only for the duration of the call;
`for x in list` borrows each element; a borrowing match borrows parts of its value. A borrow
cannot be stored or returned: it lives exactly as long as the call, loop body or match arm.
*(0.4)* A `for` over a temporary list, the result of a call, a method call or a list literal
(`for w in line.split_whitespace()`), consumes it instead: nothing else can see the list, so the
loop variable owns each element and may move it. Elements not visited when the loop ends early
(`break`, `return`) are dropped.
Moving out of a borrow is E0502: a borrowed parameter, a borrowing loop variable or match
binding, or any list element (`xs[i]`); use `.clone()`, `pop()` or `remove(i)`.

**O5. Mutability.** A **mutable place** is a `var` variable, a `mut` or `own` parameter (including
`mut self`, `own self`), or a field or element of one. Assigning to anything else is E0503;
passing it as `mut` or calling a `mut self` method on it is E0504. A `mut` argument, and the receiver of a
`mut self` method, must be a place (E0504): `[1, 2].swap(0, 1)` is an error.

**O6. `mut` parameters.** The callee may read and change the caller's value but not move it out
(E0502); the value stays valid for the caller.

**O7. `own` parameters.** The caller's value is moved (or copied) into the callee, which owns it,
may change it, and drops it on return unless it moves it elsewhere.

**O8. Partial moves.** Fields may be moved out of an owned struct variable one by one
(`let to = m.to`). The struct cannot then be used as a whole (E0501) until the moved fields are
assigned again or the whole variable is reassigned; the remaining fields can still be used and are
dropped at the end of the scope. Moving out of a nested field (`m.a.b`) consumes `m.a`, whose
other fields are dropped at that point.

**O9. Exclusivity.** Within one call, a value passed `mut` must not be reachable through any other
argument (including the receiver), and a value moved into the call must not also be borrowed by
it (E0506). Two accesses conflict when they start from the same variable and one path is a prefix
of the other; different fields of a struct do not conflict (`f(mut p.a, p.b)` is valid); list
elements always conflict with each other. A Copy argument passed to a plain or `own` parameter is
copied when it is evaluated, so it never conflicts: in `f(mut p.a, p)` with a Copy `p`, the callee
sees the value `p` had before the call.

**O10. Frozen owners.** While a `for` loop iterates over a variable's list, and while a match
arm holds borrowing bindings into a variable, that variable cannot be moved, assigned or passed as
`mut` (E0507). One exception *(0.4)*: inside a match arm (or `if let`, `while let`), the variable
may be **assigned**, as in `Some(b) => if x.len() > b.len() { best = Some(x) }`. From the
assignment on, the arm's borrowing bindings are stale: using one is E0507. Staleness passes on
to the bindings of a match on a stale binding, and the assignment stays an error while a `for`
loop iterates over anything that borrows from the variable.

**O11. Consuming and borrowing matches.** A `match`, `if let` or `while let` consumes its value if
the value is a temporary, or if it is a whole owned variable and some arm moves a binding out of
it (the variable is moved by the match). Otherwise it borrows. The compiler decides this; there is
no syntax for it.

**O12. Contracts read only.** Contracts may not move values. An `ensures` clause may not refer to
an `own` parameter, which the function may have consumed (E0501).

---

## 9. Effects (Normative)

### 9.1 Effect names

An effect names a kind of access to the world outside the program. The effects:

| Effect | Covers | Built-ins that need it |
| --- | --- | --- |
| `console` | standard input, output and error | `print`, `println`, `eprint`, `eprintln`, `read_line` |
| `env` | command-line arguments, environment | `args` |
| `clock` | reading time | `clock_ns` |
| `process` | ending the process | `exit` |
| `random` | entropy | (none yet) |
| `fs.read` | reading files and directories | `read_file`, `file_exists`, `list_dir` *(0.4)* |
| `fs.write` | creating and changing files | `write_file`, `append_file`, `create_dir` *(0.4)* |
| `fs.delete` | deleting files | `delete_file` *(0.4)* |
| `fs` | all of `fs.read`, `fs.write`, `fs.delete` | |
| `net`, `net.connect`, `net.listen` | network | (none yet) |
| `model` | calls to AI models | (none yet; see §15.6) |

Names are hierarchical: `fs` covers `fs.read`, `fs.write` and `fs.delete`, but a child never
covers its parent or its siblings: `fs.read` does not grant `fs.delete`. Unknown names are E0602
(with a fix when a similar name exists); a name listed twice in one `uses` clause is E0303.

### 9.2 Checking

A function performs the effects of the built-ins and foreign functions it calls, and the declared
effects of the functions it calls or hands to C as callbacks (§13.2). Every effect it performs must be covered by its own `uses`
clause, otherwise E0601 (with a fix that adds the effect). A function without `uses` is
**pure**: it cannot affect or observe anything outside the program, and its result depends only on
its arguments.

### 9.3 Footprint and grants

A program's **footprint** is the set of effects of every built-in and foreign function reachable
from `main`. `sigra effects` prints it. `sigra run` grants `console` by default; other effects
must be granted with `--allow` (e.g. `--allow fs.read,clock`) or `--allow-all`, otherwise the
program is not started (E0603). Because effects are checked statically, granting costs nothing at
run time.

---

## 10. Contracts (Normative)

`requires c` states a condition on the arguments; `ensures c` states a condition on the result,
named `result`, and on the parameters after the call. A function may have several of each.

- Contract conditions are `Bool` expressions (E0407) and must be pure: calling a function with
  effects in a contract is E0601. They may not use `?` or `return`.
- `requires` conditions are checked, in order, when the function is entered. `ensures` conditions
  are checked on every return, after the result is computed and before local variables are
  dropped; a `mut` parameter is seen with its final value.
- A failed condition panics: `precondition failed in `f`: requires <condition>` or
  `postcondition failed in `f`: ensures <condition>`.

In 0.3 contracts are checked at run time. Static proof of contracts is planned (§15.4).

---

## 11. Built-in functions and methods (Normative)

### 11.1 Functions

| Function | Effect | Meaning |
| --- | --- | --- |
| `print(x)`, `println(x)` | console | write the display form of `x` to standard output (`println` adds a line break) |
| `eprint(x)`, `eprintln(x)` | console | the same, to standard error |
| `read_line() -> Option<String>` | console | the next line of standard input without its line break; `None` at end of input |
| `args() -> List<String>` | env | the program's arguments, without the program name |
| `clock_ns() -> Int` | clock | a monotonic clock in nanoseconds |
| `unix_time_ns() -> Int` | clock | the wall clock: nanoseconds since 1970-01-01T00:00:00Z *(0.4)* |
| `env_var(name) -> Option<String>` | env | an environment variable; `None` if it is not set or `name` cannot be one (empty, or with `=` or a NUL byte) *(0.4)* |
| `exit(code: Int) -> Never` | process | end the program with this exit status |
| `panic(message: String) -> Never` | none | stop the program (§12.3) |
| `assert(c: Bool)`, `assert(c, message)` | none | panic if `c` is `false` |

*(0.4)* Files. Paths are `String`s, relative to the working directory. A failure is an `Err` whose
text names the operation, the path and the operating system's reason
(`` cannot read `notes.txt`: No such file or directory ``); nothing panics. Contents are bytes:
what is written is read back unchanged.

| Function | Effect | Meaning |
| --- | --- | --- |
| `read_file(path) -> Result<String, String>` | fs.read | the whole file; reading a directory is an error |
| `file_exists(path) -> Bool` | fs.read | whether a file or directory exists at `path` |
| `list_dir(path) -> Result<List<String>, String>` | fs.read | the names in a directory, without `.` and `..`, sorted by bytes |
| `write_file(path, text) -> Result<(), String>` | fs.write | create or replace the file with `text` |
| `append_file(path, text) -> Result<(), String>` | fs.write | add `text` at the end of the file, creating it if needed |
| `create_dir(path) -> Result<(), String>` | fs.write | create one directory; an existing one is an error |
| `delete_file(path) -> Result<(), String>` | fs.delete | delete a file (not a directory) |

### 11.2 Int and Float

`Int`: `abs()` (panics for the smallest Int), `pow(e)` (panics on overflow or negative `e`),
`min(o)`, `max(o)`, `to_float()`, `clamp(lo, hi)` (panics if `lo > hi`) and `signum()` (-1, 0 or
1) *(0.4)*.

`Float`: `abs() sqrt() floor() ceil() round() trunc() sin() cos() tan() atan() exp() ln() log10()`,
`atan2(o)`, `pow(o)`, `min(o)`, `max(o)` (IEEE minNum/maxNum: a `NaN` operand is ignored),
`is_nan()`, `clamp(lo, hi)` (panics unless `lo <= hi`; a `NaN` stays `NaN`) *(0.4)*, `to_int()` (truncates toward zero; panics for `NaN` or values outside the `Int` range).
`round()` rounds halves away from zero.

*(0.4)* The sized integers have `min(o)`, `max(o)` and `pow(e)` (panics on overflow of the type or
a negative `e`, which is an `Int`); the signed ones also `abs()` (panics for the smallest value).
`Float32` has `abs() sqrt() floor() ceil() round() trunc() min(o) max(o) is_nan()`, computed in
single precision.

*(0.4)* Every number type converts to every other one with `to_int()`, `to_float()`,
`to_int8()`, `to_int16()`, `to_int32()`, `to_uint8()`, `to_uint16()`, `to_uint32()`,
`to_uint64()` and `to_float32()`, and with the `try_to_...()` form of each, which returns an
`Option` (§3.6). There is no method converting a type to itself.

*(0.4)* `Int` and the sized integers have `wrapping_add(o)`, `wrapping_sub(o)` and
`wrapping_mul(o)`: the exact result reduced modulo 2^bits into the type's range. They never panic;
`UInt8` 0 `.wrapping_sub(1)` is 255. They are for arithmetic that is meant to wrap (hashes,
checksums, random number generators) and for hot code where the program knows the result fits:
the overflow check is the one cost of `+`, `-` and `*`, and a checked operation can keep the
optimizer from restructuring a loop or a recursion. Where the compiler can prove the result fits
(`n - 1` after `n >= 2` is known), it leaves the check out by itself.

### 11.3 String

A `String` is a sequence of bytes. String literals are UTF-8; methods work on bytes, and
`to_upper`/`to_lower`/`trim` treat only ASCII specially.

`len()` (bytes), `is_empty()`, `byte(i) -> Int` (panics out of range), `slice(a, b) -> String`
(bytes `a` to `b`, panics if `0 <= a <= b <= len()` does not hold), `contains(s)`,
`starts_with(s)`, `ends_with(s)`, `find(s) -> Option<Int>`, `split(sep) -> List<String>` (an empty
separator splits into single bytes), `split_whitespace() -> List<String>` (the words: the runs
of bytes between ASCII spaces, tabs, line breaks, `\v` and `\f`, never an empty string) *(0.4)*,
`lines() -> List<String>` (splits on `\n`, drops a trailing `\r`, no final empty line), `trim()`,
`to_upper()`, `to_lower()`, `repeat(n)`, `replace(from, to)` (a copy in which every
non-overlapping `from`, left to right, is replaced by `to`; an empty `from` matches before each byte
and at the end) *(0.4)*,
`parse_int() -> Option<Int>` (an optional sign, then digits, with a single `_` allowed between
two digits; no spaces; `None` on overflow), `parse_float() -> Option<Float>` (an optional sign,
then digits with an optional `.` fraction and `e`/`E` exponent, such as `2.5`, `.5`, `1.` or
`1e-3`, or `inf`, `infinity` or `nan` in any letter case; no spaces, `_` or hexadecimal; the
result is the nearest Float, so magnitudes beyond the Float range give `inf` or `0.0`),
`push(s)` (`mut self`, appends; also `s += t`), `push_byte(b)` (`mut self`; 0..=255, panics
otherwise) *(0.4)*, `trim_start()` and `trim_end()` (`trim` on one side only), `char_at(i) -> String` (the byte at
`i` as a one-byte string; panics out of range), `index_of(s)` (the same as `find`),
`rfind(s) -> Option<Int>` (the last `s`; an empty `s` is found at `len()`), `count(s) -> Int`
(non-overlapping, left to right; panics for an empty `s`), `reversed()` (the bytes in reverse
order) and `compare(other) -> Int` (-1, 0 or 1 in byte order) *(0.4)*; these are written in Sigra
in the prelude.
Associated functions: `String.new()`, `String.from_byte(b)` (0..=255), `String.with_capacity(n)`
(room for `n` bytes before it grows) *(0.4)*. A `String` is its own builder: appending grows its
buffer geometrically, so building text with `push` and `+=` takes linear time.

### 11.4 List<T>

`len()`, `is_empty()`, `push(own x)`, `pop() -> Option<T>`, `insert(i, own x)` (panics unless
`0 <= i <= len()`), `remove(i) -> T` (panics out of range), `clear()`, `reverse()`, `swap(i, j)`,
`contains(x) -> Bool` (`T: Eq`), `index_of(x) -> Option<Int>` (`T: Eq`), `sum()` (`List<Int>` or
`List<Float>` only; `0` for an empty list; an `Int` sum panics on overflow like `+`) *(0.4)*, `sort()` (`T: Ord`;
stable: equal elements keep their order; floats ascend by `<`, so `0.0` and `-0.0` are equal, and
every `NaN` goes after all numbers), `min() -> Option<T>` and `max() -> Option<T>` (`T: Ord`; a copy
of the first smallest or largest element by the order `sort()` uses; `None` for an empty list)
*(0.4)*, `join(sep) -> String` (`List<String>` only),
`sort_by(before: fn(T, T) -> Bool)` (`mut self`; a stable sort in which `a` goes ahead of `b`
when `before(a, b)` is true; elements it does not order keep their order; §3.7) *(0.4)*,
`map(f: fn(T) -> U) -> List<U>` (a new list of `f(x)` for each element, in order) *(0.4)*,
`filter(keep: fn(T) -> Bool) -> List<T>` (a new list of copies of the elements for which `keep`
is true, in order) *(0.4)*; neither changes the list. `extend(own other)` (moves every element of
`other` to the end) *(0.4)*. Methods that change the list take
`mut self`. Associated functions: `List.new()`, `List.with_capacity(n)`, `List.filled(n, x)`
(`T: Clone`; `n` copies of `x`).

These list methods are written in Sigra in the prelude *(0.4)*: `any(test)` and `all(test)`
(`test: fn(T) -> Bool`; `all` is true for an empty list), `position(test) -> Option<Int>` (the
first index for which `test` is true), `truncate(n)` (`mut self`; keeps the first `n` elements;
panics if `n < 0`), `retain(test)` (`mut self`; keeps the elements for which `test` is true, in
order; `T: Clone`); with `T: Clone`, `first()` and `last() -> Option<T>` (copies), `slice(a, b) ->
List<T>` (copies of elements `a` to `b`, panics unless `0 <= a <= b <= len()`), `take(n)` and
`skip(n)` (clamped to the list, never panic), `find(test) -> Option<T>` and `reversed()`; with
`T: Eq`, `count(x) -> Int`, and with `T: Eq + Clone`, `dedup()` (`mut self`; removes consecutive
repeats); with `T: Ord + Clone`, `sorted()` (a copy in `sort()` order). A type that does not meet
a method's bound is E0409. The prelude can add methods this way to `List<T>`, `String`, `Int`, `Float`, `Set<T>` and
`Map<K, V>` only;
a second method with the same name as a built-in one is E0303.

### 11.5 Every type *(continued in 11.7 for maps and sets)*

`clone()` (`Clone`) makes a deep, independent copy. `to_string()` (`Show`) gives the display form.

### 11.6 Option and Result

`Option<T>`: `is_some()`, `is_none()`, `unwrap()` (panics on `None`), `expect(message)`,
`unwrap_or(own fallback)`, `ok_or(own error) -> Result<T, E>`.

`Result<T, E>`: `is_ok()`, `is_err()`, `unwrap()` (panics on `Err`, showing the error),
`expect(message)`, `unwrap_or(own fallback)`, `ok() -> Option<T>`, `err() -> Option<E>`.

### 11.7 Map<K, V> and Set<T> *(0.4)*

Maps and sets find keys by hashing and equality (`==`, §6.2), so any type can be a key; floats
follow `==`: `0.0` and `-0.0` are the same key, and a `NaN` key is never found again. Keys are
kept in **insertion order**: iteration order, display and `keys()` never depend on hashing.
Re-inserting an existing key keeps its place; removing a key and inserting it again moves it to
the end. Operations take amortised constant time.

`Map<K, V>`: `len()`, `is_empty()`, `contains(key) -> Bool`, `get(key) -> Option<V>` (a copy of
the value), `get_or(key, own default) -> V` (a copy of the value, or `default`),
`insert(own key, own value) -> Option<V>` (the replaced value; the map keeps its existing key),
`remove(key) -> Option<V>`, `clear()`, `keys() -> List<K>` and `values() -> List<V>` (copies, in
insertion order). Indexing and assignment through `m[key]` are described in §6.7. `Map.new()`
creates an empty map.

`Set<T>`: `len()`, `is_empty()`, `contains(x) -> Bool`, `insert(own x) -> Bool` (`true` if `x`
was not there), `remove(x) -> Bool` (`true` if it was), `clear()`, `to_list() -> List<T>` (copies,
in insertion order), and, for `T: Clone`, `union(other)`, `intersection(other)` and
`difference(other)` (new sets; the elements keep `self`'s order, then `other`'s for `union`) and
`is_subset(other) -> Bool` *(0.4)*. `Set.new()` creates an empty set.

Methods that change a map or set take `mut self`. A `for` loop does not iterate over a map or set
directly (E0412); iterate over `m.keys()` or `s.to_list()`. Two maps are equal when they have
the same keys with equal values, in any order; two sets when they have the same elements.

### 11.8 The standard module `std.time` *(0.4)*

`import std.time` gives durations, calendar dates and points in time, all in UTC. It is written in
Sigra (`stdlib/std/time.sg`); its types keep their fields private, so every value is valid.

- `Duration`: a length of time in nanoseconds, possibly negative. Made by `time.nanoseconds(n)`,
  `milliseconds`, `seconds`, `minutes`, `hours` and `days`. Methods: `as_nanoseconds()` ...
  `as_days()` (whole units, rounded toward zero), `as_seconds_float()`, `plus(d)`, `minus(d)`,
  `times(n)`, `is_zero()`, `is_negative()`, `is_longer_than(d)`, `is_shorter_than(d)`,
  `compare(d)` (-1, 0 or 1), and `text()` (`1h 30m`, `2.5s`, `-45s`, `0s`).
- `Date`: a day of the proleptic Gregorian calendar. `time.date(year, month, day)` and
  `time.parse_date("YYYY-MM-DD")` return `Result<Date, String>` and accept the years 1 to 9999.
  Methods: `year()`, `month()`, `day()`, `weekday() -> Weekday` (`Weekday.Monday` ...
  `Weekday.Sunday`), `day_of_year()`, `add_days(n)`, `days_until(other)`, `is_before(other)`,
  `is_after(other)`, `iso()`, `start()` (midnight) and `at(hour, minute, second)`. Also
  `time.is_leap_year(year)` and `time.days_in_month(year, month)`.
- `DateTime`: a point in time, in nanoseconds since 1970-01-01T00:00:00Z without leap seconds,
  covering the years 1678 to 2261 (beyond them, arithmetic overflows and stops the program).
  `time.now()` (`uses clock`), `time.from_unix_seconds(s)`, and
  `time.parse_datetime("YYYY-MM-DDTHH:MM:SS[.fraction]Z")`. Methods: `date()`, `hour()`,
  `minute()`, `second()`, `nanosecond()`, `unix_seconds()` (rounded down), `plus(d)`,
  `minus(d)`, `since(earlier) -> Duration`, `is_before`, `is_after` and `iso()`.
- `Instant`: a reading of the monotonic clock, `time.instant()` (`uses clock`), with
  `elapsed() -> Duration` (`uses clock`) and `since(earlier)`. Use it to measure time; the wall
  clock behind `now()` can be adjusted.

`==` compares durations, dates and times by value.

---

## 12. Run-time behaviour (Normative)

### 12.1 Evaluation order

Expressions are evaluated left to right: operands before the operation, the receiver before the
arguments, arguments in order, struct literal fields in the order written, list elements in order.
In an assignment the new value is evaluated first, then the target (including its index
expressions). Short-circuit operators evaluate their right operand only when needed.

### 12.2 Destruction

A value is dropped exactly once, when its owner goes out of scope, unless it was moved. Variables
are dropped at the end of their block in reverse order of declaration; temporaries at the end of
the statement that created them; the old value of an assigned place just before the new value is
stored. Leaving a block early (`return`, `break`, `continue`, `?`) drops everything the block owns.
Dropping a value drops its fields and elements and frees its memory.

### 12.3 Panics

A panic stops the program immediately: standard output is flushed, the message
`panic at FILE:LINE:COL: MESSAGE` is written to standard error, and the process exits with status
**101**. No destructors run. The location is the expression that failed. Panics are raised by:
integer overflow, division or remainder by zero, out-of-range shifts, list and string indexing out
of range, `unwrap`/`expect` on `None` or `Err`, `panic(..)`, failed `assert`s, failed contracts,
`Float.to_int()` out of range, and the argument checks of §11.

### 12.4 Text forms of values

The **display** form (`println(x)`, `f"{x}"`, `x.to_string()`):

- `Int` and the sized integers: decimal. `Bool`: `true`/`false`. `()`: `()`. `String`: its text,
  unquoted.
- `Float`: the shortest decimal that reads back as the same value; positional notation for
  decimal exponents from -4 to 15, otherwise scientific (`1e+16`, `2.5e-05`); integral values keep
  `.0` (`100.0`); `NaN`, `inf`, `-inf`; `-0.0`. `Float32` likewise, with the shortest decimal that
  reads back as the same `Float32` (`0.1`, not `0.10000000149011612`).
- `List`: `[a, b, c]`, with elements in debug form.
- `Map`: `{k: v, ...}` and `Set`: `{x, ...}`, in insertion order, keys and values in debug form
  (`{"fox": 1}`); an empty map or set is `{}`. *(0.4)*
- Struct: `Name { field: value, ... }`; enum: `Type.Variant(values)` or `Type.Variant`; `Option`
  and `Result` variants print without the type (`Some(3)`, `None`, `Err("x")`). Fields and payloads
  use the debug form.

The **debug** form (`f"{x:?}"`, and nested values) is the same except that strings are quoted and
escaped (`"a\nb"`). `f"{x:.N}"` prints a `Float` (or `Float32`) with exactly N decimals: the exact value of the
Float rounded to the nearest such decimal, ties to even (`f"{2.5:.0}"` is `2`; `f"{2.675:.2}"` is
`2.67`, because the Float nearest to 2.675 is slightly below it). `NaN` and the infinities print
as in the display form.

### 12.5 Program exit

| Status | When |
| --- | --- |
| 0 | `main` returned normally or returned `Ok(())` |
| 1 | `main` returned `Err(e)`; `error: <display of e>` is written to standard error |
| n | `exit(n)` |
| 101 | a panic |
| 102 | out of memory |

Standard output is buffered and flushed at exit, before a panic message, before writing to
standard error, and before reading standard input.

---

## 13. Foreign functions: Sigra Bridge (Normative)

```sigra
extern "C" {
    fn c_clamp(x: Int, lo: Int, hi: Int) -> Int
    fn c_log_value(x: Int) uses console
}
```

An `extern "C"` block declares functions implemented in another language and called through the C
ABI. Only `"C"` is supported (E0201). Foreign functions are not generic. Their parameters and
results are limited to the shapes below; anything else is E0401.

| Sigra | C |
| --- | --- |
| `Int`, `Int8`, `Int16`, `Int32` | `int64_t`, `int8_t`, `int16_t`, `int32_t` |
| `UInt8`, `UInt16`, `UInt32`, `UInt64` | `uint8_t`, `uint16_t`, `uint32_t`, `uint64_t` |
| `Float`, `Float32` | `double`, `float` |
| `Bool` | `bool` |
| parameter `s: String` *(0.4)* | `const char *s`: a NUL-terminated copy, valid only during the call; a string containing a NUL byte panics |
| parameter `xs: List<T>`, `T` a number type *(0.4)* | two parameters: `const T *data, int64_t len` |
| parameter `mut xs: List<T>` *(0.4)* | `T *data, int64_t len`: the foreign code may change the elements, not their number |
| result `String` *(0.4)* | `const char *`, copied into a new `String`; the foreign memory is not freed; a null pointer panics |
| result `Option<String>` *(0.4)* | `const char *`; a null pointer is `None` |
| parameter or result `s: S`, `S` a C struct *(0.4)* | `S s`, by value |
| parameter `mut s: S` *(0.4)* | `S *s`: the foreign code may change the fields |
| parameter `mut x: N`, `N` a number, `Bool`, `Ptr<T>` or a function pointer *(0.4)* | `N *x`: an out-parameter, the address of the variable |
| parameter or result `p: Ptr<T>` *(0.4)* | `T *p` (§13.1) |
| parameter or result `f: extern "C" fn(A) -> R` *(0.4)* | `R (*f)(A)`: a function pointer (§13.2) |
| parameter or result `Option<extern "C" fn(A) -> R>` *(0.4)* | `R (*f)(A)` that may be null: `None` is `NULL` |

Numbers and `Bool` are passed by value, and a function may return nothing. Strings and lists are
borrowed for the call: the foreign code must not keep the pointers. A result string that the
foreign code allocated for the caller to free cannot be declared yet (it needs the raw pointers of
§15.3).

*(0.4)* A `struct` declared inside an `extern "C"` block is a **C struct**: its fields keep the
order written and C's layout (each field at the next offset aligned for its type, the size
rounded up to the largest alignment), so the C declaration with the same fields in the same order
describes the same bytes. Its fields are numbers, `Bool`, raw pointers (§13.1), C function
pointers (§13.2) or other C structs (E0401), it is not
generic (E0401) and it does not contain itself (E0401). Otherwise it is an ordinary struct: it is
built with a struct literal, has methods, compares with `==` and prints as usual. By value, C
structs cross the ABI exactly as the platform's C compiler passes them; on x86-64 Linux (System
V) a struct of up to 16 bytes travels in one or two registers, chosen per eightbyte (SSE for an
eightbyte holding only floats, a general register otherwise), and a larger one in memory. The
test suite compares Sigra's foreign declarations with clang's for hundreds of random structs and
round-trips values through C.

### 13.1 Raw pointers and `unsafe` *(0.4)*

`Ptr<T>` is a raw C pointer. `T` is C data: a number, `Bool`, a C struct, another `Ptr`, or an
**opaque C type**, declared in an `extern "C"` block as `struct Name` without fields; an opaque type
is known only by name and can only be used behind a `Ptr` (E0401). A pointer is a Copy value that
can be stored, passed and returned anywhere; `Ptr.null()`, `p.is_null()`, `p.offset(n)` (`n`
elements further; not for opaque types) and `==` (comparing addresses) are safe. It prints as
`Ptr(0x...)` or `Ptr(null)`.

The compiler cannot know whether a pointer is valid, so these operations must be written inside an
`unsafe` block (E0610 otherwise): `p.read()`, `p.write(v)`, `p.read_at(i)`, `p.write_at(i, v)`,
`p.read_string()` (the NUL-terminated bytes at a `Ptr<Int8>` or `Ptr<UInt8>`, copied into a new
`String`), and any call of a foreign function that takes a `Ptr` (by value or `mut`). Reading or
writing an opaque type is E0401.

```sigra
extern "C" {
    struct File
    fn fopen(path: String, mode: String) -> Ptr<File> uses fs.read
    fn fgetc(f: Ptr<File>) -> Int32 uses fs.read
}

fn first_byte(path: String) -> Int32 uses fs.read {
    let f = fopen(path, "r")
    if f.is_null() {
        return -1
    }
    unsafe uses fs.read {
        fgetc(f)
    }
}
```

`unsafe [uses e1, e2, ...] { ... }` is an expression whose value is its block's. **An unsafe block
states its effects**: the effects of the calls inside it must be covered by its own `uses` list
(E0601, with a fix that adds them to the block), and the effects it states count as the enclosing
function's (E0601 if the function's signature does not cover them). A block with no `uses` list
states that it performs no effect. An `unsafe` block that contains no unsafe operation is warning
W0610. `sigra gate` fails a change that adds `unsafe` code unless it is approved (`--allow-unsafe`).

*(0.4)* `sigra bind HEADER.h` writes these declarations from a C header: clang reads the header,
so includes, macros and typedefs resolve as in C. Functions, the structs they use and enum
constants are translated; a pointer to numbers followed by an integer becomes a `List`, a function pointer an `extern "C" fn(...)` (an
`Option` of one when returned, since C may return null), a pointer
to a struct a `mut` parameter, a non-`const` pointer to one number or pointer a `mut`
out-parameter, a returned `char *` an `Option<String>`, other pointers (including `void *`, as
`Ptr<UInt8>`) a `Ptr`, and a struct the header does not define, or that Sigra cannot lay out, an
opaque type. What has no Bridge shape yet (unions and arrays by value, variadic
functions) is listed with the reason. A header does not say what a function does, so the generated declarations
state no effects; adding `uses` clauses is the reader's job (§9).

### 13.2 Callbacks *(0.4)*

`extern "C" fn(A, B) -> R` is the type of a C function pointer. It takes and returns C data:
numbers, `Bool`, raw pointers, C function pointers and C structs by value (E0401 for anything
else; a function pointer without `-> R` returns nothing). Like a `Ptr`, it is a Copy value that can
be stored, passed and returned anywhere, compared with `==` (same address), and printed as
`fn(0x...)` or `fn(null)`.

**Handing a function to C.** A function named where an `extern "C" fn(...)` is expected (an
argument, a field, an annotated `let`, a list element) becomes a callback that C can call, exactly
as it would call a C function with the same prototype; C structs cross as described in §13. Its
parameter types and result must be the pointer's, in the same order (E0401). It must be a plain
function, not a method, a generic function or a built-in, and its parameters must be plain: C
passes every argument by value, so `mut` and `own` parameters cannot be filled (E0417). A function
declared in an `extern "C"` block can be handed over the same way. Elsewhere a function named
without a call is a Sigra function value (§3.7).

```sigra
extern "C" {
    fn qsort(base: Ptr<Int32>, count: UInt64, size: UInt64, compare: extern "C" fn(Ptr<Int32>, Ptr<Int32>) -> Int32)
    fn atexit(f: extern "C" fn()) -> Int32
    fn malloc(size: UInt64) -> Ptr<Int32>
    fn free(p: Ptr<Int32>)
}

fn descending(a: Ptr<Int32>, b: Ptr<Int32>) -> Int32 {
    let x = unsafe { a.read() }
    let y = unsafe { b.read() }
    if x > y { -1 } else if x < y { 1 } else { 0 }
}

fn goodbye() uses console {
    println("goodbye")
}

fn main() uses console {
    atexit(goodbye)    // `main` declares `console`: C may call goodbye at any time from here on
    let xs = malloc(12)
    let sorted = unsafe {
        xs.write_at(0, 2)
        xs.write_at(1, 9)
        xs.write_at(2, 4)
        qsort(xs, 3, 4, descending)    // it takes a `Ptr`, so it is called inside `unsafe`
        let out = [xs.read_at(0), xs.read_at(1), xs.read_at(2)]
        free(xs)
        out
    }
    println(sorted)    // [9, 4, 2]; then "goodbye" when the program exits
}
```

**Effects.** A callback's effects count where it is handed over, as if it were called there: the
foreign code may call it at once (`qsort`) or keep it and call it later (`atexit`, `signal`). So
the function that hands over a printing callback declares `uses console` (E0601), and inside an
`unsafe` block the block states it. The call graph, `sigra effects`, `sigra deadcode` and W0801
count a function handed over as called at that point. A foreign function that keeps a callback
and calls it during a later call must also state that callback's effects in its own declaration:
the declaration is the trust boundary, as everywhere in the Bridge.

**Calling a function pointer** is an `unsafe` operation (E0610): the compiler cannot see the code
behind it, so the enclosing block's `uses` list states its effects. Its arguments are passed by
value (`mut` is E0505). A function pointer held in a field is called as `(value.field)(...)`. A
pointer that came from C memory can be null: `f.is_null()` tests it, and a call through a null
pointer stops the program with a panic instead of crashing.

`Option<extern "C" fn(...)>` is a function pointer that may be null: passed to a foreign function,
`None` is `NULL`; returned by one, `NULL` is `None`. A panic inside a callback stops the program as
anywhere else (§12.3): nothing unwinds through the C frames.

Calls to foreign functions are type-checked and effect-checked like any call. A declaration is a
**trust boundary**: the compiler cannot check the foreign code, so a declaration must state the
foreign function's effects truthfully. Every foreign function reachable from `main` is listed by
`sigra effects` as trusted code. Object files and libraries are linked with `sigra build --link`.

---

## 14. Diagnostics (Normative)

Every diagnostic has a stable code, a primary source span, and optionally labelled secondary
spans, notes, a help line and a **machine-applicable fix** (a span and its replacement text).
Codes are never reused or renumbered. `sigra explain CODE` prints the explanation;
`sigra check --json` prints diagnostics as JSON objects with the fields `severity`, `code`,
`title`, `message`, `span`, `label`, `related`, `notes`, `help` and `fix`; `sigra fix` applies the
fixes. A lexical error suppresses further syntax errors on the same line, unless it has a fix: the
compiler then reads the line as the fix would leave it, so the line's other errors are reported in
the same check. The compiler reports every independent error it finds, and never crashes on
invalid input.

Code written from the habits of other languages gets a fix where the Sigra form is certain
*(0.4)*: `;` at the end of a statement (removed), `::` in a path (`.`), text in single quotes
(double quotes), `let mut` (`var`), `&T` in a type (`T`) and `&mut T` on a parameter
(`mut name: T`), `&x` as an argument (`x`), `.iter()` and its kin on a list (removed),
`.chars()` (`.split("")`), `.length()`, `.size()`, `.count()` (`.len()`), `.append(x)` and
`.add(x)` (`.push(x)`), a plain string such as `"{x}"` (an f-string, W0108), and a value used
after it was moved, where the move is the bare name (`.clone()` at the move). A `for` loop over
several names, `for (k, v) in m`, is an error whose help shows the Sigra loop. Also fixed: Rust's
collection names in types (`Vec`, `HashMap`, `HashSet` and kin → `List`, `Map`, `Set`), `ref` and
`mut` before a name in a pattern (removed), `println("x = {}", x)` and Python's `print("x", x)`
(one f-string), and moving a borrowed parameter of a type parameter without `Clone` into a
place that keeps it (the parameter is taken `own`). A closure (`|a, b| ...`) is E0202 with a help:
Sigra 0.4 has none. Operators from other languages are E0201 with a fix: `and`, `or` and `not` (`&&`, `||`,
`!`), `x in xs` and `x not in xs` (`xs.contains(x)`, `!xs.contains(x)`), `a ** b` (`a.pow(b)`),
`elif` (`else if`), `i++` and `i--` as a statement (`i += 1`, `i -= 1`), and `c ? a : b` on one
line after `= `, `return ` or `(` (`if c { a } else { b }`); the compiler reads the code as the
fix writes it and goes on checking. A `;` with another statement after it on the same line
becomes a line break. Python's `//` cannot be recognised, because it starts a comment. A range pattern `a..=b` or `a..b`
in a `match` on a plain name is E0201 with a fix to a guard (`_ if n >= a && n <= b`).
`Ok(x)` and `Err(_)` arms on an `Option`, and `Some(x)` and `None` arms on a `Result`, are E0413
with a fix to the other pair. A pattern of the wrong type still binds its names. An unknown name of
one or two letters gets a "did you mean" help but no fix. A similar method name is never a fix when the
written name has a word the suggestion lacks that changes what the call does (`front`, `back`,
`left`, `right`, `start`, `end`, `first`, `last`, `desc`, `index`, `by`, `key` and the like):
`pop_front` is not `pop` and `sort_desc` is not `sort`. `push_front(x)` and `unshift(x)` on a
list become `insert(0, x)`; `trim_left` / `lstrip` become `trim_start`, `trim_right` / `rstrip`
become `trim_end`, and `substring` becomes `slice`.

| Code | Title |
| --- | --- |
| E0101 | unexpected character |
| E0102 | unterminated string literal |
| E0103 | invalid escape sequence |
| E0104 | invalid number literal |
| E0105 | unterminated block comment |
| E0106 | invalid format string |
| E0107 | invalid character literal |
| E0201 | unexpected token |
| E0202 | expected expression |
| E0203 | expected type |
| E0204 | expected item |
| E0205 | invalid assignment target |
| E0206 | invalid name |
| E0207 | reserved word |
| E0301 | unknown name |
| E0302 | unknown type |
| E0303 | duplicate definition |
| E0304 | unknown field |
| E0305 | unknown method |
| E0306 | unknown variant |
| E0307 | private item |
| E0308 | module not found |
| E0309 | import cycle |
| E0310 | wrong number of type arguments |
| E0311 | missing field |
| E0312 | invalid entry point |
| E0313 | self outside a method |
| E0314 | not a value |
| E0401 | mismatched types |
| E0402 | wrong number of arguments |
| E0403 | invalid operand types |
| E0404 | type annotation needed |
| E0405 | not callable |
| E0406 | invalid use of `?` |
| E0407 | condition is not a Bool |
| E0408 | non-exhaustive match |
| E0409 | unsatisfied bound |
| E0410 | missing value |
| E0411 | break or continue outside a loop |
| E0412 | invalid index or iteration |
| E0413 | invalid pattern |
| E0414 | invalid format specification |
| E0415 | number out of range for its type |
| E0416 | invalid constant |
| E0417 | invalid callback |
| E0501 | use of moved value |
| E0502 | cannot move out of a borrowed value |
| E0503 | cannot assign to an immutable value |
| E0504 | cannot mutably borrow an immutable value |
| E0505 | missing or unexpected `mut` at the call site |
| E0506 | conflicting access in one call |
| E0507 | value is borrowed |
| E0508 | value moved in a loop |
| E0601 | undeclared effect |
| E0602 | unknown effect |
| E0603 | effect not granted |
| E0610 | unsafe operation outside an `unsafe` block |
| E0701 | program too large |
| E0702 | backend failure |
| W0108 | a plain string with `{name}` in it, printed as it is: an f-string was probably meant (warning) *(0.4)* |
| W0610 | unnecessary `unsafe` block (warning) |
| W0801 | unused function (warning) |

---

## 15. Planned features (non-normative)

These sections record design direction so that today's rules do not block tomorrow's features.
They are not implemented in 0.3 and may change.

### 15.1 Numeric types

The sized integer and float types are part of the language since 0.4 (§3.6). Still planned: a
`Decimal` type for money, ranges over sized integers, and `checked_add`-style methods that return
an `Option`.

### 15.2 First-class references and regions

`ref T` values that can be stored in structs and returned, with lifetimes inferred inside a
function and declared only at API boundaries; and `region r { ... }` blocks whose allocations are
freed together. Both extend §8 without changing existing programs. Regions ship together with the
benchmark that justifies them.

### 15.3 Unsafe code and the full C ABI

Raw pointers, `unsafe` blocks that state their effects, C-layout structs, strings and callbacks
across the C ABI are part of the language since 0.4 (§13). Still planned: exporting Sigra
functions to C, C++ and Rust under their own names, and declaring a foreign result that the
caller must free.

### 15.4 Verification

Static checking of contracts where provable, `test` blocks with `sigra test`, property-based
testing, and struct invariants.

### 15.5 Concurrency

Structured concurrency (`scope { spawn ... }`): tasks receive owned values or read-only borrows
that outlive the scope, so the ownership rules exclude data races without locks. Shared mutable
state requires explicit synchronisation types.

### 15.6 Agents, tools, judgments and replay

An **agent** is a set of functions, a grant of effects and a resource budget, built from existing
rules rather than special cases:

```sigra
agent BusinessOperator {
    uses customers.read, orders.read, orders.update, notifications.send
    budget { max_calls: 50, timeout_ms: 30000 }
    fn process(order_id: Int) -> Result<(), String> { ... }
}
```

A **typed judgment** asks a decision model a question whose answer is a type the compiler knows:
a closed enum (a choice), an ordered enum (a score) or a probability. The call has the `model`
effect, so it is visible in the footprint, granted by the host and recorded for replay. The
decision is ordinary deterministic Sigra code acting on the judgment ("models make judgments, code
makes decisions"):

```sigra
enum Department { Billing, Technical, Fraud, Other }
let route: Judged<Department> = judge(message) uses model
if route.probability > 0.9 { send_to(route.value) } else { ask_human() }
```

**Replay** follows from §9: everything outside an effect is deterministic, so recording the
results of effect calls (tool calls, model answers, clock readings) and feeding them back
reproduces a run exactly.

### 15.7 Units and frames

Physical quantities as types (`Quantity<Meters>`, `Angle<Radians>`) and coordinate frames as type
parameters (`Position<World>`), so unit and frame errors are compile errors (Sigra Robotics).

### 15.8 Backends

WebAssembly through the same Sigra IR, an IR interpreter for replay and testing, and debug
information.

---

## Appendix A: Grammar

EBNF. `{ x }` is zero or more, `[ x ]` is optional. `NL` is a statement-ending line break
(§1.2); *sep* is `,` or `NL`. Lexical rules are in §1.

```ebnf
module      = { NL } { item { NL } } ;
item        = [ "pub" ] ( fn_decl | struct_decl | enum_decl | impl_decl | import | const_decl | extern_block )
            | test_decl ;
test_decl   = "test" string [ "uses" effect { "," effect } ] [ "panics" string ] { NL } block ;

import      = "import" ident { "." ident } [ "as" ident ] NL ;
const_decl  = "const" ident [ ":" type ] "=" expr NL ;
extern_block= "extern" string "{" { NL } { [ "pub" ] fn_sig NL { NL } } "}" ;

fn_decl     = fn_sig { NL } block ;
fn_sig      = "fn" ident [ generics ] "(" [ param { "," param } [ "," ] ] ")"
              [ "->" type ] [ "uses" effect { "," effect } ]
              { ( "requires" | "ensures" ) expr_nostruct } ;
param       = [ "mut" | "own" ] ( "self" | ident ":" type ) ;
generics    = "<" type_ident [ ":" ident { "+" ident } ] { "," type_ident [ ":" ident { "+" ident } ] } ">" ;
effect      = ident { "." ident } ;

struct_decl = "struct" type_ident [ generics ] "{" { sep } { [ "pub" ] ident ":" type { sep } } "}" ;
enum_decl   = "enum" type_ident [ generics ] "{" { sep } { type_ident [ "(" type { "," type } ")" ] { sep } } "}" ;
impl_decl   = "impl" [ generics ] type "{" { NL } { [ "pub" ] fn_decl { NL } } "}" ;

type        = "(" ")" | "Self" | ident { "." ident } [ "<" type { "," type } ">" ]
            | "extern" string "fn" "(" [ type { "," type } [ "," ] ] ")" [ "->" type ] ;

block       = "{" { NL } { stmt ( NL | &"}" ) { NL } } "}" ;
stmt        = ( "let" | "var" ) ident [ ":" type ] "=" expr
            | place ( "=" | "+=" | "-=" | "*=" | "/=" | "%=" ) expr
            | "return" [ expr ] | "break" | "continue"
            | "while" expr_nostruct block
            | "while" "let" pattern "=" expr_nostruct block
            | "for" ident "in" expr_nostruct [ ( ".." | "..=" ) expr_nostruct ] block
            | expr ;

expr        = binary ;              (* precedence: §6.1 *)
binary      = unary { binop unary } ;
unary       = ( "-" | "!" ) unary | postfix ;
postfix     = primary { "." ident [ call_args ] | call_args | "[" expr "]" | "?" } ;
call_args   = "(" [ [ "mut" ] expr { "," [ "mut" ] expr } [ "," ] ] ")" ;
primary     = int | float | string | fstring | "true" | "false" | "(" ")" | "(" expr ")"
            | "[" [ expr { "," expr } [ "," ] ] "]"
            | ident | "self" | "Self" | struct_lit
            | if_expr | match_expr | block | unsafe_expr ;
unsafe_expr = "unsafe" [ "uses" effect { "," effect } ] block ;
struct_lit  = path "{" { sep } { ident [ ":" expr ] { sep } } "}" ;   (* not in expr_nostruct *)
path        = ( ident | "Self" ) { "." ident } ;                       (* last segment upper-case *)
if_expr     = "if" ( expr_nostruct | "let" pattern "=" expr_nostruct ) block
              [ { NL } "else" ( if_expr | block ) ] ;
match_expr  = "match" expr_nostruct "{" { sep } { pattern [ "if" expr ] "=>" ( block | stmt ) { sep } } "}" ;

pattern     = "_" | ident | [ "-" ] int | string | "true" | "false"
            | path [ "(" [ pattern { "," pattern } ] ")" ] ;
```

## Appendix B: Changes from the 0.2 preview

The Python preview in `preview/` keeps running its own language (Sigra Code 0.2). The compiled
language differs on purpose:

| 0.2 preview | 0.3 language |
| --- | --- |
| Eldorian keywords (`fora`, `toma`, `dela`, `se`, `o`, `norae`, `es`, `sava`) | familiar keywords (`fn`, parameters, `return`, `if`, `else`, `for`, `let`, `println`) |
| indentation blocks | braces |
| dynamic types, Python truthiness | static types, `Bool` conditions only |
| Python big integers capped at 256 bits | 64-bit `Int` with overflow panics |
| `=` compares, `es` assigns | `==` compares, `=` assigns |
| programs of at most 300 lines | no size limits beyond nesting depth (E0701) |
| `letra(x)`, `lorga(x)` | `x.to_string()`, `x.len()` |
| interpreted by Python | compiled to native code through Sigra IR and LLVM |
