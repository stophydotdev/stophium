"""Scores accuracy runs: what a transcript holds, whether a run passed, and the report tables."""

import json
import re
import statistics
from collections import defaultdict

DENIED = re.compile(r"requested permissions|permission to use|haven't granted|was denied", re.I)


def text_of(content):
    """A tool result's text: a string, or the text of its parts."""
    if isinstance(content, str):
        return content
    return "".join(part.get("text", "") for part in content or [])


def transcript(path):
    """Steps, failed and denied calls, tokens, the tool output the agent read, and its answer."""
    usage, calls, errors, denied, read, images, result = {}, [], 0, 0, 0, 0, {}
    for line in open(path, errors="replace"):
        try:
            message = json.loads(line)
        except ValueError:
            continue
        kind, body = message.get("type"), message.get("message") or {}
        if kind == "assistant":
            usage[body.get("id")] = body.get("usage") or {}
            calls += [block for block in body.get("content", []) if block.get("type") == "tool_use"]
        elif kind == "user" and isinstance(body.get("content"), list):
            for block in body["content"]:
                if block.get("type") == "tool_result":
                    output = text_of(block.get("content"))
                    read += len(output)
                    images += sum(part.get("type") == "image" for part in block.get("content") or [] if isinstance(part, dict))
                    errors += bool(block.get("is_error"))
                    denied += bool(block.get("is_error") and DENIED.search(output))
        elif kind == "result":
            result = message
    final = result.get("result") or ""
    answers = re.findall(r"ANSWER:\s*`?(.*?)`?\s*$", final, re.M)
    return {
        "steps": len(calls), "errors": errors, "denied": denied, "read_chars": read, "images": images,
        "tokens_in": sum(u.get("input_tokens", 0) + u.get("cache_creation_input_tokens", 0)
                         + u.get("cache_read_input_tokens", 0) for u in usage.values()),
        "tokens_out": sum(u.get("output_tokens", 0) for u in usage.values()),
        "cost": result.get("total_cost_usd"), "turns": result.get("num_turns"),
        "answer": answers[-1] if answers else None, "commands": [call.get("name") for call in calls],
    }


def plain(value):
    return re.sub(r"[\s.]+$", "", str(value).strip().replace(",", "").replace("$", "")).lower()


def same(expected, got):
    if isinstance(expected, dict):
        return isinstance(got, dict) and all(same(v, got.get(k)) for k, v in expected.items())
    if isinstance(expected, list):
        return isinstance(got, list) and len(got) == len(expected) and all(map(same, expected, got))
    if isinstance(expected, str):
        return isinstance(got, str) and plain(expected) == plain(got)
    return expected == got


def passed(check, shown, events, answer, live):
    """A dict check passes when the page's last `done` holds it; a string, when the answer does."""
    if isinstance(check, dict):
        done = [event for event in events if event.get("kind") == "done"]
        return bool(done) and same(check, done[-1])
    if answer is None:
        return False
    if live:
        return bool(re.search(check, answer, re.I))
    expected = re.escape(plain(check.format(**shown)))
    return bool(re.search(rf"(?<![a-z0-9]){expected}(?![a-z0-9])", plain(answer)))


def spread(values):
    values = [v for v in values if v is not None]
    if not values:
        return "–"
    mean = statistics.mean(values)
    deviation = statistics.stdev(values) if len(values) > 1 else 0
    return f"{mean:.3g} ± {deviation:.2g}"


def report(results):
    """Markdown: one row per harness, then each task's passes per harness."""
    by = defaultdict(list)
    for result in results:
        by[result["harness"]].append(result)
    lines = ["| harness | success | per rep | local | live | steps | failed calls | wrong actions | tokens in (k) "
             "| tool output (k chars) | wall s | cost $ |", "|" + "---|" * 12]
    for which, runs in by.items():
        ok = [r for r in runs if "error" not in r]
        rate = lambda rs: f"{sum(r['passed'] for r in rs)}/{len(rs)}" if rs else "–"
        reps = sorted({r["rep"] for r in ok})
        per_rep = [sum(r["passed"] for r in ok if r["rep"] == rep) / max(1, sum(r["rep"] == rep for r in ok))
                   for rep in reps]
        lines.append(" | ".join([
            f"| {which}", f"{100 * sum(r['passed'] for r in ok) / max(1, len(ok)):.0f}% ({rate(ok)})",
            f"{100 * min(per_rep, default=0):.0f}–{100 * max(per_rep, default=0):.0f}%",
            rate([r for r in ok if not r["live"]]), rate([r for r in ok if r["live"]]),
            spread([r["steps"] for r in ok]), spread([r["errors"] for r in ok]), spread([r["wrong"] for r in ok]),
            spread([r["tokens_in"] / 1000 for r in ok]), spread([r["read_chars"] / 1000 for r in ok]),
            spread([r["wall"] for r in ok]), spread([r["cost"] for r in ok]) + " |"]))
    tasks = sorted({r["task"] for r in results}, key=[r["task"] for r in results].index)
    lines += ["", "| task | " + " | ".join(by) + " |", "|---|" + "---|" * len(by)]
    for task in tasks:
        cells = []
        for runs in by.values():
            mine = [r for r in runs if r["task"] == task and "error" not in r]
            cells.append(f"{sum(r['passed'] for r in mine)}/{len(mine)} · {spread([r['steps'] for r in mine])}")
        lines.append(f"| {task} | " + " | ".join(cells) + " |")
    return "\n".join(lines)
