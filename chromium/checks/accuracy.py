#!/usr/bin/env python3
"""Runs the same web tasks through each browser harness with one agent and model, and scores them.

The agent is Claude Code headless (`claude -p`) holding only the harness under test, with the
guide that harness gives agents: the stophium or agent-browser CLI, browser-use's CLI, or the
stophium or Playwright MCP server. Local tasks are the pages in `accuracy/`, on a server per run,
which report their end state and the mistakes they saw; live tasks are read-only questions on
stable public sites. Each run keeps its transcript under `--out`.

  chromium/checks/accuracy.py run --harness stophium,agent-browser --reps 3 --jobs 4 \\
    --stophium target/release/stophium --agent-browser agent-browser --out ~/.cache/accuracy
  chromium/checks/accuracy.py report ~/.cache/accuracy/results.jsonl
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import accuracy_score
import harness
from accuracy_tasks import LIVE, LOCAL, PAGES, PROMPT, RESUME, routes, values

TYPES = {".js": "text/javascript", ".json": "application/json"}
PREAMBLE = """You control a web browser through {tool}. A fresh browser is set up for this task, and the
environment already selects its session: do not name, create or switch sessions.{shell} How to use {tool}:

"""
SHELL = """ Only `{tool}` commands run in the shell, which refuses `$` expansions
and command substitution: put text that contains `$` in single quotes."""


def guide(text):
    """A shipped agent guide without its front matter or the section that sends feedback."""
    return re.sub(r"\A---\n.*?\n---\n", "", text, flags=re.S).split("\n## Feedback\n")[0]


def chromium(chrome, folder):
    """A headless Chromium for harnesses that attach over DevTools: its process and address."""
    profile = folder / "profile"
    proc = subprocess.Popen(
        [chrome, "--headless=new", "--remote-debugging-port=0", f"--user-data-dir={profile}",
         "--no-first-run", "--no-default-browser-check", "about:blank"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    port_file = profile / "DevToolsActivePort"
    deadline = time.monotonic() + 30
    while not port_file.exists() or not port_file.read_text().strip():
        if time.monotonic() > deadline:
            raise RuntimeError("chromium did not start")
        time.sleep(0.1)
    return proc, f"http://127.0.0.1:{port_file.read_text().split()[0]}"


def own_session(agent_browser, folder):
    """The session agent-browser's guide tells agents to make for this folder, so theirs is ours."""
    command = [agent_browser, "session", "id", "--scope", "worktree", "--prefix", "task"]
    return subprocess.run(command, cwd=folder, capture_output=True, text=True, check=True).stdout.strip()


def harnesses(args):
    """Each harness: built-in tools, allowed tools, MCP servers, guide, and per-run setup."""
    tool = {"stophium": args.stophium, "agent-browser": args.agent_browser, "browser-use": args.browser_use}
    stophium_env = lambda run: {"STOPHIUM_SESSION": run["name"], "STOPHIUM_CHROME": args.chrome}
    stophium_cli = lambda full: dict(
        tools="Bash,Read", allow="Bash(stophium:*) Read(./**)", env=stophium_env, command="stophium",
        guide=lambda: subprocess.run([tool["stophium"], "skills", "get", "core", *full], capture_output=True,
                                     text=True, check=True).stdout,
        close=[tool["stophium"], "close"])
    return {
        "stophium": stophium_cli([]),
        "stophium-full": stophium_cli(["--full"]),
        "agent-browser": dict(
            tools="Bash,Read", allow="Bash(agent-browser:*) Read(./**)",
            env=lambda run: {"AGENT_BROWSER_SESSION": own_session(tool["agent-browser"], run["dir"]),
                             "AGENT_BROWSER_EXECUTABLE_PATH": args.chrome},
            guide=lambda: guide((Path(args.agent_browser_skills) / "core/SKILL.md").read_text()),
            close=[tool["agent-browser"], "close"]),
        "browser-use": dict(
            tools="Bash,Read", allow="Bash(browser-use:*) Read(./**)", browser=True,
            env=lambda run: {"BU_CDP_URL": run["cdp"], "BU_NAME": run["name"], "BH_OWNER": run["name"],
                             "BH_OWNER_PID": str(run["browser"].pid), "BH_TAB_MARKER": "0",
                             "BROWSER_USE_OFFLINE": "1", "ANONYMIZED_TELEMETRY": "false"},
            guide=lambda: guide(Path(args.browser_use_skill).read_text())),
        "playwright-mcp": dict(
            tools="", allow="mcp__playwright",
            mcp=lambda run: {"playwright": {"command": args.playwright_mcp, "args": [
                "--headless", "--isolated", "--executable-path", args.chrome, "--output-dir", run["dir"]]}}),
        "stophium-mcp": dict(
            tools="", allow="mcp__stophium", env=stophium_env, close=[tool["stophium"], "close"],
            mcp=lambda run: {"stophium": {"command": tool["stophium"], "args": ["mcp", "--session", run["name"]],
                                          "env": stophium_env(run)}}),
    }, tool


def clean_env(extra, paths):
    """This process's environment without the parent agent's session, plus `extra`."""
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDE", "T3_")) and k != "MCP_CONNECTION"}
    env.update(extra, TMPDIR=os.environ.get("TMPDIR", "/tmp"))
    env["PATH"] = os.pathsep.join([*paths, env["PATH"]])
    return env


