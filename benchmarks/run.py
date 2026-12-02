#!/usr/bin/env python3
# Copyright (c) 2026 Jahf Mark Aldonza
# SPDX-License-Identifier: Apache-2.0
"""The Sigra benchmark lab.

Builds every benchmark in every language, checks that all versions print exactly the same
output, then measures compile time, executable size, run time (median of N runs) and peak
memory (maximum resident set size of the process). Results go to stdout and RESULTS.md.

    python3 benchmarks/run.py                 # all benchmarks, 5 runs each
    python3 benchmarks/run.py --runs 1 --only fib,sieve

Settings, chosen to be comparable:
  sigra         sigra build (Sigra IR -> LLVM IR -> clang -O2); overflow and bounds always checked
  rust          rustc -C opt-level=2 (release-mode defaults: no integer overflow checks)
  rust-checked  rustc -C opt-level=2 -C overflow-checks=on (closest to Sigra's checked arithmetic)
  cpp           clang++ -O2 -ffp-contract=off (no checks)
  go            go build (bounds checks, no overflow checks)
  python        python3 (CPython)
"""
import argparse
import os
import platform
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BENCH = ROOT / "benchmarks"
BUILD = ROOT / "target" / "bench"
BENCHMARKS = ["fib", "sieve", "nbody", "binary_trees", "strings", "sort", "matmul"]


def sigra_bin():
    for p in [ROOT / "compiler/target/release/sigra"]:
        if p.exists():
            return str(p)
    sys.exit("build the compiler first: (cd compiler && cargo build --release)")


def languages(sigra):
    return {
        "sigra": ("main.sg", lambda src, out: [sigra, "build", "-o", out, src]),
        "rust": ("main.rs", lambda src, out: ["rustc", "-C", "opt-level=2", "-o", out, src]),
        "rust-checked": ("main.rs", lambda src, out: ["rustc", "-C", "opt-level=2", "-C", "overflow-checks=on", "-o", out, src]),
        "cpp": ("main.cpp", lambda src, out: ["clang++", "-O2", "-ffp-contract=off", "-o", out, src]),
        "go": ("main.go", lambda src, out: ["go", "build", "-o", out, src]),
        "python": ("main.py", None),
    }


_MEASURE = None


def measure_helper():
    global _MEASURE
    if _MEASURE is None:
        out = BUILD / "measure"
        subprocess.run(["clang", "-O2", "-o", str(out), str(BENCH / "measure.c")], check=True)
        _MEASURE = str(out)
    return _MEASURE


def run_measured(cmd):
    """Run a command; return (stdout, wall seconds, peak RSS in KiB, exit status)."""
    start = time.perf_counter()
    p = subprocess.run([measure_helper()] + cmd, capture_output=True)
    elapsed = time.perf_counter() - start
    rss = 0
    for line in p.stderr.decode(errors="replace").splitlines():
        if line.startswith("maxrss_kib="):
            rss = int(line.split("=", 1)[1])
    return p.stdout.decode(), elapsed, rss, p.returncode


def tool_version(cmd):
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=30)
        return (out.stdout or out.stderr).strip().splitlines()[0]
    except Exception:
        return "not found"


def machine():
    cpu = "unknown"
    try:
        for line in open("/proc/cpuinfo"):
            if line.startswith("model name"):
                cpu = line.split(":", 1)[1].strip()
                break
    except OSError:
        pass
    return f"{cpu}, {os.cpu_count()} logical CPUs, {platform.system()} {platform.release()}"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--only", default="")
    ap.add_argument("--langs", default="")
    ap.add_argument("--no-write", action="store_true")
    args = ap.parse_args()
    sigra = sigra_bin()
    langs = languages(sigra)
    if args.langs:
        langs = {k: v for k, v in langs.items() if k in args.langs.split(",")}
    benches = [b for b in BENCHMARKS if not args.only or b in args.only.split(",")]
    BUILD.mkdir(parents=True, exist_ok=True)
    results = {}
    for b in benches:
        results[b] = {}
        reference = None
        for lang, (src_name, build) in langs.items():
            src = BENCH / b / src_name
            if not src.exists():
                continue
            row = {}
            if build is None:
                cmd = [sys.executable, str(src)]
                row["compile"] = None
                row["size"] = None
            else:
                out = str(BUILD / f"{b}-{lang}")
                t0 = time.perf_counter()
                # build time means a real compile: Sigra's build cache would skip clang
                env = dict(os.environ, SIGRA_NO_CACHE="1")
                p = subprocess.run(build(str(src), out), capture_output=True, text=True, env=env)
                row["compile"] = time.perf_counter() - t0
                if p.returncode != 0:
                    row["error"] = "build failed: " + (p.stderr.strip().splitlines() or ["?"])[-1]
                    results[b][lang] = row
                    print(f"{b:13} {lang:13} BUILD FAILED\n{p.stderr}", flush=True)
                    continue
                row["size"] = os.path.getsize(out)
                cmd = [out]
            times, rss = [], []
            output = None
            for _ in range(args.runs):
                o, t, m, code = run_measured(cmd)
                if code != 0:
                    row["error"] = f"exit status {code}"
                    break
                output = o
                times.append(t)
                rss.append(m)
            if "error" in row:
                results[b][lang] = row
                print(f"{b:13} {lang:13} FAILED ({row['error']})", flush=True)
                continue
            if reference is None:
                reference = output
            row["output_ok"] = output == reference
            row["time"] = statistics.median(times)
            row["time_min"] = min(times)
            row["rss"] = max(rss)
            results[b][lang] = row
            ok = "" if row["output_ok"] else "  OUTPUT DIFFERS"
            comp = f"{row['compile']:.2f}s" if row["compile"] is not None else "-"
            size = f"{row['size'] // 1024} KiB" if row["size"] is not None else "-"
            print(f"{b:13} {lang:13} run {row['time']:.3f}s  rss {row['rss'] // 1024} MiB  build {comp:>6}  size {size:>9}{ok}", flush=True)
    if not args.no_write:
        write_results(results, langs, args.runs)


