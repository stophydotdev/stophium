#!/usr/bin/env python3
"""Times commands one by one, in a batch and over MCP, in stophium and in agent-browser.

Each tool opens one local page in its own session, then each round times `get text #out`,
`snapshot -i`, `get title`, `click`, `fill` and `press` three ways: a process per command,
`batch` (the time of a batch of N commands less a batch of one, over N - 1), and an MCP server
answering N tool calls in a row. The tools take turns each round. Every reply is checked against
the page, so a sample is a command that did its work.

  STOPHIUM_CHROME=/usr/lib/chromium/chromium chromium/checks/bench_held.py \\
    --stophium target/release/stophium --baseline /path/to/older/stophium \\
    --agent-browser agent-browser --calls 50 --rounds 5
"""

import argparse
import json
import os
import shutil
import statistics
import subprocess
import tempfile
import time

from harness import serve

PAGE = b"""<!doctype html><title>Form</title><main><h1>Sign up</h1>
<label>Name <input id=name></label> <button id=go type=button>Go</button>
<p id=out>Hello Ada</p><label>Email <input type=email></label></main>"""

COMMANDS = {
    "get text": (["get", "text", "#out"], "Hello Ada"),
    "snapshot -i": (["snapshot", "-i"], "Go"),
    "get title": (["get", "title"], "Form"),
    "click": (["click", "#go"], ""),
    "fill": (["fill", "#name", "Ada"], ""),
    "press": (["press", "Tab"], ""),
}


class Mcp:
    """An MCP server on pipes, one JSON-RPC line each way."""

    def __init__(self, argv, env):
        self.process = subprocess.Popen(argv + ["mcp"], env=env, stdin=subprocess.PIPE,
                                        stdout=subprocess.PIPE, text=True)
        self.asked = 0
        self.ask("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                "clientInfo": {"name": "bench", "version": "1"}})
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0",
                                             "method": "notifications/initialized"}) + "\n")

    def ask(self, method, params):
        self.asked += 1
        line = {"jsonrpc": "2.0", "id": self.asked, "method": method, "params": params}
        self.process.stdin.write(json.dumps(line) + "\n")
        self.process.stdin.flush()
        answer = json.loads(self.process.stdout.readline())
        if "error" in answer:
            raise RuntimeError(f"{method}: {answer['error']}")
        return answer["result"]

    def call(self, tool, arguments):
        result = self.ask("tools/call", {"name": tool, "arguments": arguments})
        text = "".join(part.get("text", "") for part in result["content"])
        if result.get("isError"):
            raise RuntimeError(f"{tool}: {text}")
        return text

    def close(self):
        self.process.stdin.close()
        self.process.wait(timeout=60)


class Tool:
    def __init__(self, name, argv, env):
        self.name, self.argv, self.env = name, argv, env

    def run(self, args, stdin=None):
        done = subprocess.run(self.argv + args, input=stdin, env=self.env, capture_output=True,
                              text=True, timeout=120)
        if done.returncode != 0:
            raise RuntimeError(f"{self.name} {' '.join(args)}: {done.stderr or done.stdout}")
        return done.stdout

    def batch(self, argv, count):
        started = time.perf_counter()
        out = self.run(["--json", "batch"], stdin=json.dumps([argv] * count))
        took = time.perf_counter() - started
        replies = json.loads(out)
        if len(replies) != count or any(self.failed(reply) for reply in replies):
            raise RuntimeError(f"{self.name} batch {argv}: {out[:300]}")
        return took * 1000, json.dumps(replies[-1])


class Stophium(Tool):
    def failed(self, reply):
        return "error" in reply

    def mcp(self, url):
        server = Mcp(self.argv, self.env)
        tab = json.loads(server.call("open", {"url": url}))["tab"]
        calls = {"get text": ("get", {"tab": tab, "what": "text", "ref": "#out"}),
                 "snapshot -i": ("snapshot", {"tab": tab, "interactive": True}),
                 "get title": ("get", {"tab": tab, "what": "title"}),
                 "click": ("act", {"tab": tab, "action": "click", "ref": "#go"}),
                 "fill": ("act", {"tab": tab, "action": "fill", "ref": "#name", "text": "Ada"}),
                 "press": ("act", {"tab": tab, "action": "press", "key": "Tab"})}
        return server, calls


