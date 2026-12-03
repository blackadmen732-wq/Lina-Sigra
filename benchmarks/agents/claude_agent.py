#!/usr/bin/env python3
# Copyright (c) 2026 Jahf Mark Aldonza
# SPDX-License-Identifier: Apache-2.0
"""A small coding agent for the agent benchmark: Claude through the Messages API, with tools to
list, read and write files in the workspace, run the check, and (for Sigra and Rust) explain an
error code.

run.py starts it in a task's workspace. It needs the anthropic package (pip install anthropic)
and credentials (`ant auth login`, or ANTHROPIC_API_KEY). Every run costs money, so nothing in
the repository runs it; the owner does:

    python3 benchmarks/agents/run.py --agent claude --out benchmarks/agents/RESULTS-claude.md

Settings (environment variables): BENCH_MODEL, the model to measure (required: the owner chooses
it, and it is recorded with the results), BENCH_EFFORT (default high), BENCH_MAX_TURNS (default 40).

The same model, prompt and tools are used for every language, so the languages are compared and
not the agents. No server-side refusal fallback is enabled: a fallback would answer with another
model and mix two models into one column. A refusal ends the task and is recorded.

It writes .bench/usage.json (tokens) and .bench/transcript.json (the tool calls and the model's
text, without thinking) in the workspace.
"""
import json
import os
import subprocess
import sys
from pathlib import Path

SYSTEM = """You are a careful software engineer working in a small directory that holds one program and a task description, TASK.md. Use the tools to read the task and the program, make the changes the task needs, and run the check to build the program and run it on the examples. The program is also tested on inputs you cannot see, so make it correct for every input the task allows, not only for the examples. Change only what the task needs: if the program already does what the task asks, leave it unchanged and say so. When you are done, call `finish`."""

READ_LIMIT = 400_000


def tool_defs(lang):
    tools = [
        {"name": "list_files", "description": "List the files in the workspace.", "input_schema": {"type": "object", "properties": {}, "additionalProperties": False}},
        {"name": "read_file", "description": "Read a file in the workspace. Large files can be read in parts with offset and limit, counted in lines.", "input_schema": {"type": "object", "properties": {"path": {"type": "string"}, "offset": {"type": "integer"}, "limit": {"type": "integer"}}, "required": ["path"], "additionalProperties": False}},
        {"name": "write_file", "description": "Create or replace a file in the workspace with the given content.", "input_schema": {"type": "object", "properties": {"path": {"type": "string"}, "content": {"type": "string"}}, "required": ["path", "content"], "additionalProperties": False}},
        {"name": "run_check", "description": "Build the program and run it on the examples in TASK.md. Returns the compiler's errors or each example's result.", "input_schema": {"type": "object", "properties": {}, "additionalProperties": False}},
        {"name": "finish", "description": "Stop working. Say in one or two sentences what you changed, or that nothing needed changing.", "input_schema": {"type": "object", "properties": {"summary": {"type": "string"}}, "required": ["summary"], "additionalProperties": False}},
    ]
    if lang in ("sigra", "rust"):
        tools.insert(4, {"name": "explain", "description": "Explain a compiler error code, such as E0601 (Sigra) or E0382 (Rust).", "input_schema": {"type": "object", "properties": {"code": {"type": "string"}}, "required": ["code"], "additionalProperties": False}})
    return tools


class Workspace:
    def __init__(self, root, lang):
        self.root = Path(root).resolve()
        self.lang = lang

    def path(self, name):
        p = (self.root / name).resolve()
        if p != self.root and self.root not in p.parents:
            raise ValueError(f"`{name}` is outside the workspace")
        if ".bench" in p.relative_to(self.root).parts:
            raise ValueError("the .bench directory belongs to the benchmark")
        return p

    def run(self, name, args):
        """Run one tool. Returns (text, is_error, finished)."""
        try:
            if name == "list_files":
                files = sorted(str(p.relative_to(self.root)) for p in self.root.rglob("*") if p.is_file() and ".bench" not in p.relative_to(self.root).parts)
                return "\n".join(files), False, False
            if name == "read_file":
                text = self.path(args["path"]).read_text(errors="replace")
                lines = text.splitlines(keepends=True)
                offset = max(0, int(args.get("offset") or 0))
                limit = args.get("limit")
                part = "".join(lines[offset:offset + int(limit)] if limit else lines[offset:])
                if len(part) > READ_LIMIT:
                    part = part[:READ_LIMIT] + f"\n[cut at {READ_LIMIT} characters: read the rest with offset and limit]"
                return part, False, False
            if name == "write_file":
                p = self.path(args["path"])
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(args["content"])
                return f"wrote {len(args['content'])} characters to {args['path']}", False, False
            if name == "run_check":
                p = subprocess.run([sys.executable, "check.py"], cwd=self.root, capture_output=True, text=True, timeout=300)
                return (p.stdout + p.stderr)[-20000:], False, False
            if name == "explain":
                code = str(args["code"]).strip()
                if not (code[:1] == "E" and code[1:].isdigit()):
                    return "an error code looks like E0601", True, False
                cmd = ["sigra", "explain", code] if self.lang == "sigra" else ["rustc", "--explain", code]
                p = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
                return (p.stdout + p.stderr)[-20000:], p.returncode != 0, False
            if name == "finish":
                return "finished", False, True
            return f"unknown tool `{name}`", True, False
        except (OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired) as e:
            return f"error: {e}", True, False


