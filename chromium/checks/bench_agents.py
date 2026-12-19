#!/usr/bin/env python3
"""Runs the same Claude model through the 20 tasks in bench_tasks.py with several browsers: stophium
and Vercel's agent-browser, each as a command-line tool the model calls with argv arrays and taught
by its own shipped `skills get core`, and browser-use with its own Agent (bench_browser_use.py).
Tools take turns task by task in one process, so a slow minute on the machine hits all of them.

A turn is one model request, the final answer included, for every tool. An action is one command
the model asked the browser for: a CLI call, or a tool call browser-use's model made. Every run
appends one JSON line and saves its whole transcript, with the pages the browser loaded, to a file.

  BENCH_REAL_CHROME=/usr/lib/chromium/chromium with-secrets anthropic -- /path/to/venv/bin/python \\
      chromium/checks/bench_agents.py run --runs 3 --out bench.jsonl \\
      --tool stophium=stophium:target/release/stophium --tool agent-browser=agent-browser:agent-browser \\
      --tool browser-use=browser-use
  python3 chromium/checks/bench_agents.py report bench.jsonl

A tool is `label=kind:binary`, the kind being stophium, agent-browser or browser-use. The venv needs
anthropic, websockets and, for browser-use, browser-use. ANTHROPIC_API_KEY must be set and is never
printed.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import time

from bench_tasks import TASKS, passed
from bench_trace import Trace, problems

MODEL = "claude-sonnet-5-5"
MAX_TURNS = 30
OUTPUT_CHARS = 40_000
CHROME = os.path.join(os.path.dirname(os.path.abspath(__file__)), "bench_chrome.sh")
# Dollars per million tokens: input, a cache write, a cache read, output.
PRICE = {"input": 2.00, "cache_write": 2.50, "cache_read": 0.10, "output": 10.00}
SYSTEM = """You do web tasks for the user with a browser you drive through the `browser` tool: \
each call runs the browser's command line with the argv array you give, and returns what it \
printed. Use only that tool. When the task is done, reply with FINAL: and the answer, and nothing \
after it. Here is the browser's own guide:

"""


def cost(usage):
    return sum(usage.get(kind, 0) * PRICE[kind] for kind in PRICE) / 1e6


def without_session(argv):
    """The argv with any --session the model chose dropped: the run's browser is the run's own."""
    kept, skip = [], False
    for word in argv:
        if skip or word.startswith("--session="):
            skip = False
        elif word == "--session":
            skip = True
        else:
            kept.append(word)
    return kept


def command(tool, session, argv, env):
    """One CLI call; both CLIs take `--session` for a browser of the run's own."""
    kind, binary = tool
    flags = ["--executable-path", CHROME] if kind == "agent-browser" else []
    started = time.monotonic()
    try:
        done = subprocess.run([binary, "--session", session, *flags, *without_session(argv)],
                              capture_output=True, text=True, timeout=180, env=env)
        output, code = (done.stdout + done.stderr)[:OUTPUT_CHARS], done.returncode
    except subprocess.TimeoutExpired:
        output, code = "timed out after 180 s", -1
    return output, code, time.monotonic() - started


