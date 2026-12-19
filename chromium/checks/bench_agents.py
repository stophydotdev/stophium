#!/usr/bin/env python3
"""Runs the same Claude model through the 20 tasks in bench_tasks.py with three browsers: stophium
and Vercel's agent-browser, each as a command-line tool the model calls with argv arrays and taught
by its own shipped `skills get core`, and browser-use in its default setup (bench_browser_use.py).
Each run appends one JSON line: success, tokens, wall time and model cost. `report` sums them.

  uv run --with anthropic chromium/checks/bench_agents.py run --tool stophium \\
      --binary target/release/stophium --runs 3 --out bench.jsonl
  uv run --with anthropic chromium/checks/bench_agents.py run --tool agent-browser \\
      --binary agent-browser --runs 3 --out bench.jsonl
  /path/to/browser-use-venv/bin/python chromium/checks/bench_agents.py run --tool browser-use \\
      --runs 3 --out bench.jsonl
  python3 chromium/checks/bench_agents.py report bench.jsonl

ANTHROPIC_API_KEY must be set; it is never printed. `--label` names a build, such as `before`.
"""

import argparse
import json
import os
import subprocess
import sys
import time

from bench_tasks import TASKS, passed

MODEL = "claude-sonnet-5-5"
MAX_TURNS = 30
OUTPUT_CHARS = 40_000
# Dollars per million tokens: input, a cache write, a cache read, output.
PRICE = {"input": 2.00, "cache_write": 2.50, "cache_read": 0.10, "output": 10.00}
SYSTEM = """You do web tasks for the user with a browser you drive through the `browser` tool: \
each call runs the browser's command line with the argv array you give, and returns what it \
printed. Use only that tool. When the task is done, reply with FINAL: and the answer, and nothing \
after it. Here is the browser's own guide:

"""


def cost(usage):
    return sum(usage.get(kind, 0) * PRICE[kind] for kind in PRICE) / 1e6


def command_line(binary, session, argv):
    """Both CLIs take `--session` for a browser of the run's own."""
    return [binary, "--session", session, *argv]


def run_cli_task(binary, task, session):
    """One task with a command-line browser in a manual tool-use loop."""
    import anthropic

    client = anthropic.Anthropic()
    guide = subprocess.run([binary, "skills", "get", "core"], capture_output=True, text=True).stdout
    tool = {
        "name": "browser",
        "description": f"Run `{os.path.basename(binary)} <argv...>` and return its output.",
        "input_schema": {
            "type": "object",
            "properties": {"argv": {"type": "array", "items": {"type": "string"}}},
            "required": ["argv"],
            "additionalProperties": False,
        },
    }
    messages = [{"role": "user", "content": task[2]}]
    usage = {kind: 0 for kind in PRICE}
    calls, answer = 0, ""
    for _ in range(MAX_TURNS):
        reply = client.messages.create(
            model=MODEL, max_tokens=16_000, system=SYSTEM + guide, tools=[tool],
            messages=messages, cache_control={"type": "ephemeral"})
        usage["input"] += reply.usage.input_tokens
        usage["cache_write"] += reply.usage.cache_creation_input_tokens or 0
        usage["cache_read"] += reply.usage.cache_read_input_tokens or 0
        usage["output"] += reply.usage.output_tokens
        messages.append({"role": "assistant", "content": reply.content})
        texts = [block.text for block in reply.content if block.type == "text"]
        uses = [block for block in reply.content if block.type == "tool_use"]
        if not uses:
            answer = "\n".join(texts)
            break
        results = []
        for use in uses:
            calls += 1
            argv = use.input.get("argv") if isinstance(use.input, dict) else None
            argv = [str(word) for word in argv] if isinstance(argv, list) else []
            done = subprocess.run(command_line(binary, session, argv), capture_output=True,
                                  text=True, timeout=180)
            output = (done.stdout + done.stderr)[:OUTPUT_CHARS]
            results.append({"type": "tool_result", "tool_use_id": use.id, "content": output,
                            "is_error": done.returncode != 0})
        messages.append({"role": "user", "content": results})
    subprocess.run(command_line(binary, session, ["close"]), capture_output=True)
    return answer, usage, calls


def run_task(args, task, number):
    session = f"bench{os.getpid()}x{number}"
    started = time.monotonic()
    try:
        if args.tool == "browser-use":
            from bench_browser_use import run as browser_use

            answer, usage, calls = browser_use(task[2], MODEL, MAX_TURNS)
        else:
            answer, usage, calls = run_cli_task(args.binary, task, session)
        error = None
    except Exception as failure:  # noqa: BLE001 - a crashed run is a failed task, recorded
        answer, usage, calls, error = "", {kind: 0 for kind in PRICE}, 0, repr(failure)[:300]
    seconds = time.monotonic() - started
    return {
        "tool": args.label or args.tool, "task": task[1], "kind": task[0], "passed":
        passed(task, answer), "answer": answer[-400:], "usage": usage, "cost": cost(usage),
        "seconds": round(seconds, 1), "calls": calls, "error": error,
    }


def run(args):
    chosen = [task for task in TASKS if not args.tasks or task[1] in args.tasks.split(",")]
    with open(args.out, "a") as out:
        for round_ in range(args.runs):
            for number, task in enumerate(chosen):
                result = run_task(args, task, round_ * 100 + number)
                out.write(json.dumps(result) + "\n")
                out.flush()
                mark = "pass" if result["passed"] else "FAIL"
                print(f"{result['tool']:14} {task[1]:16} {mark} ${result['cost']:.3f} "
                      f"{result['seconds']:6.1f}s", file=sys.stderr)


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    runs = commands.add_parser("run")
    runs.add_argument("--tool", choices=["stophium", "agent-browser", "browser-use"], required=True)
    runs.add_argument("--binary", help="the CLI to drive, for stophium and agent-browser")
    runs.add_argument("--label", help="the name results go under, such as stophium-before")
    runs.add_argument("--runs", type=int, default=1)
    runs.add_argument("--tasks", help="comma-separated task names; all when left out")
    runs.add_argument("--out", required=True)
    report = commands.add_parser("report")
    report.add_argument("results")
    args = parser.parse_args()
    if args.command == "run":
        run(args)
    else:
        from bench_report import report as write

        print(write(args.results))


if __name__ == "__main__":
    main()
