#!/usr/bin/env python3
"""Counts what an agent reads, and how many commands it runs, when six of bench_tasks.py's tasks
are done by a fixed script, each tool the way its own guide teaches: no model, so it repeats
exactly and costs nothing. A model may take other steps; bench_agents.py measures that.

- stophium: `open` prints the page's refs, each action prints what it did and what changed,
  `read` prints the main content as plain text; with `--batch`, each flow is one `batch`, as
  its guide teaches for steps known in advance.
- stophium-before (a build before snapshot diffs): `snapshot -i` after `open` and after each
  action, `snapshot` to read.
- agent-browser: `snapshot -i` after `open`, each action with `--observe` for its delta, `read`
  to read.

Tokens are counted with tiktoken's o200k_base, as bench_tokens.py does:

  STOPHIUM_CHROME=... uv run --with tiktoken chromium/checks/bench_scripted.py \\
      --stophium target/release/stophium --before /path/to/main/stophium --agent-browser agent-browser
"""

import argparse
import json
import subprocess
import time

import tiktoken

ENCODING = tiktoken.get_encoding("o200k_base")
SAUCE = "https://www.saucedemo.com/"
FLOWS = {
    "docs": [("open", "https://docs.python.org/3/library/functools.html"), ("read",)],
    "product": [("open", "https://books.toscrape.com/catalogue/a-light-in-the-attic_1000/index.html"),
                ("read",)],
    "pizza order": [
        ("open", "https://httpbin.org/forms/post"),
        ("act", "fill", "input[name=custname]", "Ada Lovelace"),
        ("act", "fill", "input[name=custtel]", "5551234"),
        ("act", "check", "input[value=large]"),
        ("act", "check", "input[value=mushroom]"),
        ("act", "fill", "textarea[name=comments]", "ring twice"),
        ("act", "click", "form button"),
        ("read",),
    ],
    "login": [
        ("open", "https://the-internet.herokuapp.com/login"),
        ("act", "fill", "#username", "tomsmith"),
        ("act", "fill", "#password", "SuperSecretPassword!"),
        ("act", "click", "button[type=submit]"),
    ],
    "checkout": [
        ("open", SAUCE),
        ("act", "fill", "#user-name", "standard_user"),
        ("act", "fill", "#password", "secret_sauce"),
        ("act", "click", "#login-button"),
        ("act", "click", "#add-to-cart-sauce-labs-onesie"),
        ("act", "click", ".shopping_cart_link"),
        ("act", "click", "#checkout"),
        ("act", "fill", "#first-name", "Ada"),
        ("act", "fill", "#last-name", "Lovelace"),
        ("act", "fill", "#postal-code", "10001"),
        ("act", "click", "#continue"),
    ],
    "todos": [
        ("open", "https://demo.playwright.dev/todomvc/"),
        *[step for todo in ["milk", "eggs", "bread"]
          for step in [("act", "fill", ".new-todo", todo), ("act", "press", "Enter")]],
        ("act", "check", "li:nth-child(2) .toggle"),
        ("act", "click", "a[href='#/active']"),
    ],
}


def commands(tool, step):
    """The argv arrays `tool` runs for one step, as its guide teaches."""
    kind, *rest = step
    if kind == "open":
        return [["open", *rest]] + ([] if tool == "stophium" else [["snapshot", "-i"]])
    if kind == "read":
        return [["snapshot"]] if tool == "stophium-before" else [["read"]]
    if tool == "agent-browser":
        return [[*rest, "--observe"]]
    return [rest] + ([["snapshot", "-i"]] if tool == "stophium-before" else [])


def run_flow(tool, binary, steps, batch):
    """Runs the flow's commands one at a time, or with `batch` stophium's all in one `batch`, as
    its guide teaches for steps known in advance."""
    argvs = [argv for step in steps for argv in commands(tool, step)]
    if batch and tool == "stophium":
        argvs = [["batch", json.dumps(argvs)]]
    tokens, count = 0, 0
    for argv in argvs:
        done = subprocess.run([binary, "--session", "scripted", *argv], capture_output=True,
                              text=True, timeout=180)
        tokens += len(ENCODING.encode(done.stdout + done.stderr, disallowed_special=()))
        count += 1
    subprocess.run([binary, "--session", "scripted", "close"], capture_output=True)
    return tokens, count


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--stophium", required=True)
    parser.add_argument("--before", required=True)
    parser.add_argument("--agent-browser", required=True)
    parser.add_argument("--batch", action="store_true", help="stophium runs each flow in one batch")
    args = parser.parse_args()
    tools = {"stophium": args.stophium, "stophium-before": args.before,
             "agent-browser": args.agent_browser}
    print("| flow | " + " | ".join(f"{tool}: tokens, commands, seconds" for tool in tools) + " |")
    print("|---" * (len(tools) + 1) + "|")
    totals = {tool: [0, 0, 0.0] for tool in tools}
    for name, steps in FLOWS.items():
        cells = []
        for tool, binary in tools.items():
            started = time.monotonic()
            tokens, count = run_flow(tool, binary, steps, args.batch)
            seconds = time.monotonic() - started
            totals[tool][0] += tokens
            totals[tool][1] += count
            totals[tool][2] += seconds
            cells.append(f"{tokens:,}, {count}, {seconds:.1f}")
        print(f"| {name} | " + " | ".join(cells) + " |", flush=True)
    print("| total | " + " | ".join(f"{t:,}, {c}, {s:.1f}" for t, c, s in totals.values()) + " |")


if __name__ == "__main__":
    main()
