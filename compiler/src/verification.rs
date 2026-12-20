// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//! VERUM preview: source-level contracts for a deliberately small checked scalar subset.
//! Z3 is trusted; this is not a checked proof certificate or a verified native backend.
use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};
use crate::frontend::ast::{BinOp, Block, Expr, ExprKind, ParamMode, StmtKind, UnOp};
use crate::semantic::types::{Body, FnId, LocalId, Res, Ty};
use crate::semantic::Program;
use crate::json::Json;

type Check<T> = Result<T, String>;
type Env = BTreeMap<LocalId, Value>;
const MAX_TERM: usize = 64_000;
fn and(a: &str, b: &str) -> String { format!("(and {a} {b})") }
fn not(a: &str) -> String { format!("(not {a})") }
fn implies(a: &str, b: &str) -> String { format!("(=> {a} {b})") }
fn int(n: i128) -> String {
    if n < 0 { format!("(- {})", n.unsigned_abs()) } else { n.to_string() }
}
fn bounded(x: &str) -> String {
    format!("(and (<= (- 9223372036854775808) {x}) (<= {x} 9223372036854775807))")
}
fn sort(t: &Ty) -> Check<&'static str> {
    match t { Ty::Int => Ok("Int"), Ty::Bool => Ok("Bool"), _ => Err("only Int and Bool are supported".into()) }
}
#[derive(Clone)]
struct Value { term: String, safe: String }
impl Value {
    fn literal(term: String) -> Self { Self { term, safe: "true".into() } }
    fn checked(term: String, safe: String) -> Check<Self> {
        if term.len() + safe.len() > MAX_TERM { return Err("symbolic term budget exceeded".into()); }
        Ok(Self { term, safe })
    }
}
fn expression(e: &Expr, b: &Body, env: &Env) -> Check<Value> {
    let ty = b.ty(e.id);
    sort(ty)?;
    match &e.kind {
        ExprKind::Int(n) if *n >= i64::MIN as i128 && *n <= i64::MAX as i128 =>
            Ok(Value::literal(int(*n))),
        ExprKind::Bool(x) => Ok(Value::literal(x.to_string())),
        ExprKind::Name(_) => match b.res.get(&e.id) {
            Some(Res::Local(id)) => env.get(id).cloned().ok_or_else(|| "unbound symbolic local".into()),
            _ => Err("constants and nonlocal names are not supported".into()),
        },
        ExprKind::Unary { op, expr } => {
            let x = expression(expr, b, env)?;
            match op {
                UnOp::Not if b.ty(expr.id) == &Ty::Bool =>
                    Value::checked(not(&x.term), x.safe),
                UnOp::Neg if b.ty(expr.id) == &Ty::Int => {
                    let t = format!("(- {})", x.term);
                    Value::checked(t.clone(), and(&x.safe, &bounded(&t)))
                }
                _ => Err("unsupported unary operator".into()),
            }
        }
        ExprKind::Binary { op, lhs, rhs } => {
            let l = expression(lhs, b, env)?;
            let r = expression(rhs, b, env)?;
            let ints = b.ty(lhs.id) == &Ty::Int && b.ty(rhs.id) == &Ty::Int;
            let bools = b.ty(lhs.id) == &Ty::Bool && b.ty(rhs.id) == &Ty::Bool;
            let (symbol, checked) = match op {
                BinOp::Add if ints => ("+", true),
                BinOp::Sub if ints => ("-", true),
                BinOp::Mul if ints => ("*", true),
                BinOp::Eq if ints || bools => ("=", false),
                BinOp::Ne if ints || bools => ("distinct", false),
                BinOp::Lt if ints => ("<", false),
                BinOp::Le if ints => ("<=", false),
                BinOp::Gt if ints => (">", false),
                BinOp::Ge if ints => (">=", false),
                BinOp::And if bools => ("and", false),
                BinOp::Or if bools => ("or", false),
                _ => return Err("unsupported binary operator or operand type".into()),
            };
            let t = format!("({symbol} {} {})", l.term, r.term);
            let mut safe = match op {
                BinOp::And => and(&l.safe, &implies(&l.term, &r.safe)),
                BinOp::Or => and(&l.safe, &implies(&not(&l.term), &r.safe)),
                _ => and(&l.safe, &r.safe),
            };
            if checked { safe = and(&safe, &bounded(&t)); }
            Value::checked(t, safe)
        }
        ExprKind::If { cond, then, els: Some(other) } => {
            let c = expression(cond, b, env)?;
            let t = block(then, b, env, false)?;
            let e = expression(other, b, env)?;
            let term = format!("(ite {} {} {})", c.term, t.term, e.term);
            let safe = and(&c.safe, &and(&implies(&c.term, &t.safe), &implies(&not(&c.term), &e.safe)));
            Value::checked(term, safe)
        }
        ExprKind::Block(block_ast) => block(block_ast, b, env, false),
        _ => Err("unsupported expression (calls, memory, loops, foreign code, division and other complex forms remain unknown)".into()),
    }
}
fn block(block: &Block, b: &Body, env: &Env, allow_return: bool) -> Check<Value> {
    let mut env = env.clone();
    let mut safe = "true".to_string();
    for (i, stmt) in block.stmts.iter().enumerate() {
        let last = i + 1 == block.stmts.len();
        match &stmt.kind {
            StmtKind::Let { id, mutable: false, init, .. } if !last => {
                let v = expression(init, b, &env)?;
                safe = and(&safe, &v.safe);
                if safe.len() > MAX_TERM { return Err("symbolic block budget exceeded".into()); }
                let local = *b.binding.get(id).ok_or("missing typed binding")?;
                env.insert(local, Value::literal(v.term));
            }
            StmtKind::Expr(e) if last => {
                let v = expression(e, b, &env)?;
                return Value::checked(v.term, and(&safe, &v.safe));
            }
            StmtKind::Return(Some(e)) if last && allow_return => {
                let v = expression(e, b, &env)?;
                return Value::checked(v.term, and(&safe, &v.safe));
            }
            _ => return Err("unsupported statement or control flow".into()),
        }
    }
    Err("missing scalar return expression".into())
}