def run_cli_task(tool, task, session, env):
    """One task with a command-line browser in a manual tool-use loop."""
    import anthropic

    binary = tool[1]
    client = anthropic.Anthropic()
    guide = subprocess.run([binary, "skills", "get", "core"], capture_output=True, text=True,
                           env=env).stdout
    schema = {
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
    seconds = {"model": 0.0, "tool": 0.0}
    log, turns, actions, answer = [], 0, 0, ""
    _, _, startup = command(tool, session, ["open", "about:blank"], env)
    try:
        while turns < MAX_TURNS:
            started = time.monotonic()
            reply = client.messages.create(
                model=MODEL, max_tokens=16_000, system=SYSTEM + guide, tools=[schema],
                messages=messages, cache_control={"type": "ephemeral"})
            took = time.monotonic() - started
            turns += 1
            seconds["model"] += took
            usage["input"] += reply.usage.input_tokens
            usage["cache_write"] += reply.usage.cache_creation_input_tokens or 0
            usage["cache_read"] += reply.usage.cache_read_input_tokens or 0
            usage["output"] += reply.usage.output_tokens
            log.append({"turn": turns, "seconds": round(took, 2), "usage": reply.usage.model_dump(),
                        "content": [block.model_dump() for block in reply.content]})
            messages.append({"role": "assistant", "content": reply.content})
            uses = [block for block in reply.content if block.type == "tool_use"]
            if not uses:
                answer = "\n".join(block.text for block in reply.content if block.type == "text")
                break
            results = []
            for use in uses:
                actions += 1
                argv = use.input.get("argv") if isinstance(use.input, dict) else None
                argv = [str(word) for word in argv] if isinstance(argv, list) else []
                output, code, took = command(tool, session, argv, env)
                seconds["tool"] += took
                log.append({"command": argv, "seconds": round(took, 2), "exit": code, "output": output})
                results.append({"type": "tool_result", "tool_use_id": use.id, "content": output,
                                "is_error": code != 0})
            messages.append({"role": "user", "content": results})
    finally:
        _, _, close = command(tool, session, ["close"], env)
    return {
        "answer": answer, "usage": usage, "turns": turns, "actions": actions,
        "model_seconds": seconds["model"], "tool_seconds": seconds["tool"],
        "startup_seconds": startup, "close_seconds": close,
        "transcript": {"system": SYSTEM + guide, "task": task[2], "log": log},
    }


def run_task(tool, task, number, runs, saves):
    label, kind, binary = tool
    env = dict(os.environ, STOPHIUM_CHROME=CHROME)
    trace = Trace(task[4]["probes"]).start()
    started = time.monotonic()
    got = {"answer": "", "usage": {kind: 0 for kind in PRICE}, "turns": 0, "actions": 0}
    error = None
    try:
        if kind == "browser-use":
            from bench_browser_use import run as browser_use

            got = browser_use(task[2], MODEL, MAX_TURNS, CHROME)
        else:
            got = run_cli_task((kind, binary), task, f"bench{os.getpid()}x{number}", env)
    except Exception as failure:  # noqa: BLE001 - a crashed run is a failed task, recorded
        error = repr(failure)[:300]
    seconds = time.monotonic() - started
    trace.stop()
    answer = got["answer"]
    wrong_route = problems(task[4], trace.navs, trace.seen)
    answer_ok = passed(task, answer)
    won = answer_ok and not wrong_route and error is None
    cause = (None if won else "error" if error else "no answer" if not answer
             else "wrong answer" if not answer_ok else "shortcut")
    result = {
        "tool": label, "task": task[1], "kind": task[0], "run": runs, "passed": won,
        "cause": cause, "answer_ok": answer_ok, "route_problems": wrong_route,
        "answer": answer[-400:], "usage": got["usage"], "cost": cost(got["usage"]),
        "seconds": round(seconds, 1), "turns": got["turns"], "actions": got["actions"],
        "model_seconds": round(got.get("model_seconds", 0), 1),
        "tool_seconds": round(got.get("tool_seconds", 0), 1),
        "startup_seconds": round(got.get("startup_seconds", 0), 1),
        "close_seconds": round(got.get("close_seconds", 0), 1), "error": error,
    }
    name = re.sub(r"[^a-z0-9]+", "-", f"{label}-{task[1]}-run{runs}".lower())
    with open(os.path.join(saves, name + ".json"), "w") as file:
        json.dump({**result, "pages": trace.navs, "probes": trace.seen,
                   "transcript": got.get("transcript")}, file, indent=1)
    return result


def run(args):
    chosen = [task for task in TASKS if not args.tasks or task[1] in args.tasks.split(",")]
    tools = []
    for spec in args.tool:
        label, _, rest = spec.partition("=")
        kind, _, binary = rest.partition(":")
        tools.append((label, kind, binary or None))
    saves = args.transcripts or args.out + ".transcripts"
    os.makedirs(saves, exist_ok=True)
    with open(args.out, "a") as out:
        for round_ in range(args.runs):
            for number, task in enumerate(chosen):
                turn = round_ * len(chosen) + number
                for index in range(len(tools)):
                    tool = tools[(turn + index) % len(tools)]
                    result = run_task(tool, task, round_ * 100 + number, round_, saves)
                    out.write(json.dumps(result) + "\n")
                    out.flush()
                    mark = "pass" if result["passed"] else f"FAIL ({result['cause']})"
                    print(f"{result['tool']:16} {task[1]:16} {mark} ${result['cost']:.3f} "
                          f"{result['seconds']:6.1f}s {result['turns']} turns", file=sys.stderr)


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    runs = commands.add_parser("run")
    runs.add_argument("--tool", action="append", required=True, help="label=kind:binary")
    runs.add_argument("--runs", type=int, default=1)
    runs.add_argument("--tasks", help="comma-separated task names; all when left out")
    runs.add_argument("--out", required=True)
    runs.add_argument("--transcripts", help="a folder; the output name plus .transcripts if left out")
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