def run_one(args, spec, tool_paths, which, task, rep, out):
    name, start, ask, check = task
    run = {"name": f"acc-{which}-{name}-{rep}".replace("_", "-"), "dir": str(out / "runs" / f"{which}-{name}-{rep}")}
    folder = Path(run["dir"])
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    (folder / "resume.txt").write_text(RESUME)
    shown, events, server = values(), [], None
    if start.startswith("/"):
        pages = {}
        server = harness.serve(pages, events.append)
        shown["port"] = str(server.server_address[1])
        for page in map(PAGES.joinpath, routes(start)):
            text = re.sub(r"\{\{(\w+)\}\}", lambda m: shown[m[1]], page.read_text())
            pages["/" + page.name] = (TYPES[page.suffix], text) if page.suffix in TYPES else text
        start = f"http://127.0.0.1:{shown['port']}{start}"
    if spec.get("browser"):
        run["browser"], run["cdp"] = chromium(args.chrome, folder)
    env = clean_env(spec.get("env", lambda _: {})(run), [str(Path(p).parent) for p in tool_paths.values()])
    label = spec.get("command", which.replace("-mcp", " (MCP)"))
    shell = SHELL.format(tool=spec.get("command", which)) if "Bash" in spec["tools"] else ""
    system = PREAMBLE.format(tool=label, shell=shell) + spec["guide"]() if "guide" in spec else ""
    command = ["claude", "-p", PROMPT.format(task=ask, url=start), "--model", args.model, "--effort", args.effort,
               "--output-format", "stream-json", "--verbose", "--tools", spec["tools"], "--allowedTools",
               spec["allow"], "--permission-mode", "dontAsk", "--setting-sources", "", "--strict-mcp-config",
               "--mcp-config", json.dumps({"mcpServers": spec.get("mcp", lambda _: {})(run)}),
               "--disable-slash-commands", "--no-session-persistence", "--max-turns", str(args.max_turns)]
    if system:
        command += ["--append-system-prompt", system]
    load, began, timed_out = os.getloadavg()[0], time.monotonic(), False
    with open(folder / "transcript.jsonl", "w") as log, open(folder / "stderr.txt", "w") as err:
        proc = subprocess.Popen(command, cwd=folder, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=err,
                                start_new_session=True)
        try:
            proc.wait(args.timeout)
        except subprocess.TimeoutExpired:
            timed_out = True
            os.killpg(proc.pid, 9)
            proc.wait()
    wall = time.monotonic() - began
    if spec.get("close"):
        subprocess.run(spec["close"], env=env, cwd=folder, capture_output=True, timeout=60, check=False)
    if run.get("browser"):
        run["browser"].kill()
        run["browser"].wait()
    if server:
        server.shutdown()
        server.server_close()
    (folder / "events.json").write_text(json.dumps({"values": shown, "events": events}, indent=1))
    scored = accuracy_score.transcript(folder / "transcript.jsonl")
    live = not start.startswith("http://127.0.0.1")
    return {"harness": which, "task": name, "rep": rep, "live": live, "load": round(load, 1),
            "wall": round(wall, 1), "timed_out": timed_out, "wrong": sum(e.get("kind") == "wrong" for e in events),
            "passed": accuracy_score.passed(check, shown, events, scored["answer"], live), **scored}


def run(args):
    specs, tools = harnesses(args)
    chosen = args.harness.split(",")
    tool_paths = {k: v for k, v in tools.items() if any(k in c for c in chosen) and v}
    tasks = [t for t in [*LOCAL, *LIVE] if not args.tasks or t[0] in args.tasks.split(",")]
    out = Path(args.out).expanduser()
    out.mkdir(parents=True, exist_ok=True)
    lock = threading.Lock()

    def one(job):
        which, task, rep = job
        try:
            result = run_one(args, specs[which], tool_paths, which, task, rep, out)
        except Exception as error:
            result = {"harness": which, "task": task[0], "rep": rep, "live": not task[1].startswith("/"),
                      "error": repr(error)}
        with lock, open(out / "results.jsonl", "a") as results:
            results.write(json.dumps(result) + "\n")
            print(which, task[0], rep, "pass" if result.get("passed") else "FAIL", result.get("wall"), flush=True)

    jobs = [(which, task, rep) for rep in range(1, args.reps + 1) for task in tasks for which in chosen]
    schedule = [{"harness": which, "task": task[0], "rep": rep, "live": not task[1].startswith("/")}
                for which, task, rep in jobs]
    (out / "schedule.json").write_text(json.dumps(schedule))
    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(one, jobs))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    go = commands.add_parser("run")
    go.add_argument("--harness", default="stophium,agent-browser,playwright-mcp,browser-use")
    go.add_argument("--tasks", default="", help="comma separated task names; all when empty")
    go.add_argument("--reps", type=int, default=3)
    go.add_argument("--jobs", type=int, default=4)
    go.add_argument("--model", default="claude-sonnet-5-5")
    go.add_argument("--effort", default="high")
    go.add_argument("--max-turns", type=int, default=60)
    go.add_argument("--timeout", type=int, default=600, help="seconds per run")
    go.add_argument("--out", default="~/.cache/accuracy")
    go.add_argument("--chrome", default=os.environ.get("STOPHIUM_CHROME", "/usr/lib/chromium/chromium"))
    go.add_argument("--stophium", default=shutil.which("stophium"))
    go.add_argument("--agent-browser", default=shutil.which("agent-browser"))
    go.add_argument("--agent-browser-skills", help="agent-browser's skill-data folder")
    go.add_argument("--playwright-mcp", default=shutil.which("playwright-mcp"))
    go.add_argument("--browser-use", default=shutil.which("browser-use"))
    go.add_argument("--browser-use-skill", help="browser-use's skills/browser-use/SKILL.md")
    report = commands.add_parser("report")
    report.add_argument("results")
    args = parser.parse_args()
    if args.command == "run":
        run(args)
    else:
        print(accuracy_score.report_at(Path(args.results)))


if __name__ == "__main__":
    main()
