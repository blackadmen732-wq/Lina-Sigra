#!/usr/bin/env python3
"""Reproducible geometry buffer benchmark; no GPU/frame-rate claim."""
import argparse
import json
import os
from pathlib import Path
import platform
import random
import statistics
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parent
EXPECTED = "2547499945.438"

def main():
    p = argparse.ArgumentParser()
    p.add_argument("--sigra", required=True, type=Path)
    p.add_argument("--baseline", type=Path)
    p.add_argument("--runs", type=int, default=15)
    a = p.parse_args()
    if a.runs < 3:
        p.error("at least three runs")
    env = dict(os.environ, SIGRA_NO_CACHE="1")
    with tempfile.TemporaryDirectory(prefix="sigra-velocity-") as tmp:
        d = Path(tmp)
        builds = {"sigra": [str(a.sigra.resolve()), "build", str(ROOT / "geometry/main.sg"), "-o", str(d / "sigra")],
                  "rust_checked": ["rustc", "-C", "opt-level=2", "-C", "overflow-checks=on", str(ROOT / "geometry/main.rs"), "-o", str(d / "rust_checked")]}
        if a.baseline:
            builds["sigra_baseline"] = [str(a.baseline.resolve()), "build", str(ROOT / "geometry/main.sg"), "-o", str(d / "sigra_baseline")]
        subprocess.run(["clang", "-O2", str(ROOT / "measure.c"), "-o", str(d / "measure")], check=True)
        rows = {}
        for name, cmd in builds.items():
            t = time.perf_counter()
            subprocess.run(cmd, check=True, env=env, capture_output=True, timeout=120)
            rows[name] = {"compile_ms": round((time.perf_counter()-t)*1000, 3),
                          "executable_bytes": (d / name).stat().st_size,
                          "samples_ms": [], "rss_kib": []}
        def run(name, record):
            t = time.perf_counter()
            r = subprocess.run([str(d / "measure"), str(d / name)], capture_output=True, text=True, check=True, timeout=30)
            elapsed = (time.perf_counter()-t)*1000
            if r.stdout.strip() != EXPECTED:
                raise RuntimeError(f"{name}: wrong checksum {r.stdout!r}")
            rss = next(int(l.split("=")[1]) for l in r.stderr.splitlines() if l.startswith("maxrss_kib="))
            if record:
                rows[name]["samples_ms"].append(round(elapsed, 3))
                rows[name]["rss_kib"].append(rss)
        rng = random.Random(42)
        for name in builds:
            run(name, False)
        order = list(builds)
        for _ in range(a.runs):
            rng.shuffle(order)
            for name in order:
                run(name, True)
        for row in rows.values():
            row["median_ms"] = statistics.median(row["samples_ms"])
            row["median_rss_kib"] = statistics.median(row["rss_kib"])
        print(json.dumps({"workload": "2 million f64 vertices: allocate, append, transform, checksum",
                          "scope": "CPU geometry, not GPU rendering", "checksum": EXPECTED,
                          "system": platform.platform(), "cpu": next((l.split(":",1)[1].strip() for l in Path("/proc/cpuinfo").read_text().splitlines() if l.startswith("model name")), "unknown") if Path("/proc/cpuinfo").exists() else platform.processor(),
                          "rust": subprocess.check_output(["rustc","--version"],text=True).strip(),
                          "clang": subprocess.check_output(["clang","--version"],text=True).splitlines()[0],
                          "runs": a.runs, "results": rows}, indent=2))

if __name__ == "__main__":
    main()
