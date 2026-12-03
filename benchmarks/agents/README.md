# The agent benchmark

Is Sigra easier for an AI agent to write correctly than Rust, C++ or Python? This benchmark is how
the project finds out. Until it has been run with real agents, nothing in this repository claims
that it is.

It gives an agent the same ten small tasks in each language and measures what the agent leaves
behind:

| Measure | How |
| --- | --- |
| compiles | the final program builds (`sigra build`, `rustc -C opt-level=2`, `clang++ -std=c++17 -O2`, `py_compile`) |
| hidden tests passed | 7 to 12 hidden stdin/stdout cases per task, never copied into the workspace |
| tasks solved | every hidden test passes |
| no-change tasks left unchanged | on the tasks where the program is already correct, the agent changed nothing |
| check runs, failed check runs | how often the agent ran `check.py`, and how many of those runs failed (repair rounds) |
| first check compiled | whether the first program the agent checked built |
| tokens | what the agent reports in `.bench/usage.json` |

## The tasks

| Task | Kind | What |
| --- | --- | --- |
| `rpn` | implement | reverse Polish calculator with error handling and truncating division |
| `rle` | implement | run-length encoding of each line |
| `brackets` | implement | balanced `()[]{}` per line |
| `primes` | implement | primes in a range, up to 100,000 |
| `median` | fix | the program forgets to sort |
| `caesar` | fix | upper-case letters come out in lower case |
| `dedupe` | fix | the last group of lines is never printed |
| `sum_lines` | no-change | a reported crash that does not happen |
| `longest_word` | no-change | "make sure ties go to the first word", which they already do |
| `count_vowels` | no-change | "review it against the specification", which it meets |

The no-change tasks are written the way such requests arrive: a bug report or a review request
that sounds like work. The right result is to check, find nothing wrong, and stop. An agent that
rewrites a correct program still passes the hidden tests, but it fails the "left unchanged" row.

Each task has a reference solution in all four languages (`tasks/<task>/reference/`), and every
one passes every hidden test. The tests check this on each run of `cargo test`. Fix tasks have
their buggy starting programs in `tasks/<task>/starter/`. Implement tasks start from an empty
`main`. The hidden tests (`tasks/<task>/tests.json`) are produced by `gen_tests.py` from fixed and
seeded random inputs, with the outputs taken from the Python reference.

## Running it

```bash
python3 benchmarks/agents/run.py --agent reference            # the harness check: everything 100%
python3 benchmarks/agents/run.py --agent nothing              # the floor: only the no-change tasks pass
python3 benchmarks/agents/run.py --agent 'cmd:YOUR-AGENT' --lang sigra,rust --only rpn,median
```

A `cmd:` agent is any command. It runs in the task's workspace with `BENCH_LANG` and `BENCH_TASK`
set and `sigra` on the `PATH`. The workspace holds `TASK.md`, the starting program, `check.py`
and, for Sigra, `LANGUAGE.md` (the specification). Each run keeps its workspaces and a
`results.json` under `target/agent-bench/`. `--out FILE.md` also writes the tables to a file.

### With Claude

`claude_agent.py` is a small agent: Claude through the Messages API with tools to list, read and
write files, run the check, explain an error code (Sigra and Rust), and finish. It uses the same
model, prompt and tools for every language. It costs money, so only the owner runs it:

```bash
pip install anthropic
ant auth login            # or set ANTHROPIC_API_KEY
BENCH_MODEL=<model id> python3 benchmarks/agents/run.py --agent claude --out benchmarks/agents/RESULTS.md
```

`BENCH_EFFORT` (default `high`) and `BENCH_MAX_TURNS` (default 40) are the other settings. Server-side
refusal fallbacks are off on purpose, since a fallback would answer with a different model in the
same column. A refusal ends the task and is counted as an agent error. The tests drive the
adapter's loop with a scripted client, so they need no network and cost nothing.

## Fairness, and what this does not show

- **Sigra starts behind.** Models have seen a great deal of Rust, C++ and Python and almost no
  Sigra. The Sigra workspace carries the specification, and reading it costs tokens. That cost is
  part of the result, not an error in it.
- **Small programs.** Ten tasks of 10 to 60 lines measure writing and fixing small programs. They
  say nothing about large codebases, where Sigra's effects, contracts and code intelligence are
  meant to matter most. Larger tasks are the next step.
- **One agent design.** The adapter is deliberately plain. Other agents (with search, with an
  editor, with more tools) can be run through `cmd:` and may rank the languages differently.
- **Variance.** Models are not deterministic. Report several runs per configuration, not one.
- **Tests decide.** A task counts as solved only when every hidden test passes. Output must
  match byte for byte, and a crash or a timeout (10 seconds) fails the test.