struct Problem { declarations: String, pre_safe: String, pre: String, guarantee: String, inputs: Vec<String> }
fn problem(p: &Program, id: FnId) -> Check<Problem> {
    let f = p.func(id);
    let d = p.fn_decl(id).ok_or("missing source declaration")?;
    let b = p.bodies.get(&id).ok_or("missing checked body")?;
    if !f.is_user() || f.owner.is_some() || !f.generics.is_empty() ||
        !f.effects.is_empty() || !b.used_effects.is_empty() || f.is_test ||
        f.params.iter().any(|p| p.mode != ParamMode::Borrow) {
        return Err("only pure non-generic free functions with borrowed scalar parameters are supported".into());
    }
    if d.ensures.is_empty() { return Err("no ensures contract was supplied".into()); }
    sort(&f.ret)?;
    if f.params.len() != b.params.len() { return Err("parameter metadata mismatch".into()); }
    let mut declarations = String::new();
    let mut env = Env::new();
    let mut inputs = Vec::new();
    for (i, (param, local)) in f.params.iter().zip(&b.params).enumerate() {
        let kind = sort(&param.ty)?;
        let name = format!("p{i}");
        declarations.push_str(&format!("(declare-const {name} {kind})\n"));
        if param.ty == Ty::Int { declarations.push_str(&format!("(assert {})\n", bounded(&name))); }
        env.insert(*local, Value::literal(name.clone()));
        inputs.push(param.name.clone());
    }
    let mut pre = "true".to_string();
    let mut pre_safe = "true".to_string();
    for req in &d.requires {
        let v = expression(req, b, &env)?;
        pre_safe = and(&pre_safe, &implies(&pre, &v.safe));
        pre = and(&pre, &v.term);
        if pre.len() + pre_safe.len() > MAX_TERM { return Err("precondition budget exceeded".into()); }
    }
    let result = block(d.body.as_ref().ok_or("missing body")?, b, &env, true)?;
    let mut guarantee = result.safe.clone();
    let result_local = b.result_local.ok_or("missing typed result")?;
    env.insert(result_local, Value::literal(result.term));
    for post in &d.ensures {
        let v = expression(post, b, &env)?;
        guarantee = and(&guarantee, &and(&v.safe, &v.term));
        if guarantee.len() > MAX_TERM { return Err("postcondition budget exceeded".into()); }
    }
    Ok(Problem { declarations, pre_safe, pre, guarantee, inputs })
}
#[derive(PartialEq, Eq)]
enum Sat { Yes, No, Unknown }
fn solve(p: &Problem, condition: &str, model: bool) -> Check<(Sat, String)> {
    // Fixed executable and generated identifiers; never interpolate source into shell commands.
    // Z3's own wall-clock and per-query timeout limit the trusted solver invocation.
    let mut child = Command::new("z3").args(["-in", "-smt2", "-T:5"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e| format!("cannot start Z3: {e}"))?;
    let values = if model && !p.inputs.is_empty() {
        let names = (0..p.inputs.len()).map(|i| format!("p{i}")).collect::<Vec<_>>().join(" ");
        format!("(get-value ({names}))\n")
    } else { String::new() };
    let script = format!("(set-option :timeout 3000)\n{}(assert {condition})\n(check-sat)\n{values}(exit)\n", p.declarations);
    let mut stdin = child.stdin.take().ok_or("missing solver stdin")?;
    if let Err(err) = stdin.write_all(script.as_bytes()) {
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("solver input failed: {err}"));
    }
    drop(stdin);
    let output = child.wait_with_output().map_err(|e| format!("solver failed: {e}"))?;
    if !output.status.success() || !output.stderr.is_empty() { return Err("Z3 returned an error or timed out".into()); }
    let text = String::from_utf8(output.stdout).map_err(|_| "invalid Z3 output")?;
    let status = match text.lines().next() {
        Some("sat") => Sat::Yes,
        Some("unsat") => Sat::No,
        Some("unknown") => Sat::Unknown,
        _ => return Err("unexpected Z3 response".into()),
    };
    if !model && text.lines().count() != 1 { return Err("unexpected extra solver output".into()); }
    Ok((status, text))
}
struct Verdict { status: &'static str, detail: String }
fn counterexample(p: &Problem, condition: &str, detail: &str) -> Verdict {
    let model = solve(p, condition, true).ok().filter(|(s, _)| *s == Sat::Yes).map(|(_, t)| t);
    let labels = p.inputs.iter().enumerate().map(|(i, n)| format!("p{i}={n}")).collect::<Vec<_>>().join(", ");
    Verdict { status: "counterexample", detail: format!("{detail}; input map: {labels}; solver: {}", model.unwrap_or_else(|| "sat (model unavailable)".into()).trim()) }
}
fn verify(p: &Problem) -> Check<Verdict> {
    let unsafe_pre = not(&p.pre_safe);
    match solve(p, &unsafe_pre, false)?.0 {
        Sat::Yes => return Ok(counterexample(p, &unsafe_pre, "precondition can overflow during evaluation")),
        Sat::Unknown => return Err("precondition safety is unknown".into()),
        Sat::No => {}
    }
    match solve(p, &p.pre, false)?.0 {
        Sat::No => return Ok(Verdict { status: "inconsistent-preconditions", detail: "no input satisfies requires; refusing vacuous verification".into() }),
        Sat::Unknown => return Err("precondition feasibility is unknown".into()),
        Sat::Yes => {}
    }
    let violation = and(&p.pre, &not(&p.guarantee));
    match solve(p, &violation, false)?.0 {
        Sat::Yes => Ok(counterexample(p, &violation, "body can overflow or violate ensures")),
        Sat::No => Ok(Verdict { status: "proved-under-model", detail: "Z3 found no violating input in the supported source model; runtime checks retained".into() }),
        Sat::Unknown => Err("solver could not establish the contract".into()),
    }
}
/// Empty selection, unsupported syntax, solver errors and counterexamples all fail closed.
pub fn report(p: &Program, name: Option<&str>, json: bool) -> i32 {
    let mut records = Vec::new();
    let mut ok = true;
    let mut count = 0;
    for (i, f) in p.fns.iter().enumerate() {
        if !f.is_user() || f.is_test || p.module(f.module).is_library() { continue; }
        let id = i as FnId;
        let contract = p.fn_decl(id).map_or(false, |d| !d.ensures.is_empty() || !d.requires.is_empty());
        if !name.map_or(contract, |n| f.name == n) { continue; }
        count += 1;
        let verdict = problem(p, id).and_then(|q| verify(&q))
            .unwrap_or_else(|detail| Verdict { status: "unknown", detail });
        ok &= verdict.status == "proved-under-model";
        if !json { println!("{}: {} — {}", f.name, verdict.status, verdict.detail); }
        records.push(Json::obj(vec![("function", Json::str(&f.name)), ("status", Json::str(verdict.status)), ("detail", Json::str(verdict.detail))]));
    }
    if count == 0 { ok = false; if !json { eprintln!("sigra prove: no matching contracted function"); } }
    if json {
        print!("{}", Json::obj(vec![("scope", Json::str("source-scalar-contract-preview")), ("passed", Json::Bool(ok)), ("runtime_checks_retained", Json::Bool(true)), ("functions", Json::Arr(records))]).to_pretty());
    }
    if ok { 0 } else { 1 }
}
