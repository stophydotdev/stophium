#!/usr/bin/env python3
"""Counts the tokens an agent reads from stophium and from Vercel's agent-browser, side by side.

Fixed costs (MCP instructions and tools/list, the skill an agent is told to load, --help), each
command's output on real pages saved once (see token_pages.py), failures, and one task end to end
on the command line and over MCP: sign in, open a search result, read it. Tokens are counted
with tiktoken's o200k_base, so run it with `uv run --with tiktoken`:

  STOPHIUM_CHROME=/usr/lib/chromium/chromium uv run --with tiktoken chromium/checks/bench_tokens.py \\
    --stophium target/release/stophium --baseline /path/to/main/stophium \\
    --agent-browser agent-browser --pages ~/.cache/tmp/pages
"""

import argparse
import json
import os
import shutil
import tempfile

import tiktoken

import token_flow
import token_pages
from token_flow import AgentBrowser, Stophium

ENCODING = tiktoken.get_encoding("o200k_base")
HELP = ["open", "snapshot", "click", "fill", "get", "find", "wait"]


def tokens(text):
    return len(ENCODING.encode(text, disallowed_special=()))


def fixed(tool, rows):
    init, listed = tool.mcp_lists()
    rows["mcp instructions"] = init
    rows["mcp tools/list"] = listed
    rows["skill"] = tool.skill()
    rows["help"] = tool.run("--help")
    rows["help: " + " ".join(HELP)] = "".join(tool.run(name, "--help") for name in HELP)


def page_rows(tool, here, names, rows):
    for name in names + ["checkout"]:
        rows[f"open {name}"] = tool.run("open", f"{here}/{name}.html")
        rows[f"snapshot {name}"] = tool.run("snapshot")
        rows[f"snapshot -i {name}"] = tool.run("snapshot", "-i")
        rows[f"snapshot uncapped {name}"] = tool.run("snapshot", *tool.uncapped)
        rows[f"snapshot -i uncapped {name}"] = tool.run("snapshot", "-i", *tool.uncapped)
        if name in token_pages.REAL:
            rows[f"get text {name}"] = tool.run("get", "text", token_pages.REAL[name])


def action_rows(tool, here, rows):
    tool.run("open", f"{here}/order.html")
    shot = tool.run("snapshot", "-i")
    ref = lambda role, name: tool.ref(shot, role, name)
    rows["fill"] = tool.run("fill", ref("textbox", "Name"), "Ada")
    rows["select"] = tool.run("select", ref("combobox", "Plan"), "Pro")
    rows["check"] = tool.run("check", ref("checkbox", "I agree to the terms"))
    rows["press"] = tool.run("press", "Tab")
    rows["find role textbox fill"] = tool.run("find", "role", "textbox", "fill", "ada@example.com",
                                              "--name", "Email")
    rows["get value"] = tool.run("get", "value", ref("textbox", "Name"))
    rows["get title"] = tool.run("get", "title")
    rows["click"] = tool.run("click", ref("button", "Place order"))
    rows["wait --text"] = tool.run("wait", "--text", "Order 1042")
    rows["fail: stale ref"] = tool.run("click", ref("button", "Place order"), fails=True)
    rows["fail: missing element"] = tool.run("click", "#nope", fails=True)
    rows["fail: timeout"] = tool.run("wait", "--text", "never shown", "--timeout", "1000",
                                     fails=True)
    rows["fail: usage"] = tool.run("click", fails=True)


def mcp_rows(tool, here, rows):
    with tool.mcp() as server:
        for name in ("login", "news", "checkout"):
            server.open(f"{here}/{name}.html")
            rows[f"mcp snapshot interactive {name}"] = server.snapshot(True)
        server.open(f"{here}/order.html")
        shot = server.snapshot(True)
        rows["mcp fill"] = server.fill(tool.ref(shot, "textbox", "Name"), "Ada")
        rows["mcp click"] = server.click(tool.ref(shot, "checkbox", "I agree to the terms"))
        rows["mcp get text"] = server.text("h1")
        rows["mcp fail: missing element"] = server.click("#nope", fails=True)


def measure(tool, here, names):
    rows = {}
    fixed(tool, rows)
    page_rows(tool, here, names, rows)
    action_rows(tool, here, rows)
    tool.close()
    mcp_rows(tool, here, rows)
    tool.close()
    rows["task: cli"] = token_flow.task_cli(tool, here)
    tool.close()
    rows["task: mcp"] = token_flow.task_mcp(tool, here)
    tool.close()
    rows["task: cli with the skill"] = rows["skill"] + rows["task: cli"]
    rows["task: mcp with instructions and tools/list"] = (
        rows["mcp instructions"] + rows["mcp tools/list"] + rows["task: mcp"])
    return rows


def table(results, names):
    def cell(row, name):
        text = results[name].get(row)
        return None if text is None else (tokens(text), len(text.encode()))

    rows = dict.fromkeys(row for name in names for row in results[name])
    head = "| row | " + " | ".join(f"{n} tokens (bytes)" for n in names)
    lines = [head + " | stophium / agent-browser |", "|---|" + "---:|" * (len(names) + 1)]
    for row in rows:
        cells = [cell(row, name) for name in names]
        shown = [f"{c[0]} ({c[1]})" if c else "-" for c in cells]
        mine, theirs = cell(row, "stophium"), cell(row, "agent-browser")
        ratio = f"{mine[0] / theirs[0]:.2f}" if mine and theirs and theirs[0] else "-"
        mark = " ✓" if ratio != "-" and float(ratio) <= 0.5 else ""
        lines.append(f"| {row} | " + " | ".join(shown) + f" | {ratio}{mark} |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--stophium", default="target/release/stophium")
    parser.add_argument("--baseline", help="an earlier stophium build to count beside it")
    parser.add_argument("--agent-browser", default="agent-browser")
    parser.add_argument("--chrome", default=os.environ.get("STOPHIUM_CHROME"))
    parser.add_argument("--pages", default=os.path.expanduser("~/.cache/tmp/pages"))
    parser.add_argument("--json", help="write every output here, by tool and row")
    args = parser.parse_args()
    work = tempfile.mkdtemp(prefix="bt-")
    server, here, names = token_pages.serve(args.pages)
    tools = [Stophium("stophium", args.stophium, work, args.chrome)]
    if args.baseline:
        tools.insert(0, Stophium("main", args.baseline, work, args.chrome))
    tools.append(AgentBrowser("agent-browser", args.agent_browser, work, args.chrome))
    results = {}
    try:
        for tool in tools:
            results[tool.name] = measure(tool, here, names)
    finally:
        for tool in tools:
            tool.close()
        server.shutdown()
        shutil.rmtree(work, ignore_errors=True)
    if args.json:
        with open(args.json, "w") as out:
            json.dump(results, out, indent=1)
    print(table(results, [tool.name for tool in tools]))
    print("\nTokens: tiktoken o200k_base. ✓: stophium needs half the tokens or fewer.")


if __name__ == "__main__":
    main()
