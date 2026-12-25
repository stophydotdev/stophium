"""Turns the results into a summary without any page content."""

import collections
import json
import math
import random
import statistics

BROWSERS = ("stophium", "chrome")


def load(path):
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def pairs(rows):
    """Only pairs where both browsers had a fair run. Budget stops and exclusions leave both out."""
    found = collections.defaultdict(dict)
    for row in rows:
        found[row["round"], row["task"]][row["browser"]] = row
    return {key: pair for key, pair in found.items()
            if len(pair) == 2 and not any(row["outcome"] in ("budget", "excluded") for row in pair.values())}  # fmt: skip


def mcnemar(ours, theirs):
    """Exact two-sided chance of a split this uneven if the browsers were equal."""
    total = ours + theirs
    tail = sum(math.comb(total, k) for k in range(min(ours, theirs) + 1)) / 2**total
    return min(1.0, 2 * tail)


def interval(paired, wins):
    """95% bootstrap interval of the difference in share, drawing whole tasks because rounds repeat them."""
    tasks = collections.defaultdict(list)
    for (_, task), pair in paired.items():
        tasks[task].append(wins(pair["stophium"]) - wins(pair["chrome"]))
    groups, rng, found = list(tasks.values()), random.Random(1), []
    for _ in range(10000):
        drawn = [value for group in rng.choices(groups, k=len(groups)) for value in group]
        found.append(sum(drawn) / len(drawn))
    found.sort()
    return found[249], found[9749]


def write(path, phase, rows, state, stopped):
    paired = pairs(rows)
    lines = [f"# Agent test: {phase}", ""]
    if phase == "check":
        lines += ["**Harness test only.** A scripted stand-in played each task's known solution. No model ran and no money was",
                  "spent, so this says nothing about how well an AI agent does. Dollar amounts are made up by the stand-in.", ""]  # fmt: skip
    if stopped:
        lines += [f"Stopped: {stopped}.", ""]
    if paired:
        side = {name: [pair[name] for pair in paired.values()] for name in BROWSERS}
        lines += [f"{len(paired)} pairs of runs over {len({task for _, task in paired})} tasks.", "", "| | Stophium | Chrome |", "|-|-|-|"]
        for outcome in ("correct", "wrong", "gave up", "blocked", "limit", "harness error"):
            lines.append(f"| {outcome} | " + " | ".join(str(sum(row["outcome"] == outcome for row in side[name])) for name in BROWSERS) + " |")
        lines.append("| runs that met a block page | " + " | ".join(str(sum(bool(row["block"]) for row in side[name])) for name in BROWSERS) + " |")
        for title, key in (("median steps", "steps"), ("median seconds", "seconds"), ("median cost, $", "usd")):
            middle = [statistics.median([row[key] or 0 for row in side[name]]) for name in BROWSERS]
            lines.append(f"| {title} | " + " | ".join(f"{value:.4f}" if key == "usd" else f"{value:g}" for value in middle) + " |")
        lines.append("")
        measures = {"Finished": lambda row: row["outcome"] == "correct", "Met a block page": lambda row: bool(row["block"])}
        for title, wins in measures.items():
            ours = sum(wins(p["stophium"]) and not wins(p["chrome"]) for p in paired.values())
            theirs = sum(wins(p["chrome"]) and not wins(p["stophium"]) for p in paired.values())
            if not ours + theirs:
                lines.append(f"- {title}: no pair disagreed. That does not prove the browsers are equal: {len(paired)} pairs are few.")
                continue
            low, high = interval(paired, wins)
            lines.append(f"- {title}: only Stophium {ours}, only Chrome {theirs}. Difference in share, 95% interval {low:+.0%} to {high:+.0%}; exact paired test p = {mcnemar(ours, theirs):.2f}.")
        lines += ["", "| Round | Task | Kind | Stophium | Chrome |", "|-|-|-|-|-|"]
        for (number, task), pair in sorted(paired.items(), key=lambda item: (item[0][0], item[1]["chrome"]["group"], item[0][1])):
            cell = lambda row: row["outcome"] + (f" ({row['block']})" if row["block"] else "")
            mark = " ⚠" if pair["stophium"]["outcome"] != pair["chrome"]["outcome"] else ""
            lines.append(f"| {number} | {task}{mark} | {pair['chrome']['group']} | {cell(pair['stophium'])} | {cell(pair['chrome'])} |")
    left_out = sorted({(row["round"], row["task"], row["outcome"]) for row in rows if row["outcome"] in ("budget", "excluded")})
    if left_out:
        lines += ["", "Left out for both browsers: " + ", ".join(f"{task} (round {number}, {why})" for number, task, why in left_out) + "."]
    runs = [row for row in rows if row.get("requests")]
    unsafe = [row for row in runs if not row.get("sandboxed")]
    lines += ["", f"Runs whose browser was not confirmed sandboxed: {len(unsafe)}."]
    if phase != "check":
        lines += [f"This phase cost ${sum(row['usd'] for row in rows):.4f}. The ledger holds ${state['spent']:.4f} spent and ${state['reserved']:.4f} still reserved, of ${state['limit']:.2f}.",
                  f"Tokens: {sum(r['input'] for r in runs)} input, {sum(r['cache_write'] for r in runs)} cache write, {sum(r['cache_read'] for r in runs)} cache read, {sum(r['output'] for r in runs)} output."]  # fmt: skip
        if runs and not sum(r["cache_read"] for r in runs):
            lines.append("**Prompt caching did not work: no request read the cache.**")
    path.parent.mkdir(exist_ok=True)
    path.write_text("\n".join(lines) + "\n")
    return path.read_text()
