// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! The error index: every diagnostic code, its title and a long explanation.
//!
//! Codes are permanent: a code is never reused or renumbered. `sigra explain E0501` prints the
//! explanation; `sigra check --json` includes the title.
//!
//! Ranges: E01xx lexical, E02xx syntax, E03xx names and items, E04xx types, E05xx ownership and
//! borrowing, E06xx effects, E07xx program structure and limits.

pub struct Code {
    pub code: &'static str,
    pub title: &'static str,
    pub explanation: &'static str,
}

pub const CODES: &[Code] = &[
    Code { code: "E0101", title: "unexpected character", explanation: "The source contains a character that cannot start any token, for example `$` or `#`.\n\nIdentifiers use ASCII letters, digits and `_`. Text in any language belongs inside string literals:\n\n    let city = \"Zürich\"     // fine: non-ASCII text inside a string" },
    Code { code: "E0102", title: "unterminated string literal", explanation: "A string literal starts with `\"` but the line ends before the closing `\"`.\n\nString literals cannot span lines. Use `\\n` for a line break:\n\n    let two_lines = \"first\\nsecond\"" },
    Code { code: "E0103", title: "invalid escape sequence", explanation: "Inside a string, `\\` starts an escape. The valid escapes are `\\n`, `\\r`, `\\t`, `\\0`, `\\\\`, `\\\"`, `\\'` and `\\u{...}` with 1 to 6 hexadecimal digits naming a Unicode scalar value." },
    Code { code: "E0104", title: "invalid number literal", explanation: "A number literal is malformed or does not fit its type.\n\n`Int` is a 64-bit signed integer: literals must be at most 9223372036854775807 (or -9223372036854775808 with a leading minus). Digits may be grouped with `_` (`1_000_000`); hexadecimal (`0xFF`), octal (`0o17`) and binary (`0b1010`) forms are allowed. Float literals need digits on both sides of the point (`1.0`, not `1.`)." },
    Code { code: "E0105", title: "unterminated block comment", explanation: "A `/*` comment is never closed. Block comments nest, so every `/*` needs its own `*/`." },
    Code { code: "E0106", title: "invalid format string", explanation: "An f-string has an unbalanced brace or an unsupported format specification.\n\n    f\"total: {x}\"        // Display formatting\n    f\"name: {name:?}\"    // Debug formatting: strings are quoted\n    f\"risk: {r:.2}\"      // a Float with 2 decimals\n    f\"{{literal}}\"        // doubled braces print one brace" },
    Code { code: "E0201", title: "unexpected token", explanation: "The parser expected one kind of token and found another. The message says what was expected.\n\nStatements end at the end of a line; a line that ends with an operator or a comma continues on the next line, and so does a line that starts with `.` (a method chain)." },
    Code { code: "E0202", title: "expected expression", explanation: "A value was expected here, for example after `=`, after `return` in a function that returns a value, or as an argument." },
    Code { code: "E0203", title: "expected type", explanation: "A type was expected, for example after `:` in a parameter or `->` in a function signature. Types are capitalised: `Int`, `Float`, `Bool`, `String`, `List<Int>`, or a struct or enum name." },
    Code { code: "E0204", title: "expected item", explanation: "At the top level of a file only items are allowed: `fn`, `struct`, `enum`, `impl`, `import` and `const`, optionally preceded by `pub`. Statements belong inside functions." },
    Code { code: "E0205", title: "invalid assignment target", explanation: "Only places can be assigned: a variable, a field (`p.x`) or a list element (`xs[i]`).\n\n    x = 3          // fine\n    p.x += 1       // fine\n    f() = 3        // error: a call result is not a place" },
    Code { code: "E0206", title: "invalid name", explanation: "Type, struct, enum and variant names start with an upper-case letter (`Point`, `Circle`). Names of variables, functions, fields and modules must not be keywords." },
    Code { code: "E0207", title: "reserved word", explanation: "This word is reserved for a planned feature of Sigra and cannot be used as a name: agent, async, await, defer, dyn, loop, move, ref, region, scope, spawn, static, super, trait, type, unsafe, where, yield." },
    Code { code: "E0301", title: "unknown name", explanation: "The name is not a variable, constant or function in scope.\n\nVariables are visible from their `let`/`var` to the end of the enclosing block. Functions and constants are visible in the whole file, and from other files when they are `pub` and the file is imported." },
    Code { code: "E0302", title: "unknown type", explanation: "The type name is not defined. Built-in types are `Int`, `Float`, `Bool`, `String`, `List<T>`, `Option<T>` and `Result<T, E>`. User types come from `struct` and `enum` items in this file or in imported files." },
    Code { code: "E0303", title: "duplicate definition", explanation: "Two items, fields, variants, parameters or methods in the same scope have the same name. Rename one of them." },
    Code { code: "E0304", title: "unknown field", explanation: "The struct has no field with this name, or a field is given twice in a struct literal." },
    Code { code: "E0305", title: "unknown method", explanation: "The type has no method with this name. Methods are declared in `impl` blocks; built-in types have the methods listed in the specification (`spec/SPEC.md`, chapter 11)." },
    Code { code: "E0306", title: "unknown variant", explanation: "The enum has no variant with this name. In patterns, a bare variant name such as `Circle` refers to a variant of the matched enum (`Shape.Circle` names it explicitly), and `Some`, `None`, `Ok` and `Err` always refer to `Option` and `Result`." },
    Code { code: "E0307", title: "private item", explanation: "The item, method or field is not `pub`, so it is only usable in the file that defines it. Add `pub` to its declaration to export it." },
    Code { code: "E0308", title: "module not found", explanation: "`import name` loads `name.sg` from the same directory as the importing file (`import a.b` loads `a/b.sg`). The file does not exist or cannot be read." },
    Code { code: "E0309", title: "import cycle", explanation: "Modules import each other in a cycle. Move the shared items into a third module that both import." },
    Code { code: "E0310", title: "wrong number of type arguments", explanation: "A generic type was given the wrong number of type arguments, for example `List<Int, Int>` or `Option` without its argument." },
    Code { code: "E0311", title: "missing field", explanation: "A struct literal must give every field exactly once.\n\n    struct Point { x: Int, y: Int }\n    let p = Point { x: 1 }          // error: `y` is missing\n    let p = Point { x: 1, y: 2 }    // fine" },
    Code { code: "E0312", title: "invalid entry point", explanation: "A program needs `fn main()`. It takes no parameters and returns nothing or `Result<(), E>`; when it returns `Err(e)` the program prints `e` and exits with status 1. It may declare effects: `fn main() uses console`.\n\nA file whose module contains `test` items needs no `main`: it is a test suite, which `sigra test` runs but `sigra build` and `sigra run` cannot." },
    Code { code: "E0313", title: "self outside a method", explanation: "`self` is only available inside a method, that is a function in an `impl` block whose first parameter is `self`, `mut self` or `own self`. `Self` is only available inside an `impl` block." },
    Code { code: "E0314", title: "not a value", explanation: "This name refers to a type, module or function, not to a value. Functions are not values in Sigra 0.3: call them with `f(...)`." },
    Code { code: "E0401", title: "mismatched types", explanation: "An expression has a different type from the one required. Sigra never converts between types implicitly.\n\n    let x: Float = 1          // error: 1 is an Int\n    let x: Float = 1.0        // fine\n    let y = n.to_float()      // explicit conversion" },
    Code { code: "E0402", title: "wrong number of arguments", explanation: "A function, method or variant was called with the wrong number of arguments." },
    Code { code: "E0403", title: "invalid operand types", explanation: "The operator does not apply to these types. Arithmetic needs two numbers of the same type (two `Int`s, two `Float`s, two `UInt8`s, ...); bitwise operators need two integers of the same type; `+` also joins two `String`s; `&&`, `||` and `!` need `Bool`; ordering (`<`, `<=`, `>`, `>=`) needs numbers, `String` or `Bool`. Unsigned types have no unary `-`, and `Float32` has no bitwise operators.\n\nThere is no implicit conversion: write `n.to_float() * x`, `small.to_int() + n` or `f\"{n} items\"`. A number literal takes the type of the other operand, so `x + 1` works for every number type." },
    Code { code: "E0404", title: "type annotation needed", explanation: "The compiler could not work out a type here, usually an empty list `[]` or `None` whose element type is never constrained, or a method called on a value whose type is still unknown. Add an annotation:\n\n    var xs: List<Int> = []" },
    Code { code: "E0405", title: "not callable", explanation: "Only functions, methods and enum variants with payloads can be called." },
    Code { code: "E0406", title: "invalid use of `?`", explanation: "`expr?` works on `Result` and `Option`. On `Err(e)` (or `None`) it returns early from the enclosing function, so the function must return a `Result` with the same error type (or an `Option`)." },
    Code { code: "E0407", title: "condition is not a Bool", explanation: "Conditions of `if` and `while` must be `Bool`. Sigra has no truthiness: write `n != 0` or `!xs.is_empty()`." },
    Code { code: "E0408", title: "non-exhaustive match", explanation: "A `match` must handle every possible value. Add the missing patterns, or a final `_ => ...` arm. Arms with a guard (`if ...`) never count as covering a case." },
    Code { code: "E0409", title: "unsatisfied bound", explanation: "A generic function requires a capability of its type argument that the type does not have. `Copy`: values are copied bitwise (no `String`, `List` or types containing them). `Eq`: `==` works. `Ord`: `<` works (the number types, `String`, `Bool`). `Clone` and `Show` hold for every type in 0.3.\n\nInside a generic function, declare what you need: `fn largest<T: Ord + Copy>(xs: List<T>) -> T`." },
    Code { code: "E0410", title: "missing value", explanation: "This block must produce a value, but it can end without one. A function with a return type must return on every path; the last expression of its body is returned automatically.\n\n    fn sign(x: Int) -> Int {\n        if x < 0 { return -1 }\n        if x > 0 { 1 } else { 0 }    // last expression: the value\n    }" },
    Code { code: "E0411", title: "break or continue outside a loop", explanation: "`break` and `continue` are only valid inside `while` and `for` loops." },
    Code { code: "E0412", title: "invalid index or iteration", explanation: "Lists are indexed with an `Int` (`xs[i]`) and maps with a key (`m[key]`); `for` iterates over a list or a range (`for i in 0..n`). For strings use methods such as `s.byte(i)`, `s.slice(a, b)` or `s.split(\",\")`; for a map, iterate over `m.keys()`; for a set, test membership with `s.contains(x)` or iterate over `s.to_list()`." },
    Code { code: "E0413", title: "invalid pattern", explanation: "The pattern cannot match a value of this type, for example a string literal against an `Int`, or a variant with the wrong number of fields." },
    Code { code: "E0414", title: "invalid format specification", explanation: "`{x:.N}` is only valid when `x` is a `Float` or a `Float32`. `{x:?}` works for every type." },
    Code { code: "E0415", title: "number out of range", explanation: "A literal or constant does not fit in its type: a 64-bit `Int`, or the sized type the context expects (`let b: UInt8 = 256`), or a constant expression overflows its type or divides by zero. A `Float32` literal beyond about 3.4e38 is out of range too.\n\nUse a wider type, or a value inside the range: `UInt8` goes from 0 to 255, `Int8` from -128 to 127." },
    Code { code: "E0416", title: "invalid constant", explanation: "A `const` must be initialised with a literal or with operators applied to literals and other constants." },
    Code { code: "E0501", title: "use of moved value", explanation: "The value was moved, and a moved-from variable can no longer be used.\n\nValues of types such as `String` and `List` have a single owner. Assigning them, passing them to an `own` parameter, returning them or putting them in a struct moves them. Copy the value explicitly if you need both:\n\n    let a = \"risk\"\n    let b = a              // moves a into b\n    println(a)             // error[E0501]\n    let b = a.clone()      // fine: an explicit copy\n\nMoving a field out of a struct (`let n = p.name`) consumes the whole struct; its other fields are dropped at that point." },
    Code { code: "E0502", title: "cannot move out of a borrowed value", explanation: "A borrowed value can be read but not taken. Parameters are borrowed unless declared `own`; loop variables over a list, and match bindings on a borrowed value, are borrowed too. List elements can never be moved out by indexing.\n\n    fn first(xs: List<String>) -> String {\n        return xs[0]            // error[E0502]\n        return xs[0].clone()    // fine\n    }\n\nTo take ownership, declare the parameter `own`, or use methods such as `pop()` and `remove(i)`." },
    Code { code: "E0503", title: "cannot assign to an immutable value", explanation: "Variables declared with `let` and borrowed parameters cannot be changed. Declare the variable with `var`, or the parameter with `mut`:\n\n    var total = 0\n    total += 1\n\n    fn reset(mut p: Point) { p.x = 0 }" },
    Code { code: "E0504", title: "cannot mutably borrow an immutable value", explanation: "`mut x` lends `x` for modification, so `x` must be mutable: a `var` variable, a `mut` or `own` parameter, or a field or element of one. Calling a method that takes `mut self` needs the same." },
    Code { code: "E0505", title: "missing or unexpected `mut` at the call site", explanation: "A parameter declared `mut` must be passed with `mut` at the call site, so readers can see which arguments a call may change; a parameter not declared `mut` must not be.\n\n    fn add(mut xs: List<Int>, x: Int) { xs.push(x) }\n    add(mut items, 4)      // fine\n    add(items, 4)          // error[E0505]" },
    Code { code: "E0506", title: "conflicting access in one call", explanation: "While a call runs, a value passed with `mut` must not be reachable through any other argument, and a value moved into the call must not also be borrowed by it. This is Sigra's exclusivity rule, which rules out aliasing bugs and data races.\n\n    swap_first(mut xs, xs)          // error: xs is both changed and read\n    swap_first(mut xs, xs.clone())  // fine\n\nDisjoint fields of the same struct may be passed separately: `f(mut p.a, p.b)` is fine." },
    Code { code: "E0507", title: "value is borrowed", explanation: "The value is borrowed by an enclosing `for` loop or `match` arm, so it cannot be moved, assigned or passed with `mut` until that borrow ends.\n\n    for x in xs {\n        xs.push(x)       // error[E0507]: the loop is reading xs\n    }\n\nCollect the changes in another list and apply them after the loop." },
    Code { code: "E0508", title: "value moved in a loop", explanation: "The value is moved inside a loop, so the next iteration would use a moved value. Clone it, move it only once after the loop, or reassign the variable before the next iteration." },
    Code { code: "E0601", title: "undeclared effect", explanation: "The function performs an effect that its signature does not declare. Effects are how Sigra makes permissions visible: a function can only print, read files, use the network, read the clock and so on if its signature says so, and only if every function that calls it says so too.\n\n    fn report(x: Int) uses console {\n        println(x)\n    }\n\nThe compiler suggests the exact `uses` clause to add." },
    Code { code: "E0602", title: "unknown effect", explanation: "The effect name is not known. The effects: console, clock, env, random, process, fs (fs.read, fs.write, fs.delete), net (net.connect, net.listen), model. Effect names form a hierarchy: `uses fs` covers `fs.read`, `fs.write` and `fs.delete`." },
    Code { code: "E0603", title: "effect not granted", explanation: "`sigra run` only lets a program use the effects the host grants. `console` is granted by default; grant others explicitly: `sigra run --allow fs.read,clock app.sg`, or `--allow-all`. Run `sigra effects app.sg` to see everything a program can touch." },
    Code { code: "E0610", title: "unsafe operation outside an `unsafe` block", explanation: "Reading or writing memory through a raw pointer (`p.read()`, `p.write(v)`, `p.read_at(i)`, `p.write_at(i, v)`, `p.read_string()`), and calling a foreign function that takes a `Ptr`, can break memory safety if the pointer is wrong, so the compiler cannot check it. Such code goes in an `unsafe` block, which makes the trust visible and states the effects of what happens inside:\n\n    unsafe uses fs.read {\n        let c = fgetc(file)\n    }\n\nGetting a pointer from C, copying it, comparing it, `p.is_null()` and `p.offset(n)` are safe." },
    Code { code: "E0701", title: "program too large", explanation: "The program exceeds a fixed compiler limit (nesting depth, or source size)." },
    Code { code: "E0702", title: "backend failure", explanation: "The native toolchain (clang and LLVM) failed or could not be found. Install clang, or point the compiler at it with the `SIGRA_CC` environment variable. If clang reports an error in generated code, that is a compiler bug: please report it." },
    Code { code: "W0610", title: "unnecessary `unsafe` block", explanation: "The block contains no operation that needs `unsafe`, so the keyword only hides that the code is checked like any other. Remove `unsafe`." },
    Code { code: "W0801", title: "unused function", explanation: "A private function is never called from `main` or from any public function, so it can never run. The compiler proves this from the call graph; it is a warning, not an error.\n\nRemove the function, or mark it `pub` if other modules should be able to call it." },
];

pub fn lookup(code: &str) -> Option<&'static Code> {
    CODES.iter().find(|c| c.code.eq_ignore_ascii_case(code))
}

pub fn title(code: &str) -> &'static str {
    lookup(code).map(|c| c.title).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_and_sorted() {
        for w in CODES.windows(2) {
            assert!(w[0].code < w[1].code, "{} must come before {}", w[0].code, w[1].code);
        }
    }
}
