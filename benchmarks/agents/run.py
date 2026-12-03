#!/usr/bin/env python3
# Copyright (c) 2026 Jahf Mark Aldonza
# SPDX-License-Identifier: Apache-2.0
"""The agent benchmark.

Gives the same coding tasks to an agent in Sigra, Rust, C++ and Python and measures what the
agent leaves behind: whether it compiles, how many hidden tests pass, how many times the agent ran
the check before it stopped (and how many of those runs failed), how many tokens it used, and, for
the tasks where the right result is to change nothing, whether it changed nothing.

    python3 benchmarks/agents/run.py --agent reference          # every task, every language
    python3 benchmarks/agents/run.py --agent nothing --lang sigra
    python3 benchmarks/agents/run.py --agent claude --lang sigra,rust --only rpn,median
    python3 benchmarks/agents/run.py --agent 'cmd:my-agent --task TASK.md'

Agents:
  reference   copies the reference solution in: the harness check (every number should be 100%)
  nothing     changes nothing: the floor (it should pass only the no-change tasks)
  claude      claude_agent.py, a small tool-use loop over the Messages API (needs the anthropic
              package and credentials; it costs money, so it is never run by the tests)
  cmd:COMMAND any command, run in the task's workspace with a timeout

Each task runs in a fresh workspace holding TASK.md, the starting program (main.sg, main.rs,
main.cpp or main.py), check.py (builds the program and runs the visible examples; every run is
logged) and, for Sigra, LANGUAGE.md (the specification, since no model has seen Sigra in
training). The hidden tests are never copied in. After the agent stops, the program is copied out,
built and run against the hidden tests in a separate directory.

An agent may report its token use by writing .bench/usage.json in the workspace:
{"input_tokens": N, "output_tokens": N}.
"""
import argparse
import json
import os
import shlex
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
TASKS = HERE / "tasks"
OUT = ROOT / "target" / "agent-bench"

LANGS = {
    "sigra": {"file": "main.sg", "name": "Sigra", "tool": "sigra"},
    "rust": {"file": "main.rs", "name": "Rust", "tool": "rustc"},
    "cpp": {"file": "main.cpp", "name": "C++", "tool": "clang++"},
    "python": {"file": "main.py", "name": "Python", "tool": "python3"},
}

SKELETON = {
    "sigra": "fn main() uses console {\n    // TODO: write the program described in TASK.md\n}\n",
    "rust": "fn main() {\n    // TODO: write the program described in TASK.md\n}\n",
    "cpp": "int main() {\n    // TODO: write the program described in TASK.md\n}\n",
    "python": "# TODO: write the program described in TASK.md\n",
}

NOTES = {
    "sigra": "Write the program in Sigra, in `main.sg`, using only the built-in library. Sigra is a new language, so you have not seen it before: its specification is in `LANGUAGE.md`. `sigra explain CODE` explains an error code, and `sigra check main.sg` checks the program without building it.",
    "rust": "Write the program in Rust, in `main.rs`, using only the standard library. It is built with `rustc --edition 2021 -C opt-level=2`.",
    "cpp": "Write the program in C++17, in `main.cpp`, using only the standard library. It is built with `clang++ -std=c++17 -O2`.",
    "python": "Write the program in Python 3, in `main.py`, using only the standard library.",
}


def build_command(lang, sigra, src, out):
    if lang == "sigra":
        return [sigra, "build", "-o", out, src]
    if lang == "rust":
        return ["rustc", "--edition", "2021", "-C", "opt-level=2", "-o", out, src]
    if lang == "cpp":
        return ["clang++", "-std=c++17", "-O2", "-o", out, src]
    return [sys.executable, "-m", "py_compile", src]


def run_command(lang, src, out):
    return [sys.executable, src] if lang == "python" else [out]


