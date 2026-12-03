# Copyright (c) 2026 Jahf Mark Aldonza
# SPDX-License-Identifier: Apache-2.0
"""Tests of the agent benchmark: every reference solution passes its hidden tests in every
language, the floor agent passes only the no-change tasks, and the Claude adapter's loop works
against a scripted client (no network, no cost).

    python3 benchmarks/agents/test_agents.py            # SIGRA=path/to/sigra to choose the compiler
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import claude_agent  # noqa: E402
import run as bench  # noqa: E402

SIGRA = os.environ.get("SIGRA", str(ROOT / "compiler/target/release/sigra"))


def langs():
    return ",".join(l for l in bench.LANGS if bench.available(l, SIGRA))


class Harness(unittest.TestCase):
    def bench(self, agent):
        p = subprocess.run([sys.executable, str(HERE / "run.py"), "--agent", agent, "--lang", langs(), "--sigra", SIGRA, "--validate"], capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
        return p.stdout

    def test_every_reference_solution_passes_every_hidden_test(self):
        out = self.bench("reference")
        self.assertIn("| tasks solved (all hidden tests) | 10 / 10 |", out)

    def test_changing_nothing_passes_only_the_no_change_tasks(self):
        self.bench("nothing")

    def test_tasks_are_complete(self):
        kinds = {}
        for t in sorted(bench.TASKS.iterdir()):
            spec = json.loads((t / "task.json").read_text())
            kinds.setdefault(spec["kind"], []).append(t.name)
            self.assertGreaterEqual(len(json.loads((t / "tests.json").read_text())), 7, t.name)
            for lang, info in bench.LANGS.items():
                self.assertTrue((t / "reference" / info["file"]).exists(), f"{t.name} {lang}")
                if spec["kind"] == "fix":
                    starter = (t / "starter" / info["file"]).read_text()
                    self.assertNotEqual(starter, (t / "reference" / info["file"]).read_text(), f"{t.name} {lang}")
        self.assertEqual(sorted(kinds), ["fix", "implement", "no-change"])
        self.assertGreaterEqual(len(kinds["no-change"]), 3)

    def test_the_check_script_logs_every_run(self):
        ws = Path(tempfile.mkdtemp(prefix="agent-bench-test-"))
        try:
            bench.make_workspace(ws, "median", "python", SIGRA)
            self.assertFalse((ws / "tests.json").exists())
            self.assertIn("3 of 3 examples pass", subprocess.run([sys.executable, "check.py"], cwd=ws, capture_output=True, text=True).stdout)
            (ws / "main.py").write_text("print(\n")
            p = subprocess.run([sys.executable, "check.py"], cwd=ws, capture_output=True, text=True)
            self.assertEqual(p.returncode, 1)
            self.assertIn("does not build", p.stdout)
            log = [json.loads(l) for l in (ws / ".bench/checks.jsonl").read_text().splitlines()]
            self.assertEqual([(r["compiled"], r["passed"]) for r in log], [(True, 3), (False, 0)])
        finally:
            shutil.rmtree(ws)


def block(**kw):
    return SimpleNamespace(**kw)


class ScriptedClient:
    """Stands in for anthropic.Anthropic(): returns the scripted responses in order and records
    the requests."""

    def __init__(self, script):
        self.script = list(script)
        self.requests = []
        self.messages = self

    def create(self, **kw):
        self.requests.append({**kw, "messages": list(kw["messages"])})
        content, stop = self.script.pop(0)
        return SimpleNamespace(content=content, stop_reason=stop, usage=SimpleNamespace(input_tokens=100, output_tokens=10, cache_read_input_tokens=50, cache_creation_input_tokens=0))


class ClaudeAdapter(unittest.TestCase):
    def setUp(self):
        self.ws_dir = Path(tempfile.mkdtemp(prefix="agent-bench-test-"))
        bench.make_workspace(self.ws_dir, "dedupe", "python", SIGRA)
        self.ws = claude_agent.Workspace(self.ws_dir, "python")

    def tearDown(self):
        shutil.rmtree(self.ws_dir)

    def test_the_loop_runs_tools_and_counts_tokens(self):
        fixed = (bench.TASKS / "dedupe/reference/main.py").read_text()
        client = ScriptedClient([
            ([block(type="text", text="Reading."), block(type="tool_use", id="1", name="read_file", input={"path": "TASK.md"}), block(type="tool_use", id="2", name="read_file", input={"path": "../secret"})], "tool_use"),
            ([block(type="tool_use", id="3", name="write_file", input={"path": "main.py", "content": fixed}), block(type="tool_use", id="4", name="run_check", input={})], "tool_use"),
            ([block(type="tool_use", id="5", name="write_file", input={"path": "main.py"})], "tool_use"),
            ([block(type="tool_use", id="6", name="finish", input={"summary": "Printed the last group."})], "tool_use"),
        ])
        usage, transcript, stop = claude_agent.run(client, self.ws, "model-under-test", "high", 10, log=lambda _: None)
        self.assertEqual(stop, "finish")
        self.assertEqual(usage["turns"], 4)
        self.assertEqual((usage["input_tokens"], usage["output_tokens"], usage["input_tokens_total"]), (400, 40, 600))
        self.assertEqual((self.ws_dir / "main.py").read_text(), fixed)
        # results go back in one user message per turn, matched by id; errors are marked
        second = client.requests[1]["messages"][-1]["content"]
        self.assertEqual([r["tool_use_id"] for r in second], ["1", "2"])
        self.assertIn("# Collapse repeated lines", second[0]["content"])
        self.assertTrue(second[1]["is_error"])
        self.assertIn("outside the workspace", second[1]["content"])
        self.assertIn("2 of 2 examples pass", client.requests[2]["messages"][-1]["content"][1]["content"])
        self.assertIn("invalid input", client.requests[3]["messages"][-1]["content"][0]["content"])
        self.assertEqual([t.get("tool") for t in transcript], [None, "read_file", "read_file", "write_file", "run_check", "write_file", "finish"])
        # every request carries the same tools and system prompt, and the history only grows
        self.assertEqual(len({json.dumps(r["tools"]) for r in client.requests}), 1)
        for a, b in zip(client.requests, client.requests[1:]):
            self.assertEqual(b["messages"][:len(a["messages"])], a["messages"])

    def test_the_bench_directory_is_off_limits(self):
        text, is_error, _ = self.ws.run("write_file", {"path": ".bench/usage.json", "content": "{}"})
        self.assertTrue(is_error)
        self.assertNotIn(".bench", self.ws.run("list_files", {})[0])

    def test_a_refusal_ends_the_task(self):
        client = ScriptedClient([([], "refusal")])
        _, _, stop = claude_agent.run(client, self.ws, "model-under-test", "high", 10, log=lambda _: None)
        self.assertEqual(stop, "refusal")

    def test_explain_is_offered_where_the_compiler_has_it(self):
        names = lambda lang: [t["name"] for t in claude_agent.tool_defs(lang)]
        self.assertIn("explain", names("sigra"))
        self.assertIn("explain", names("rust"))
        self.assertNotIn("explain", names("python"))


if __name__ == "__main__":
    unittest.main()
