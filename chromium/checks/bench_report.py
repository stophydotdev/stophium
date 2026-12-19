"""The Markdown tables bench_agents.py's `report` prints from its JSON lines: per tool, success,
tokens, wall time and model cost, then success by kind of task."""

import json
from statistics import median

KINDS = ["read", "search", "form", "paginate", "table", "flow"]


def read_tokens(usage):
    """Every input token the model read: uncached, written to the cache and read from it."""
    return usage["input"] + usage["cache_write"] + usage["cache_read"]


def report(path):
    with open(path) as lines:
        results = [json.loads(line) for line in lines if line.strip()]
    tools = list(dict.fromkeys(result["tool"] for result in results))
    rows = [
        "| tool | runs | success | input tokens | output tokens | median input / task "
        "| median time / task | cost / task | median cost / task | total cost |",
        "|---|---|---|---|---|---|---|---|---|---|",
    ]
    for tool in tools:
        mine = [result for result in results if result["tool"] == tool]
        inputs = [read_tokens(result["usage"]) for result in mine]
        outputs = [result["usage"]["output"] for result in mine]
        costs = [result["cost"] for result in mine]
        won = sum(result["passed"] for result in mine)
        rows.append(
            f"| {tool} | {len(mine)} | {won}/{len(mine)} ({won / len(mine):.0%}) "
            f"| {sum(inputs):,} | {sum(outputs):,} | {median(inputs):,.0f} "
            f"| {median(result['seconds'] for result in mine):.1f} s "
            f"| ${sum(costs) / len(mine):.3f} | ${median(costs):.3f} | ${sum(costs):.2f} |"
        )
    rows += ["", "| tool | " + " | ".join(KINDS) + " |", "|---" * (len(KINDS) + 1) + "|"]
    for tool in tools:
        cells = []
        for kind in KINDS:
            mine = [r for r in results if r["tool"] == tool and r["kind"] == kind]
            cells.append(f"{sum(r['passed'] for r in mine)}/{len(mine)}" if mine else "-")
        rows.append(f"| {tool} | " + " | ".join(cells) + " |")
    rows += ["", "| task | " + " | ".join(tools) + " |", "|---" * (len(tools) + 1) + "|"]
    for task in dict.fromkeys(result["task"] for result in results):
        cells = []
        for tool in tools:
            mine = [r for r in results if r["tool"] == tool and r["task"] == task]
            spent = median(read_tokens(r["usage"]) for r in mine) if mine else 0
            won = sum(r["passed"] for r in mine)
            cells.append(f"{won}/{len(mine)}, {spent / 1000:.0f}k" if mine else "-")
        rows.append(f"| {task} | " + " | ".join(cells) + " |")
    return "\n".join(rows)