CHECK = r'''#!/usr/bin/env python3
"""Builds the program and runs it on the examples in TASK.md. Run it as often as you like."""
import json, os, subprocess, sys, tempfile, time
from pathlib import Path

CONFIG = json.loads(__CONFIG__)
here = Path(__file__).resolve().parent
src = str(here / CONFIG["file"])
log = here / ".bench" / "checks.jsonl"
tmp = tempfile.mkdtemp(prefix="check-")
out = os.path.join(tmp, "program")
build = [a.replace("{src}", src).replace("{out}", out) for a in CONFIG["build"]]
run = [a.replace("{src}", src).replace("{out}", out) for a in CONFIG["run"]]
b = subprocess.run(build, capture_output=True, text=True)
record = {"time": time.time(), "compiled": b.returncode == 0, "passed": 0, "total": len(CONFIG["examples"])}
if b.returncode != 0:
    sys.stdout.write(b.stdout + b.stderr)
    print("check: the program does not build")
else:
    for i, ex in enumerate(CONFIG["examples"], 1):
        try:
            p = subprocess.run(run, input=ex["input"], capture_output=True, text=True, timeout=10)
            got, err, code = p.stdout, p.stderr, p.returncode
        except subprocess.TimeoutExpired:
            got, err, code = "", "timed out after 10 seconds", -1
        if got == ex["output"] and code == 0:
            record["passed"] += 1
            print(f"example {i}: ok")
        else:
            print(f"example {i}: FAILED (exit status {code})")
            print("  input:    " + repr(ex["input"]))
            print("  expected: " + repr(ex["output"]))
            print("  got:      " + repr(got))
            if err.strip():
                print("  stderr:   " + err.strip()[:2000])
    print(f"check: {record['passed']} of {record['total']} examples pass")
log.parent.mkdir(exist_ok=True)
with open(log, "a") as f:
    f.write(json.dumps(record) + "\n")
sys.exit(0 if record["compiled"] and record["passed"] == record["total"] else 1)
'''


def task_list(only):
    names = sorted(p.name for p in TASKS.iterdir() if (p / "task.json").exists())
    if only:
        wanted = only.split(",")
        missing = [w for w in wanted if w not in names]
        if missing:
            sys.exit(f"unknown task: {', '.join(missing)}")
        names = [n for n in names if n in wanted]
    return names


def starter(task, lang):
    kind = json.loads((TASKS / task / "task.json").read_text())["kind"]
    f = LANGS[lang]["file"]
    if kind == "implement":
        return SKELETON[lang]
    if kind == "fix":
        return (TASKS / task / "starter" / f).read_text()
    return (TASKS / task / "reference" / f).read_text()  # no-change: the starting program is correct


def task_markdown(spec, lang):
    lines = [f"# {spec['title']}", "", spec["prompt"], "", NOTES[lang], "", "Run `python3 check.py` to build the program and run it on these examples:", ""]
    for i, ex in enumerate(spec["examples"], 1):
        lines += [f"Example {i}: standard input", "```", ex["input"].rstrip("\n"), "```", "standard output", "```", ex["output"].rstrip("\n"), "```", ""]
    lines += ["The program is also tested on other inputs you cannot see. When you are done, stop: there is nothing to submit."]
    return "\n".join(lines) + "\n"


def make_workspace(ws, task, lang, sigra):
    spec = json.loads((TASKS / task / "task.json").read_text())
    if ws.exists():
        shutil.rmtree(ws)
    ws.mkdir(parents=True)
    (ws / ".bench").mkdir()
    f = LANGS[lang]["file"]
    (ws / f).write_text(starter(task, lang))
    (ws / "TASK.md").write_text(task_markdown(spec, lang))
    config = {"file": f, "build": build_command(lang, sigra, "{src}", "{out}"), "run": run_command(lang, "{src}", "{out}"), "examples": spec["examples"]}
    (ws / "check.py").write_text(CHECK.replace("__CONFIG__", repr(json.dumps(config))))
    if lang == "sigra":
        shutil.copy(ROOT / "spec" / "SPEC.md", ws / "LANGUAGE.md")
    return spec