def valid_input(name, args, tools):
    """Check a tool input against the tool's schema: required fields and their types."""
    schema = next((t["input_schema"] for t in tools if t["name"] == name), None)
    if schema is None or not isinstance(args, dict):
        return False
    types = {"string": str, "integer": int}
    for key in schema.get("required", []):
        if key not in args:
            return False
    for key, value in args.items():
        prop = schema["properties"].get(key)
        if prop is None or not isinstance(value, types[prop["type"]]):
            return False
    return True


def run(client, ws, model, effort, max_turns, log=print):
    """The agent loop. Returns (usage, transcript, stop reason)."""
    tools = tool_defs(ws.lang)
    messages = [{"role": "user", "content": "Do the task described in TASK.md in this directory."}]
    usage = {"input_tokens": 0, "output_tokens": 0, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0, "turns": 0}
    transcript = []
    stop = "max_turns"
    for _ in range(max_turns):
        response = client.messages.create(
            model=model,
            max_tokens=16000,
            system=SYSTEM,
            tools=tools,
            messages=messages,
            thinking={"type": "adaptive"},
            output_config={"effort": effort},
            cache_control={"type": "ephemeral"},
        )
        u = response.usage
        usage["turns"] += 1
        for k in ("input_tokens", "output_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"):
            usage[k] += getattr(u, k, 0) or 0
        messages.append({"role": "assistant", "content": response.content})
        for block in response.content:
            if block.type == "text" and block.text.strip():
                transcript.append({"text": block.text})
                log(block.text)
        if response.stop_reason == "refusal":
            stop = "refusal"
            break
        if response.stop_reason == "pause_turn":
            continue
        calls = [b for b in response.content if b.type == "tool_use"]
        if not calls:
            stop = response.stop_reason or "end_turn"
            break
        results, finished = [], False
        for call in calls:
            if valid_input(call.name, call.input, tools):
                text, is_error, done = ws.run(call.name, call.input)
            else:
                text, is_error, done = f"invalid input for `{call.name}`", True, False
            finished = finished or done
            transcript.append({"tool": call.name, "input": {k: (v if len(str(v)) < 2000 else str(v)[:2000] + "...") for k, v in (call.input or {}).items()}, "error": is_error, "result": text[:2000]})
            results.append({"type": "tool_result", "tool_use_id": call.id, "content": text, "is_error": is_error})
        messages.append({"role": "user", "content": results})
        if finished:
            stop = "finish"
            break
    usage["input_tokens_total"] = usage["input_tokens"] + usage["cache_read_input_tokens"] + usage["cache_creation_input_tokens"]
    return usage, transcript, stop


def main():
    ws = Workspace(os.getcwd(), os.environ.get("BENCH_LANG", ""))
    model = os.environ.get("BENCH_MODEL", "")
    if not model:
        sys.exit("set BENCH_MODEL to the id of the model to measure")
    effort = os.environ.get("BENCH_EFFORT", "high")
    max_turns = int(os.environ.get("BENCH_MAX_TURNS", "40"))
    try:
        import anthropic
    except ImportError:
        sys.exit("claude_agent.py needs the anthropic package: pip install anthropic")
    usage, transcript, stop = run(anthropic.Anthropic(), ws, model, effort, max_turns)
    bench = Path(".bench")
    bench.mkdir(exist_ok=True)
    # run.py counts input as everything the model read: uncached, cache writes and cache reads
    (bench / "usage.json").write_text(json.dumps({**usage, "input_tokens": usage["input_tokens_total"], "uncached_input_tokens": usage["input_tokens"], "model": model, "effort": effort, "stop": stop}, indent=1) + "\n")
    (bench / "transcript.json").write_text(json.dumps(transcript, indent=1) + "\n")
    sys.exit(0 if stop in ("finish", "end_turn") else 1)


if __name__ == "__main__":
    main()
