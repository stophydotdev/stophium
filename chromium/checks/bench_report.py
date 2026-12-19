"""The Markdown tables bench_agents.py's `report` prints from its JSON lines. Averages are per run.
A turn is a model request and an action is a command the model asked for, the same for every tool."""

import json
from collections import Counter

KINDS = ["read", "search", "form", "paginate", "table", "flow"]
CAUSES = ["wrong answer", "shortcut", "no answer", "error"]


def table(header, rows):
    return ["| " + " | ".join(header) + " |", "|" + "---|" * len(header)] + [
        "| " + " | ".join(str(cell) for cell in row) + " |" for row in rows]


def mean(runs, get):
    return sum(get(run) for run in runs) / len(runs) if runs else 0


def tokens(runs, kind):
    return mean(runs, lambda run: run["usage"][kind])


def report(path):
    with open(path) as lines:
        results = [json.loads(line) for line in lines if line.strip()]
    tools = list(dict.fromkeys(result["tool"] for result in results))
    by_tool = {tool: [r for r in results if r["tool"] == tool] for tool in tools}
    out = table(["tool", "runs", "passed", *CAUSES, "turns / run", "actions / run", "cost / run",
                 "total cost"], [
        [tool, len(mine), f"{sum(r['passed'] for r in mine)}/{len(mine)}",
         *[sum(r["cause"] == cause for r in mine) for cause in CAUSES],
         f"{mean(mine, lambda r: r['turns']):.1f}", f"{mean(mine, lambda r: r['actions']):.1f}",
         f"${mean(mine, lambda r: r['cost']):.3f}", f"${sum(r['cost'] for r in mine):.2f}"]
        for tool, mine in by_tool.items()])
    out += ["", "Tokens per run and what each kind costs per run:", ""]
    out += table(["tool", "uncached input", "cache writes", "cache reads", "output",
                  "input $", "write $", "read $", "output $"], [
        [tool, *[f"{tokens(mine, kind):,.0f}" for kind in ("input", "cache_write", "cache_read",
                                                          "output")],
         *[f"${tokens(mine, kind) * price / 1e6:.4f}" for kind, price in
           (("input", 2.0), ("cache_write", 2.5), ("cache_read", 0.1), ("output", 10.0))]]
        for tool, mine in by_tool.items()])
    out += ["", "Seconds per run: the model's requests, the browser commands, starting the browser "
            "(a first `open about:blank` for the command-line tools), closing it, and the whole run. "
            "browser-use runs its actions inside its own steps, so its model time includes no commands "
            "and its other time is the rest.", ""]
    out += table(["tool", "model requests", "commands", "startup", "close", "whole run", "median run"], [
        [tool, *[f"{mean(mine, lambda r: r[key]):.1f}" for key in
                 ("model_seconds", "tool_seconds", "startup_seconds", "close_seconds", "seconds")],
         f"{sorted(r['seconds'] for r in mine)[len(mine) // 2]:.1f}"]
        for tool, mine in by_tool.items()])
    out += ["", "Passed by kind of task:", ""]
    out += table(["tool", *KINDS], [
        [tool, *[f"{sum(r['passed'] for r in mine if r['kind'] == kind)}/"
                 f"{sum(r['kind'] == kind for r in mine)}" for kind in KINDS]]
        for tool, mine in by_tool.items()])
    out += ["", "Per task, per run: passed, turns, actions, then uncached input / cache writes / "
            "cache reads in thousands of tokens:", ""]
    cells = []
    for task in dict.fromkeys(result["task"] for result in results):
        row = [task]
        for tool in tools:
            mine = [r for r in by_tool[tool] if r["task"] == task]
            row.append(
                f"{sum(r['passed'] for r in mine)}/{len(mine)}, {mean(mine, lambda r: r['turns']):.1f}t, "
                f"{mean(mine, lambda r: r['actions']):.1f}a, "
                f"{tokens(mine, 'input') / 1000:.1f}/{tokens(mine, 'cache_write') / 1000:.1f}/"
                f"{tokens(mine, 'cache_read') / 1000:.1f}k" if mine else "-")
        cells.append(row)
    out += table(["task", *tools], cells)
    fails = Counter((r["tool"], r["task"], r["cause"], "; ".join(r["route_problems"])[:90])
                    for r in results if not r["passed"])
    if fails:
        out += ["", "Failed runs:", ""]
        out += table(["tool", "task", "cause", "what the route check saw", "runs"],
                     [[*key, count] for key, count in sorted(fails.items())])
    return "\n".join(out)