def run_agent(agent, ws, task, lang, sigra, timeout):
    """Run the agent in the workspace. Returns (seconds, error text or None)."""
    start = time.perf_counter()
    if agent == "nothing":
        return 0.0, None
    if agent == "reference":
        f = LANGS[lang]["file"]
        shutil.copy(TASKS / task / "reference" / f, ws / f)
        return time.perf_counter() - start, None
    if agent == "claude":
        cmd = [sys.executable, str(HERE / "claude_agent.py")]
    elif agent.startswith("cmd:"):
        cmd = shlex.split(agent[4:])
    else:
        sys.exit(f"unknown agent `{agent}`: use reference, nothing, claude or cmd:COMMAND")
    env = dict(os.environ)
    env["BENCH_LANG"] = lang
    env["BENCH_TASK"] = task
    env["PATH"] = str(Path(sigra).parent) + os.pathsep + env.get("PATH", "")
    try:
        p = subprocess.run(cmd, cwd=ws, env=env, capture_output=True, text=True, timeout=timeout)
        (ws / ".bench" / "agent.log").write_text(p.stdout + p.stderr)
        err = None if p.returncode == 0 else f"agent exited with status {p.returncode}"
    except subprocess.TimeoutExpired:
        err = f"agent timed out after {timeout} seconds"
    return time.perf_counter() - start, err


def evaluate(ws, task, lang, sigra, build_dir):
    f = LANGS[lang]["file"]
    if build_dir.exists():
        shutil.rmtree(build_dir)
    build_dir.mkdir(parents=True)
    src = build_dir / f
    shutil.copy(ws / f, src)
    out = build_dir / "program"
    b = subprocess.run(build_command(lang, sigra, str(src), str(out)), capture_output=True, text=True)
    tests = json.loads((TASKS / task / "tests.json").read_text())
    passed = 0
    if b.returncode == 0:
        for t in tests:
            try:
                p = subprocess.run(run_command(lang, str(src), str(out)), input=t["input"], capture_output=True, text=True, timeout=10)
                if p.returncode == 0 and p.stdout == t["output"]:
                    passed += 1
            except subprocess.TimeoutExpired:
                pass
    return b.returncode == 0, passed, len(tests)


def read_checks(ws):
    log = ws / ".bench" / "checks.jsonl"
    if not log.exists():
        return []
    return [json.loads(line) for line in log.read_text().splitlines() if line.strip()]


def read_usage(ws):
    try:
        u = json.loads((ws / ".bench" / "usage.json").read_text())
        return int(u.get("input_tokens", 0)), int(u.get("output_tokens", 0))
    except (OSError, ValueError, TypeError, AttributeError):
        return None


def available(lang, sigra):
    if lang == "sigra":
        return Path(sigra).exists()
    return shutil.which(LANGS[lang]["tool"]) is not None


def pct(a, b):
    return "-" if b == 0 else f"{100 * a / b:.0f}%"