def fmt_time(t):
    return f"{t * 1000:.0f} ms" if t < 10 else f"{t:.1f} s"


def write_results(results, langs, runs):
    lines = []
    lines.append("# Benchmark results\n")
    lines.append(f"Generated by `benchmarks/run.py` on {time.strftime('%Y-%m-%d')}. Median of {runs} runs, wall-clock time.\n")
    lines.append(f"- Machine: {machine()}")
    lines.append(f"- Sigra: {tool_version([sigra_bin(), '--version'])} (clang backend: {tool_version(['clang', '--version'])})")
    lines.append(f"- Rust: {tool_version(['rustc', '--version'])}")
    lines.append(f"- C++: {tool_version(['clang++', '--version'])}")
    lines.append(f"- Go: {tool_version(['go', 'version'])}")
    lines.append(f"- Python: {tool_version([sys.executable, '--version'])}")
    lines.append("")
    lines.append("Every program prints the same output in every language; the runner checks this before")
    lines.append("reporting a time. Sources are in `benchmarks/<name>/main.*`. The numbers come from one shared")
    lines.append("cloud machine: treat differences under about 10% as noise. Peak memory is measured by a small")
    lines.append("C helper (`measure.c`) around each run. Executable sizes are as each toolchain produces them by")
    lines.append("default: Rust binaries carry the standard library and symbols, Go binaries are statically linked,")
    lines.append("Sigra and C++ binaries link the system C (and C++) library dynamically. Go's first build fills its")
    lines.append("build cache; later builds reuse it, as Sigra reuses its cached runtime object.\n")
    order = [l for l in ["sigra", "rust", "rust-checked", "cpp", "go", "python"] if l in langs]
    lines.append("## Run time (lower is better)\n")
    lines.append("| benchmark | " + " | ".join(order) + " | Sigra vs C++ | Sigra vs Rust (checked) |")
    lines.append("|---|" + "---:|" * len(order) + "---:|---:|")
    for b, row in results.items():
        cells = []
        for l in order:
            r = row.get(l)
            if not r:
                cells.append("-")
            elif "error" in r:
                cells.append("failed")
            else:
                cells.append(fmt_time(r["time"]) + ("" if r.get("output_ok", True) else " (wrong output)"))
        def ratio(a, c):
            ra, rc = row.get(a), row.get(c)
            if ra and rc and "time" in ra and "time" in rc and rc["time"] > 0:
                return f"{ra['time'] / rc['time']:.2f}x"
            return "-"
        lines.append(f"| {b} | " + " | ".join(cells) + f" | {ratio('sigra', 'cpp')} | {ratio('sigra', 'rust-checked')} |")
    lines.append("\n## Peak memory (maximum resident set size)\n")
    lines.append("| benchmark | " + " | ".join(order) + " |")
    lines.append("|---|" + "---:|" * len(order))
    for b, row in results.items():
        cells = [(f"{row[l]['rss'] / 1024:.1f} MiB" if l in row and "rss" in row[l] else "-") for l in order]
        lines.append(f"| {b} | " + " | ".join(cells) + " |")
    lines.append("\n## Build time and executable size\n")
    built = [l for l in order if l != "python"]
    lines.append("| benchmark | " + " | ".join(f"{l} build" for l in built) + " | " + " | ".join(f"{l} size" for l in built) + " |")
    lines.append("|---|" + "---:|" * (2 * len(built)))
    for b, row in results.items():
        bt = [(f"{row[l]['compile']:.2f} s" if l in row and row[l].get("compile") is not None else "-") for l in built]
        sz = [(f"{row[l]['size'] / 1024:.0f} KiB" if l in row and row[l].get("size") is not None else "-") for l in built]
        lines.append(f"| {b} | " + " | ".join(bt) + " | " + " | ".join(sz) + " |")
    (BENCH / "RESULTS.md").write_text("\n".join(lines) + "\n")
    print(f"\nwrote {BENCH / 'RESULTS.md'}")


if __name__ == "__main__":
    main()