class AgentBrowser(Tool):
    def failed(self, reply):
        return reply.get("error") is not None

    def mcp(self, url):
        """Tools name their session, so they drive the one `close` ends."""
        server = Mcp(self.argv, self.env)
        session = {"session": self.argv[-1]}
        server.call("agent_browser_open", {"url": url, **session})
        calls = {"get text": ("agent_browser_get_text", {"selector": "#out", **session}),
                 "snapshot -i": ("agent_browser_snapshot", {"interactive": True, **session}),
                 "get title": ("agent_browser_get_title", session),
                 "click": ("agent_browser_click", {"selector": "#go", **session}),
                 "fill": ("agent_browser_fill", {"selector": "#name", "text": "Ada", **session}),
                 "press": ("agent_browser_press", {"key": "Tab", **session})}
        return server, calls


def timed(samples, key, expected, run):
    started = time.perf_counter()
    out = run()
    samples.setdefault(key, []).append((time.perf_counter() - started) * 1000)
    if expected not in out:
        raise RuntimeError(f"{key}: {expected!r} not in {out[:300]!r}")


def round_of(tool, url, calls, samples):
    for name, (argv, expected) in COMMANDS.items():
        for _ in range(calls):
            timed(samples, (tool.name, "cli", name), expected, lambda: tool.run(argv))
        one, _ = tool.batch(argv, 1)
        many, last = tool.batch(argv, calls + 1)
        if expected not in last:
            raise RuntimeError(f"{tool.name} batch {name}: {last[:300]}")
        samples.setdefault((tool.name, "batch", name), []).append((many - one) / calls)
    server, tools = tool.mcp(url)
    try:
        for name, (call, arguments) in tools.items():
            expected = COMMANDS[name][1]
            for _ in range(calls):
                timed(samples, (tool.name, "mcp", name), expected,
                      lambda: server.call(call, arguments))
    finally:
        server.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--stophium", default="target/release/stophium")
    parser.add_argument("--baseline", help="an earlier stophium build to time beside it")
    parser.add_argument("--agent-browser")
    parser.add_argument("--chrome", default=os.environ.get("STOPHIUM_CHROME"))
    parser.add_argument("--calls", type=int, default=50)
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--json", help="write every sample here")
    args = parser.parse_args()
    work = tempfile.mkdtemp(prefix="bh-")
    server = serve({"/form.html": PAGE})
    url = f"http://127.0.0.1:{server.server_port}/form.html"
    tools = []
    for name, binary in (("stophium", args.stophium), ("baseline", args.baseline)):
        if binary:
            env = dict(os.environ, STOPHIUM_HOME=f"{work}/{name}", STOPHIUM_CHROME=args.chrome)
            tools.append(Stophium(name, [os.path.abspath(binary), "--session", "b"], env))
    if args.agent_browser:
        env = dict(os.environ, AGENT_BROWSER_SOCKET_DIR=f"{work}/ab",
                   AGENT_BROWSER_NO_VERSION_CHECK="1", AGENT_BROWSER_EXECUTABLE_PATH=args.chrome)
        binary = shutil.which(args.agent_browser) or args.agent_browser
        tools.append(AgentBrowser("agent-browser", [binary, "--session", "b"], env))
    samples = {}
    try:
        for tool in tools:
            tool.run(["open", url])
        for number in range(args.rounds):
            for tool in tools[number % len(tools):] + tools[:number % len(tools)]:
                round_of(tool, url, args.calls, samples)
    finally:
        for tool in tools:
            subprocess.run(tool.argv + ["close"], env=tool.env, capture_output=True, timeout=60)
        server.shutdown()
        shutil.rmtree(work, ignore_errors=True)
    names = [tool.name for tool in tools]
    print("| mode | command | " + " | ".join(f"{n} median / p95 ms" for n in names) + " |")
    print("|---|---|" + "---:|" * len(names))
    for mode in ("cli", "batch", "mcp"):
        for command in COMMANDS:
            cells = []
            for name in names:
                taken = sorted(samples[name, mode, command])
                p95 = taken[min(len(taken) - 1, int(len(taken) * 0.95))]
                cells.append(f"{statistics.median(taken):.2f} / {p95:.2f}")
            print(f"| {mode} | {command} | " + " | ".join(cells) + " |")
    print(f"\n{args.rounds} rounds of {args.calls} calls per tool, mode and command; "
          f"batch samples are one per round. {os.cpu_count()} CPUs, "
          f"load average {os.getloadavg()[0]:.1f} at the end.")
    if args.json:
        with open(args.json, "w") as out:
            json.dump([{"tool": t, "mode": m, "command": c, "ms": [round(x, 3) for x in v]}
                       for (t, m, c), v in samples.items()], out, indent=1)


if __name__ == "__main__":
    main()
