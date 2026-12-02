// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! `sigra bind`: Sigra Bridge declarations from a C header.
//!
//! clang reads the header (`-Xclang -ast-dump=json -fsyntax-only`), so includes, macros and
//! typedefs are resolved exactly as a C compiler resolves them. Every function the header itself
//! declares becomes a foreign declaration when its types have a Bridge shape; the others are
//! listed with the reason they were skipped. Structs the functions use (from any header) become C
//! structs, and enum constants become `Int32` constants.
//!
//! The result is a starting point, not a proof: a header does not say what a function does, so
//! the bindings declare no effects, and a function that prints, reads files or uses the network
//! must be given its `uses` clause by hand.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;

use crate::json::Json;

/// Sigra's keywords and reserved words: C names that cannot be used as they are.
const KEYWORDS: &[&str] = &[
    "fn", "let", "var", "if", "else", "while", "for", "in", "break", "continue", "return", "match", "struct", "enum", "impl", "import", "pub", "true", "false",
    "uses", "own", "mut", "self", "Self", "const", "as", "extern", "requires", "ensures", "test", "panics",
];

fn reserved(name: &str) -> bool {
    KEYWORDS.contains(&name) || crate::frontend::lexer::RESERVED.contains(&name)
}

/// A C type in the shapes the Bridge passes.
#[derive(Clone, Debug, PartialEq)]
enum CTy {
    /// A number, by its Sigra type.
    Num(&'static str),
    /// Plain `char`: an `Int8` by value, a C string behind a pointer.
    Char,
    Bool,
    Void,
    /// A struct, by clang's id for its definition.
    Struct(String),
    /// A struct the header names but does not define: used only behind a pointer.
    Opaque(String),
    /// A pointer, and whether what it points to is `const`.
    Ptr(Box<CTy>, bool),
    /// A function type: its result and parameters. Only a pointer to one crosses the Bridge, as
    /// an `extern "C" fn(...)`.
    Fn(Box<CTy>, Vec<CTy>),
}

impl CTy {
    fn is_integer(&self) -> bool {
        matches!(self, CTy::Num(n) if !n.starts_with("Float")) || *self == CTy::Char
    }
}

struct Record {
    tag: Option<String>,
    fields: Vec<(String, Json)>,
    /// Why C structs of this shape cannot cross the Bridge, if they cannot.
    problem: Option<String>,
}

#[derive(Default)]
struct Header {
    records: HashMap<String, Record>,
    /// Struct tags (`struct rect`) and the ids of their definitions.
    tags: HashMap<String, String>,
    /// Typedefs: the type they name, and the struct definition behind them, if any.
    typedefs: HashMap<String, (Json, Option<String>)>,
    /// The Sigra names given to struct definitions.
    names: HashMap<String, String>,
}

/// One function of the header, translated or not.
pub struct Function {
    pub name: String,
    /// The Sigra declaration, or why there is none.
    pub result: Result<String, String>,
}

pub struct Bindings {
    pub header: String,
    /// Opaque C types, declared `struct Name` without fields.
    pub opaque: Vec<String>,
    pub structs: Vec<String>,
    pub functions: Vec<Function>,
    pub constants: Vec<(String, i64, String)>,
}

/// Read a C header with clang and translate what it declares (with `all`, also what the headers
/// it includes declare).
pub fn read(header: &Path, clang_args: &[String], all: bool) -> Result<Bindings, String> {
    let cc = crate::backend::toolchain::cc();
    let out = Command::new(&cc)
        .args(["-Xclang", "-ast-dump=json", "-fsyntax-only", "-x", "c"])
        .args(clang_args)
        .arg(header)
        .output()
        .map_err(|e| format!("cannot run `{}`: {} (install clang, or set SIGRA_CC)", cc, e))?;
    if !out.status.success() {
        return Err(format!("clang could not read {}:\n{}", header.display(), String::from_utf8_lossy(&out.stderr).trim_end()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let ast = Json::parse(&text).map_err(|e| format!("cannot read clang's output: {}", e))?;
    translate(&ast, &header.display().to_string(), all)
}

fn translate(ast: &Json, header: &str, all: bool) -> Result<Bindings, String> {
    let nodes = ast.get("inner").and_then(|v| v.as_array()).unwrap_or(&[]);
    let mut h = Header::default();
    let mut cur_file = String::new();
    let mut funcs: Vec<&Json> = Vec::new();
    let mut enums: Vec<&Json> = Vec::new();
    let header_path = std::fs::canonicalize(header).ok();
    let mut is_header: HashMap<String, bool> = HashMap::new();
    for n in nodes {
        // clang writes a node's file only when it differs from the previous node's
        if let Some(loc) = n.get("loc") {
            let file = loc.get("file").or_else(|| loc.get("spellingLoc").and_then(|s| s.get("file"))).or_else(|| loc.get("expansionLoc").and_then(|s| s.get("file")));
            if let Some(f) = file.and_then(|f| f.as_str()) {
                cur_file = f.to_string();
            }
        }
        // the header itself, not the headers it includes
        let in_header = all && !cur_file.is_empty() || *is_header.entry(cur_file.clone()).or_insert_with(|| cur_file == header || (header_path.is_some() && std::fs::canonicalize(&cur_file).ok() == header_path));
        let kind = n.get("kind").and_then(|k| k.as_str()).unwrap_or("");
        let name = n.get("name").and_then(|k| k.as_str()).unwrap_or("").to_string();
        let id = n.get("id").and_then(|k| k.as_str()).unwrap_or("").to_string();
        match kind {
            "RecordDecl" if n.get("completeDefinition").and_then(|b| b.as_bool()) == Some(true) => {
                let is_struct = n.get("tagUsed").and_then(|t| t.as_str()) == Some("struct");
                let mut fields = Vec::new();
                let mut problem = (!is_struct).then(|| "a union".to_string());
                for f in n.get("inner").and_then(|v| v.as_array()).unwrap_or(&[]) {
                    match f.get("kind").and_then(|k| k.as_str()) {
                        Some("FieldDecl") => {
                            if f.get("isBitfield").and_then(|b| b.as_bool()) == Some(true) {
                                problem.get_or_insert("a bit-field".into());
                            }
                            let fname = f.get("name").and_then(|k| k.as_str()).unwrap_or("").to_string();
                            if fname.is_empty() {
                                problem.get_or_insert("an anonymous member".into());
                            }
                            fields.push((fname, f.get("type").cloned().unwrap_or(Json::Null)));
                        }
                        Some("RecordDecl") => {
                            problem.get_or_insert("a nested struct or union".into());
                        }
                        _ => {}
                    }
                }
                if !name.is_empty() {
                    h.tags.insert(name.clone(), id.clone());
                }
                h.records.insert(id, Record { tag: (!name.is_empty()).then_some(name), fields, problem });
            }
            "TypedefDecl" => {
                let ty = n.get("type").cloned().unwrap_or(Json::Null);
                let rec = find_record_ref(n);
                h.typedefs.insert(name, (ty, rec));
            }
            "FunctionDecl" if in_header => funcs.push(n),
            "EnumDecl" if in_header => enums.push(n),
            _ => {}
        }
    }
    name_records(&mut h);

    let mut functions = Vec::new();
    let mut used_structs: Vec<String> = Vec::new();
    let mut opaque: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for f in funcs {
        let name = f.get("name").and_then(|k| k.as_str()).unwrap_or("").to_string();
        if name.is_empty() || !seen.insert(name.clone()) {
            continue;
        }
        let result = function(&h, f, &name, &mut used_structs, &mut opaque);
        functions.push(Function { name, result });
    }

    // the structs the functions use, fields before the structs that contain them
    let mut order: Vec<String> = Vec::new();
    let mut visiting = HashSet::new();
    for id in &used_structs {
        add_struct(&h, id, &mut order, &mut opaque, &mut visiting);
    }
    let structs = order.iter().map(|id| struct_text(&h, id)).collect();
    opaque.sort();
    opaque.dedup();

    let mut constants = Vec::new();
    for e in enums {
        let ename = e.get("name").and_then(|k| k.as_str()).unwrap_or("(anonymous)").to_string();
        let mut next = 0i64;
        for c in e.get("inner").and_then(|v| v.as_array()).unwrap_or(&[]) {
            if c.get("kind").and_then(|k| k.as_str()) != Some("EnumConstantDecl") {
                continue;
            }
            let cname = c.get("name").and_then(|k| k.as_str()).unwrap_or("").to_string();
            if let Some(v) = constant_value(c) {
                next = v;
            }
            if !cname.is_empty() && !reserved(&cname) {
                constants.push((cname, next, ename.clone()));
            }
            next += 1;
        }
    }
    Ok(Bindings { header: header.to_string(), opaque, structs, functions, constants })
}

/// The id of the struct definition a typedef names, if it names one.
fn find_record_ref(n: &Json) -> Option<String> {
    for key in ["ownedTagDecl", "decl"] {
        if let Some(d) = n.get(key) {
            if d.get("kind").and_then(|k| k.as_str()) == Some("RecordDecl") {
                return d.get("id").and_then(|i| i.as_str()).map(|s| s.to_string());
            }
        }
    }
    // only through elaborations of the named type, not through pointers or functions
    for c in n.get("inner").and_then(|v| v.as_array()).unwrap_or(&[]) {
        if matches!(c.get("kind").and_then(|k| k.as_str()), Some("ElaboratedType") | Some("RecordType")) {
            if let Some(r) = find_record_ref(c) {
                return Some(r);
            }
        }
    }
    None
}

/// An enum constant's explicit value, from the constant expression clang evaluated.
fn constant_value(c: &Json) -> Option<i64> {
    for x in c.get("inner").and_then(|v| v.as_array()).unwrap_or(&[]) {
        if let Some(v) = x.get("value").and_then(|v| v.as_str()) {
            return v.parse().ok();
        }
        if let Some(v) = constant_value(x) {
            return Some(v);
        }
    }
    None
}

/// Give each struct definition a Sigra name: its typedef name, else its tag, starting with an
/// upper-case letter as Sigra requires; clashes get a number.
fn name_records(h: &mut Header) {
    let mut by_record: HashMap<String, String> = HashMap::new();
    let mut typedef_names: Vec<(&String, &(Json, Option<String>))> = h.typedefs.iter().collect();
    typedef_names.sort_by(|a, b| a.0.cmp(b.0));
    for (name, (_, rec)) in typedef_names {
        if let Some(r) = rec {
            by_record.entry(r.clone()).or_insert_with(|| name.clone());
        }
    }
    let mut ids: Vec<&String> = h.records.keys().collect();
    ids.sort();
    let mut taken: HashSet<String> = HashSet::new();
    for id in ids {
        let base = by_record.get(id).cloned().or_else(|| h.records[id].tag.clone()).unwrap_or_else(|| "Anonymous".to_string());
        let mut name = capitalize(&base);
        if name.is_empty() || matches!(name.as_str(), "String" | "List" | "Map" | "Set" | "Option" | "Result" | "Int" | "Float" | "Bool") {
            name = format!("C{}", name);
        }
        let mut unique = name.clone();
        let mut k = 2;
        while !taken.insert(unique.clone()) {
            unique = format!("{}{}", name, k);
            k += 1;
        }
        h.names.insert(id.clone(), unique);
    }
}

fn capitalize(s: &str) -> String {
    let s = s.trim_start_matches('_');
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
        None => String::new(),
    }
}

/// A C type, from clang's JSON for it.
fn resolve(h: &Header, ty: &Json, depth: u32) -> Result<CTy, String> {
    let q = ty.get("qualType").and_then(|q| q.as_str()).unwrap_or("");
    resolve_text(h, q, depth)
}

fn resolve_text(h: &Header, q: &str, depth: u32) -> Result<CTy, String> {
    if depth > 32 {
        return Err(format!("the type `{}` is too deeply nested", q));
    }
    // qualifiers of the pointer itself (`char *restrict`, `int *const`) do not change how it passes
    let mut q = q.trim();
    loop {
        let before = q;
        for qual in ["restrict", "__restrict", "const", "volatile"] {
            if let Some(rest) = q.strip_suffix(qual) {
                if rest.ends_with('*') || rest.ends_with(' ') {
                    q = rest.trim_end();
                }
            }
        }
        if q == before {
            break;
        }
    }
    if q.contains('(') {
        return function_type(h, q, depth);
    }
    if q.contains('[') {
        return Err("an array".into());
    }
    if let Some(inner) = q.strip_suffix('*') {
        let inner = inner.trim();
        let is_const = inner.starts_with("const ") || inner.ends_with(" const");
        let pointee = resolve_text(h, inner, depth + 1)?;
        return Ok(CTy::Ptr(Box::new(pointee), is_const));
    }
    let mut words: Vec<&str> = q.split_whitespace().filter(|w| !matches!(*w, "const" | "volatile" | "restrict" | "__restrict")).collect();
    if words.first() == Some(&"struct") && words.len() == 2 {
        let defined = |id: &&String| h.records.contains_key(*id);
        return match h.tags.get(words[1]).filter(defined).or_else(|| h.typedefs.get(words[1]).and_then(|t| t.1.as_ref()).filter(defined)) {
            Some(id) => Ok(CTy::Struct(id.clone())),
            None => Ok(CTy::Opaque(words[1].to_string())),
        };
    }
    if words.first() == Some(&"union") {
        return Err("a union".into());
    }
    if words.first() == Some(&"enum") {
        return Ok(CTy::Num("Int32"));
    }
    if words.len() > 1 && words.last() == Some(&"int") && words.len() < 4 {
        // `short int`, `long long int`, `unsigned int`
        words.pop();
        if words.is_empty() {
            words.push("int");
        }
    }
    let text = words.join(" ");
    let num = match text.as_str() {
        "char" => return Ok(CTy::Char),
        "signed char" => "Int8",
        "unsigned char" => "UInt8",
        "short" | "signed short" => "Int16",
        "unsigned short" => "UInt16",
        "int" | "signed" | "signed int" => "Int32",
        "unsigned" | "unsigned int" => "UInt32",
        "long" | "signed long" | "long long" | "signed long long" => "Int",
        "unsigned long" | "unsigned long long" => "UInt64",
        "float" => "Float32",
        "double" => "Float",
        "_Bool" | "bool" => return Ok(CTy::Bool),
        "void" => return Ok(CTy::Void),
        "long double" => return Err("`long double`".into()),
        _ => {
            if let Some((ty, rec)) = h.typedefs.get(&text) {
                match rec {
                    // a typedef of a struct defined in full
                    Some(id) if h.records.contains_key(id) => return Ok(CTy::Struct(id.clone())),
                    // a typedef of a struct declared ahead of its definition, or never defined:
                    // go by its tag, and name an opaque one after the typedef
                    _ => {
                        return match resolve(h, ty, depth + 1)? {
                            CTy::Opaque(_) if rec.is_some() => Ok(CTy::Opaque(text)),
                            t => Ok(t),
                        }
                    }
                }
            }
            return Err(format!("`{}`", text));
        }
    };
    Ok(CTy::Num(num))
}

/// The index of the `(` that matches the `)` at `close`.
fn matching_open(q: &str, close: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (i, c) in q[..=close].char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// A function type, `R (P1, P2)`, or a pointer to one, `R (*)(P1, P2)` (`R (**)(...)` for a
/// pointer to a function pointer).
fn function_type(h: &Header, q: &str, depth: u32) -> Result<CTy, String> {
    let unusual = || format!("the function type `{}`, whose form `sigra bind` does not read", q);
    if !q.ends_with(')') {
        return Err(unusual());
    }
    let open = matching_open(q, q.len() - 1).ok_or_else(unusual)?;
    let plist = q[open + 1..q.len() - 1].trim();
    let head = q[..open].trim_end();
    // `R (*)`: the stars of the pointer, possibly qualified (`(*const)`)
    let (ret_text, stars) = match head.strip_suffix(')') {
        Some(_) => {
            let o = matching_open(head, head.len() - 1).ok_or_else(unusual)?;
            let group = head[o + 1..head.len() - 1].trim();
            let stars = group.chars().take_while(|c| *c == '*' || c.is_whitespace()).filter(|c| *c == '*').count();
            let rest = group.trim_start_matches(|c: char| c == '*' || c.is_whitespace());
            if stars == 0 || !rest.split_whitespace().all(|w| matches!(w, "const" | "volatile" | "restrict" | "__restrict")) {
                return Err(unusual());
            }
            (head[..o].trim(), stars)
        }
        None => (head, 0),
    };
    if plist.is_empty() {
        return Err("a function pointer without a prototype".into());
    }
    let mut params = Vec::new();
    if plist != "void" {
        // split at the commas outside parentheses
        let (mut d, mut start) = (0i32, 0usize);
        let mut pieces = Vec::new();
        for (i, c) in plist.char_indices() {
            match c {
                '(' => d += 1,
                ')' => d -= 1,
                ',' if d == 0 => {
                    pieces.push(&plist[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        pieces.push(&plist[start..]);
        for piece in pieces {
            if piece.trim() == "..." {
                return Err("a function pointer that takes a variable number of arguments".into());
            }
            params.push(resolve_text(h, piece, depth + 1)?);
        }
    }
    let ret = resolve_text(h, ret_text, depth + 1)?;
    let mut t = CTy::Fn(Box::new(ret), params);
    for _ in 0..stars {
        t = CTy::Ptr(Box::new(t), false);
    }
    Ok(t)
}

/// The Sigra type of a pointer to a C function: `extern "C" fn(...)`, with C data in and out.
fn fn_type(h: &Header, ret: &CTy, params: &[CTy], used: &mut Vec<String>, opaque: &mut Vec<String>) -> Result<String, String> {
    let mut one = |t: &CTy, what: &str| -> Result<String, String> {
        match t {
            CTy::Ptr(inner, _) => ptr_type(h, inner, used, opaque),
            CTy::Struct(id) => match struct_problem(h, id, 0) {
                None => {
                    used.push(id.clone());
                    Ok(h.names[id].clone())
                }
                Some(p) => Err(p),
            },
            CTy::Opaque(o) => Err(format!("a function pointer whose {} is `{}` by value, whose size the header does not show", what, o)),
            CTy::Void | CTy::Fn(..) => Err(format!("a function pointer with an unusual {}", what)),
            t => Ok(sigra_value(h, t).expect("a value type")),
        }
    };
    let mut ps = Vec::new();
    for p in params {
        ps.push(one(p, "parameter")?);
    }
    let r = match ret {
        CTy::Void => String::new(),
        t => format!(" -> {}", one(t, "result")?),
    };
    Ok(format!("extern \"C\" fn({}){}", ps.join(", "), r))
}

/// The Sigra type of a C value type (not a pointer).
fn sigra_value(h: &Header, t: &CTy) -> Option<String> {
    match t {
        CTy::Num(n) => Some(n.to_string()),
        CTy::Char => Some("Int8".into()),
        CTy::Bool => Some("Bool".into()),
        CTy::Struct(id) => Some(h.names[id].clone()),
        _ => None,
    }
}

/// Why a struct cannot cross the Bridge, checking its fields and the structs inside it.
fn struct_problem(h: &Header, id: &str, depth: u32) -> Option<String> {
    let rec = h.records.get(id)?;
    let name = &h.names[id];
    if let Some(p) = &rec.problem {
        return Some(format!("struct `{}` has {}", name, p));
    }
    if rec.fields.is_empty() {
        return Some(format!("struct `{}` has no fields", name));
    }
    if depth > 16 {
        return Some(format!("struct `{}` nests too deeply", name));
    }
    for (fname, fty) in &rec.fields {
        match resolve(h, fty, 0) {
            Ok(CTy::Struct(inner)) => {
                if inner == id {
                    return Some(format!("struct `{}` contains itself", name));
                }
                if let Some(p) = struct_problem(h, &inner, depth + 1) {
                    return Some(p);
                }
            }
            Ok(CTy::Num(_) | CTy::Char | CTy::Bool) => {}
            // any C data can be pointed to; what is behind the pointer is decided where it is used
            Ok(CTy::Ptr(..)) => {}
            Ok(CTy::Void | CTy::Opaque(_) | CTy::Fn(..)) => return Some(format!("field `{}` of struct `{}` has no size C shows", fname, name)),
            Err(e) => return Some(format!("field `{}` of struct `{}` is {}", fname, name, e)),
        }
    }
    None
}

/// The Sigra type of a pointer to `pointee`: `Ptr<...>`, noting the structs and opaque types it
/// needs declared.
fn ptr_type(h: &Header, pointee: &CTy, used: &mut Vec<String>, opaque: &mut Vec<String>) -> Result<String, String> {
    // a pointer to a function is a function pointer
    if let CTy::Fn(ret, params) = pointee {
        return fn_type(h, ret, params, used, opaque);
    }
    Ok(format!(
        "Ptr<{}>",
        match pointee {
            CTy::Num(n) => n.to_string(),
            CTy::Char => "Int8".into(),
            CTy::Bool => "Bool".into(),
            // `void *` points to bytes
            CTy::Void => "UInt8".into(),
            // a struct C shows in full is declared with its fields; one Sigra cannot lay out (a
            // union inside, say) is declared opaque, since only its address crosses
            CTy::Struct(id) if struct_problem(h, id, 0).is_none() => {
                used.push(id.clone());
                h.names[id].clone()
            }
            CTy::Struct(id) => {
                opaque.push(h.names[id].clone());
                h.names[id].clone()
            }
            CTy::Opaque(name) => {
                let n = opaque_name(h, name);
                opaque.push(n.clone());
                n
            }
            CTy::Ptr(inner, _) => ptr_type(h, inner, used, opaque)?,
            CTy::Fn(..) => unreachable!("handled above"),
        }
    ))
}

/// The Sigra name of an opaque C type.
fn opaque_name(h: &Header, c_name: &str) -> String {
    let n = capitalize(c_name);
    if h.names.values().any(|v| *v == n) {
        format!("{}Opaque", n)
    } else {
        n
    }
}

/// Declare a struct after the structs it holds by value; the structs its pointer fields reach
/// (in any order: Sigra needs no forward declarations) and the opaque types they name follow.
fn add_struct(h: &Header, id: &str, order: &mut Vec<String>, opaque: &mut Vec<String>, visiting: &mut HashSet<String>) {
    if order.iter().any(|x| x == id) || !visiting.insert(id.to_string()) {
        return;
    }
    let mut reached = Vec::new();
    for (_, fty) in &h.records[id].fields {
        match resolve(h, fty, 0) {
            Ok(CTy::Struct(inner)) => add_struct(h, &inner, order, opaque, visiting),
            Ok(CTy::Ptr(inner, _)) => {
                let _ = ptr_type(h, &inner, &mut reached, opaque);
            }
            _ => {}
        }
    }
    order.push(id.to_string());
    for r in reached {
        add_struct(h, &r, order, opaque, visiting);
    }
}

fn field_name(name: &str) -> String {
    if reserved(name) {
        format!("{}_", name)
    } else {
        name.to_string()
    }
}

fn struct_text(h: &Header, id: &str) -> String {
    let rec = &h.records[id];
    let mut s = format!("    struct {} {{\n", h.names[id]);
    for (fname, fty) in &rec.fields {
        let t = match resolve(h, fty, 0) {
            Ok(CTy::Ptr(inner, _)) => ptr_type(h, &inner, &mut Vec::new(), &mut Vec::new()).unwrap_or_else(|_| "Ptr<UInt8>".into()),
            Ok(t) => sigra_value(h, &t).unwrap_or_else(|| "Int".into()),
            Err(_) => "Int".into(),
        };
        s.push_str(&format!("        pub {}: {},\n", field_name(fname), t));
    }
    s.push_str("    }");
    s
}

/// The result type of a function that returns a function pointer. C writes the function's own
/// parameters inside the pointer's declarator: `void (*(int))(int)` is a function of an `int`
/// returning `void (*)(int)`. `None` for the usual form, where the parameters come last.
fn nested_result(fq: &str, own_params: &str) -> Option<String> {
    let needle = format!("{})", own_params);
    let mut from = 0;
    while let Some(i) = fq[from..].find(&needle).map(|i| i + from) {
        // the parameters must directly follow the pointer's `(*` (or `(**`)
        let before = fq[..i].trim_end_matches('*');
        if before.len() < i && before.ends_with('(') {
            return Some(format!("{}{}", &fq[..i], &fq[i + own_params.len()..]));
        }
        from = i + 1;
    }
    None
}

/// The declaration of one C function, or why it has none.
fn function(h: &Header, f: &Json, name: &str, used: &mut Vec<String>, opaque_used: &mut Vec<String>) -> Result<String, String> {
    if reserved(name) {
        return Err(format!("`{}` is a Sigra keyword, and a foreign function keeps its C name", name));
    }
    if f.get("storageClass").and_then(|s| s.as_str()) == Some("static") || f.get("inline").and_then(|b| b.as_bool()) == Some(true) {
        return Err("static or inline: there is no symbol to link".into());
    }
    if f.get("variadic").and_then(|b| b.as_bool()) == Some(true) {
        return Err("it takes a variable number of arguments".into());
    }
    let fq = f.get("type").and_then(|t| t.get("qualType")).and_then(|q| q.as_str()).unwrap_or("");
    if fq.contains("...") {
        return Err("it takes a variable number of arguments".into());
    }
    let params: Vec<&Json> = f.get("inner").and_then(|v| v.as_array()).unwrap_or(&[]).iter().filter(|p| p.get("kind").and_then(|k| k.as_str()) == Some("ParmVarDecl")).collect();
    // the result type is the function type without its parameter list
    let plist: Vec<String> = params.iter().map(|p| p.get("type").and_then(|t| t.get("qualType")).and_then(|q| q.as_str()).unwrap_or("").to_string()).collect();
    let suffix = format!("({})", if plist.is_empty() { "void".to_string() } else { plist.join(", ") });
    let ret_text = match nested_result(fq, &suffix) {
        Some(r) => r,
        None => fq.strip_suffix(&suffix).ok_or_else(|| format!("its type `{}` has an unusual form", fq))?.to_string(),
    };
    let ret = resolve_text(h, &ret_text, 0).map_err(|e| format!("it returns {}", e))?;

    let mut used_here: Vec<String> = Vec::new();
    let mut opaque_here: Vec<String> = Vec::new();
    let mut parts: Vec<String> = Vec::new();
    let mut names_seen: HashSet<String> = HashSet::new();
    let mut i = 0;
    while i < params.len() {
        let p = params[i];
        // parameter names do not matter to the ABI: `__timer` reads better as `timer`
        let raw = p.get("name").and_then(|k| k.as_str()).unwrap_or("").trim_start_matches('_');
        let mut pname = if raw.is_empty() || raw.starts_with(|c: char| c.is_ascii_digit()) { format!("a{}", i) } else { field_name(raw) };
        while !names_seen.insert(pname.clone()) {
            pname.push('_');
        }
        let ty = resolve(h, p.get("type").unwrap_or(&Json::Null), 0).map_err(|e| format!("parameter `{}` is {}", pname, e))?;
        let next_is_len = params.get(i + 1).and_then(|n| resolve(h, n.get("type").unwrap_or(&Json::Null), 0).ok()).map_or(false, |t| t.is_integer());
        match ty {
            CTy::Ptr(inner, is_const) => match *inner {
                // a pointer to numbers followed by an integer: a list and its length
                CTy::Num(n) if next_is_len => {
                    parts.push(format!("{}{}: List<{}>", if is_const { "" } else { "mut " }, pname, n));
                    i += 2;
                    continue;
                }
                CTy::Char if !is_const && next_is_len => {
                    parts.push(format!("mut {}: List<UInt8>", pname));
                    i += 2;
                    continue;
                }
                CTy::Char => parts.push(format!("{}: String", pname)),
                // a struct Sigra can lay out: passed by address as a `mut` parameter
                CTy::Struct(id) if struct_problem(h, &id, 0).is_none() => {
                    used_here.push(id.clone());
                    parts.push(format!("mut {}: {}", pname, h.names[&id]));
                }
                // a pointer to one value C may write: an out-parameter, `mut` in Sigra
                CTy::Num(n) if !is_const => parts.push(format!("mut {}: {}", pname, n)),
                CTy::Bool if !is_const => parts.push(format!("mut {}: Bool", pname)),
                CTy::Ptr(inner2, _) if !is_const => {
                    let t = ptr_type(h, &inner2, &mut used_here, &mut opaque_here).map_err(|e| format!("parameter `{}` points to {}", pname, e))?;
                    parts.push(format!("mut {}: {}", pname, t));
                }
                // everything else stays a raw pointer
                other => {
                    let t = ptr_type(h, &other, &mut used_here, &mut opaque_here).map_err(|e| format!("parameter `{}` points to {}", pname, e))?;
                    parts.push(format!("{}: {}", pname, t));
                }
            },
            CTy::Opaque(o) => return Err(format!("parameter `{}` is `{}` by value, whose size the header does not show", pname, o)),
            CTy::Struct(id) => {
                if let Some(problem) = struct_problem(h, &id, 0) {
                    return Err(problem);
                }
                used_here.push(id.clone());
                parts.push(format!("{}: {}", pname, h.names[&id]));
            }
            CTy::Void => return Err(format!("parameter `{}` is `void`", pname)),
            CTy::Fn(..) => return Err(format!("parameter `{}` is a function, not a pointer to one", pname)),
            t => parts.push(format!("{}: {}", pname, sigra_value(h, &t).expect("a value type"))),
        }
        i += 1;
    }
    let ret_text = match ret {
        CTy::Void => String::new(),
        CTy::Ptr(inner, _) if *inner == CTy::Char => " -> Option<String>".into(),
        // C may return a null function pointer
        CTy::Ptr(inner, _) if matches!(*inner, CTy::Fn(..)) => format!(" -> Option<{}>", ptr_type(h, &inner, &mut used_here, &mut opaque_here).map_err(|e| format!("it returns {}", e))?),
        CTy::Ptr(inner, _) => format!(" -> {}", ptr_type(h, &inner, &mut used_here, &mut opaque_here).map_err(|e| format!("it returns a pointer to {}", e))?),
        CTy::Opaque(o) => return Err(format!("it returns `{}` by value, whose size the header does not show", o)),
        CTy::Fn(..) => return Err("it returns a function, not a pointer to one".into()),
        CTy::Struct(id) => {
            if let Some(problem) = struct_problem(h, &id, 0) {
                return Err(problem);
            }
            used_here.push(id.clone());
            format!(" -> {}", h.names[&id])
        }
        t => format!(" -> {}", sigra_value(h, &t).expect("a value type")),
    };
    used.extend(used_here);
    opaque_used.extend(opaque_here);
    Ok(format!("fn {}({}){}", name, parts.join(", "), ret_text))
}

/// The bindings as a Sigra module.
pub fn render(b: &Bindings) -> String {
    let mut s = String::new();
    s.push_str(&format!("// Sigra Bridge declarations for `{}`, made by `sigra bind` from clang's reading of it.\n", b.header));
    s.push_str("//\n// Check them before use. A header does not say what a function does, so none of these declares an\n");
    s.push_str("// effect: give `uses console`, `uses fs.read`, `uses net` and so on to every function that prints,\n");
    s.push_str("// reads or writes files, or uses the network. A pointer to numbers followed by an integer became a\n");
    s.push_str("// `List` (the integer is its length); a pointer to a struct, and a non-`const` pointer to one number\n");
    s.push_str("// or pointer, became a `mut` parameter (Sigra passes the address of the variable); returned strings\n");
    s.push_str("// are `Option<String>` because C may return null; other pointers are `Ptr`, and a call that passes\n");
    s.push_str("// one needs an `unsafe` block. A function pointer became an `extern \"C\" fn(...)` (an `Option` of one\n");
    s.push_str("// when returned); where C also accepts NULL for a parameter, make it an `Option` by hand.\n");
    let skipped: Vec<&Function> = b.functions.iter().filter(|f| f.result.is_err()).collect();
    if !skipped.is_empty() {
        s.push_str("//\n// Not bound:\n");
        for f in &skipped {
            s.push_str(&format!("//   {}: {}\n", f.name, f.result.as_ref().err().map(|e| e.as_str()).unwrap_or("")));
        }
    }
    s.push_str("\npub extern \"C\" {\n");
    for o in &b.opaque {
        s.push_str(&format!("    struct {}\n", o));
    }
    if !b.opaque.is_empty() {
        s.push('\n');
    }
    for st in &b.structs {
        s.push_str(st);
        s.push('\n');
    }
    if !b.structs.is_empty() {
        s.push('\n');
    }
    for f in &b.functions {
        if let Ok(d) = &f.result {
            s.push_str(&format!("    {}\n", d));
        }
    }
    s.push_str("}\n");
    let mut last_enum = String::new();
    for (name, value, e) in &b.constants {
        if *e != last_enum {
            s.push_str(&format!("\n// enum {}\n", e));
            last_enum = e.clone();
        }
        s.push_str(&format!("pub const {}: Int32 = {}\n", name, value));
    }
    s
}