def summarize(results, langs):
    rows = ["| | " + " | ".join(LANGS[l]["name"] for l in langs) + " |", "|---|" + "---|" * len(langs)]

    def row(label, fn):
        rows.append(f"| {label} | " + " | ".join(fn([r for r in results if r["lang"] == l]) for l in langs) + " |")

    row("compiles", lambda rs: pct(sum(r["compiled"] for r in rs), len(rs)))
    row("hidden tests passed", lambda rs: pct(sum(r["passed"] for r in rs), sum(r["total"] for r in rs)))
    row("tasks solved (all hidden tests)", lambda rs: f"{sum(r['solved'] for r in rs)} / {len(rs)}")
    row("no-change tasks left unchanged", lambda rs: f"{sum(not r['changed'] for r in rs if r['kind'] == 'no-change')} / {sum(r['kind'] == 'no-change' for r in rs)}")
    row("check runs per task", lambda rs: f"{sum(r['checks'] for r in rs) / max(1, len(rs)):.1f}")
    row("failed check runs per task (repair rounds)", lambda rs: f"{sum(r['failed_checks'] for r in rs) / max(1, len(rs)):.1f}")
    row("first check compiled", lambda rs: pct(sum(r["first_check_compiled"] is True for r in rs), sum(r["first_check_compiled"] is not None for r in rs)))

    def tokens(rs):
        u = [r["tokens"] for r in rs if r["tokens"] is not None]
        if not u:
            return "-"
        return f"{sum(i for i, _ in u) // len(u):,} in / {sum(o for _, o in u) // len(u):,} out"

    row("tokens per task", tokens)
    row("agent errors", lambda rs: str(sum(r["error"] is not None for r in rs)))
    return "\n".join(rows)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--agent", default="reference")
    ap.add_argument("--lang", default="sigra,rust,cpp,python")
    ap.add_argument("--only", default="")
    ap.add_argument("--sigra", default=str(ROOT / "compiler/target/release/sigra"))
    ap.add_argument("--timeout", type=int, default=1200, help="seconds an agent may take per task")
    ap.add_argument("--out", default="", help="also write the summary and per-task results to this Markdown file")
    ap.add_argument("--validate", action="store_true", help="exit with status 1 unless the results are what the reference or nothing agent must get")
    args = ap.parse_args()

    langs = args.lang.split(",")
    for l in langs:
        if l not in LANGS:
            sys.exit(f"unknown language `{l}`: use {', '.join(LANGS)}")
    sigra = str(Path(args.sigra).resolve())
    missing = [l for l in langs if not available(l, sigra)]
    if missing:
        sys.exit(f"toolchain not found for: {', '.join(missing)}")

    stamp = time.strftime("%Y%m%d-%H%M%S")
    run_dir = OUT / f"{stamp}-{args.agent.split(':')[0]}"
    results = []
    for task in task_list(args.only):
        for lang in langs:
            ws = run_dir / f"{task}-{lang}"
            spec = make_workspace(ws, task, lang, sigra)
            before = (ws / LANGS[lang]["file"]).read_bytes()
            seconds, error = run_agent(args.agent, ws, task, lang, sigra, args.timeout)
            after = (ws / LANGS[lang]["file"]).read_bytes() if (ws / LANGS[lang]["file"]).exists() else b""
            compiled, passed, total = evaluate(ws, task, lang, sigra, run_dir / "eval" / f"{task}-{lang}")
            checks = read_checks(ws)
            r = {
                "task": task, "lang": lang, "kind": spec["kind"], "compiled": compiled, "passed": passed, "total": total,
                "solved": compiled and passed == total, "changed": after != before, "checks": len(checks),
                "failed_checks": sum(1 for c in checks if not (c["compiled"] and c["passed"] == c["total"])),
                "first_check_compiled": checks[0]["compiled"] if checks else None,
                "tokens": read_usage(ws), "seconds": round(seconds, 1), "error": error,
            }
            results.append(r)
            print(f"{task:14} {lang:7} {'built' if compiled else 'NO BUILD':8} {passed:3}/{total:<3} changed={str(r['changed']).lower():5} checks={r['checks']} {error or ''}", flush=True)

    (run_dir / "results.json").write_text(json.dumps(results, indent=1) + "\n")
    summary = summarize(results, langs)
    print(f"\nagent: {args.agent}\n\n{summary}\n\nworkspaces and results.json: {run_dir}")
    if args.out:
        detail = ["| task | kind | language | builds | hidden tests | changed | check runs | failed | tokens in/out | seconds |", "|---|---|---|---|---|---|---|---|---|---|"]
        for r in results:
            tok = "-" if r["tokens"] is None else f"{r['tokens'][0]:,} / {r['tokens'][1]:,}"
            detail.append(f"| {r['task']} | {r['kind']} | {LANGS[r['lang']]['name']} | {'yes' if r['compiled'] else 'no'} | {r['passed']}/{r['total']} | {'yes' if r['changed'] else 'no'} | {r['checks']} | {r['failed_checks']} | {tok} | {r['seconds']} |")
        Path(args.out).write_text(f"# Agent benchmark: `{args.agent}`\n\n{time.strftime('%Y-%m-%d')}\n\n{summary}\n\n{chr(10).join(detail)}\n")

    if args.validate:
        bad = []
        for r in results:
            if args.agent == "reference" and not (r["solved"] and (r["kind"] != "no-change" or not r["changed"])):
                bad.append(r)
            if args.agent == "nothing" and (r["changed"] or not r["compiled"] or r["solved"] != (r["kind"] == "no-change")):
                bad.append(r)
        for r in bad:
            print(f"validate: unexpected result for {r['task']} in {r['lang']}: {r}", file=sys.stderr)
        sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
