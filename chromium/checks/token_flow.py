"""The tools bench_tokens.py drives, on the command line and over MCP, and the task it runs end
to end in each: sign in on the saved login page, open a result on the saved search page, read
the saved repository page. Every reply is kept, since the agent reads all of it."""

import json
import os
import re
import shutil
import subprocess


class Mcp:
    """An MCP server on pipes, one JSON-RPC line each way; `read` keeps every tool result."""

    def __init__(self, argv, env, session):
        self.process = subprocess.Popen(argv + ["mcp"], env=env, stdin=subprocess.PIPE,
                                        stdout=subprocess.PIPE, text=True)
        self.asked, self.session, self.read, self.tab = 0, session, [], None
        self.started = self.ask("initialize", {
            "protocolVersion": "2025-06-18", "capabilities": {},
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

    def call(self, tool, arguments, fails=False):
        result = self.ask("tools/call", {"name": tool, "arguments": {**self.session, **arguments}})
        text = "\n".join(part.get("text", "") for part in result["content"])
        if bool(result.get("isError")) != fails:
            raise RuntimeError(f"{tool} {arguments}: {text[:400]}")
        self.read.append(text)
        return text

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.stdin.close()
        self.process.wait(timeout=60)


class StophiumMcp(Mcp):
    def open(self, url):
        text = self.call("open", {"url": url})
        found = re.search(r'"tab":\s*"(\w+)"|\b([0-9A-F]{8})\b', text)
        self.tab = {"tab": found.group(1) or found.group(2)}
        return text

    def snapshot(self, interactive):
        return self.call("snapshot", {**self.tab, "interactive": interactive})

    def fill(self, ref, text):
        return self.call("act", {**self.tab, "action": "fill", "ref": ref, "text": text})

    def click(self, ref, fails=False):
        return self.call("act", {**self.tab, "action": "click", "ref": ref}, fails)

    def text(self, selector):
        return self.call("get", {**self.tab, "what": "text", "ref": selector})

    def wait_text(self, text):
        return self.call("wait", {**self.tab, "text": text})


class AgentBrowserMcp(Mcp):
    def open(self, url):
        return self.call("agent_browser_open", {"url": url})

    def snapshot(self, interactive):
        return self.call("agent_browser_snapshot", {"interactive": interactive})

    def fill(self, ref, text):
        return self.call("agent_browser_fill", {"selector": ref, "text": text})

    def click(self, ref, fails=False):
        return self.call("agent_browser_click", {"selector": ref}, fails)

    def text(self, selector):
        return self.call("agent_browser_get_text", {"selector": selector})

    def wait_text(self, text):
        return self.call("agent_browser_wait_for_text", {"text": text})


class Tool:
    """One tool's command line, in a session of its own."""

    uncapped = ()

    def __init__(self, name, binary, env):
        self.name, self.env = name, env
        self.argv = [shutil.which(binary) or os.path.abspath(binary), "--session", "tok"]

    def run(self, *args, fails=False):
        done = subprocess.run(self.argv + list(args), env=self.env, capture_output=True,
                              text=True, timeout=180)
        if (done.returncode != 0) != fails:
            raise RuntimeError(f"{self.name} {' '.join(args)}: {done.stderr or done.stdout}")
        return done.stdout + done.stderr

    def close(self):
        subprocess.run(self.argv + ["close"], env=self.env, capture_output=True, timeout=60)

    def mcp_lists(self):
        with self.mcp() as server:
            listed = server.ask("tools/list", {})["tools"]
            compact = json.dumps(listed, separators=(",", ":"), ensure_ascii=False)
            return server.started.get("instructions", ""), compact


class Stophium(Tool):
    uncapped = ("--max-chars", "100000000")

    def __init__(self, name, binary, work, chrome):
        env = dict(os.environ, STOPHIUM_HOME=f"{work}/{name}", STOPHIUM_CHROME=chrome)
        super().__init__(name, binary, env)

    def skill(self):
        return self.run("skills", "get", "core")

    def mcp(self):
        return StophiumMcp(self.argv, self.env, {})

    @staticmethod
    def ref(text, role, name):
        try:
            text = json.loads(text).get("snapshot", text)
        except (ValueError, AttributeError):
            pass
        found = re.search(rf'^\s*(@\S+) (?:\S+ )*?{role} "?{re.escape(name)}', text, re.M)
        if not found:
            raise RuntimeError(f"no {role} {name!r} in {text[:300]!r}")
        return found.group(1)


class AgentBrowser(Tool):
    def __init__(self, name, binary, work, chrome):
        env = dict(os.environ, AGENT_BROWSER_SOCKET_DIR=f"{work}/ab",
                   AGENT_BROWSER_NO_VERSION_CHECK="1", AGENT_BROWSER_EXECUTABLE_PATH=chrome)
        super().__init__(name, binary, env)

    def skill(self):
        """The skill agents install, which says to load `skills get core` before any command."""
        package = os.path.dirname(os.path.dirname(os.path.realpath(self.argv[0])))
        with open(f"{package}/skills/agent-browser/SKILL.md", encoding="utf-8") as stub:
            return stub.read() + self.run("skills", "get", "core")

    def mcp(self):
        return AgentBrowserMcp(self.argv, self.env, {"session": "tok"})

    @staticmethod
    def ref(text, role, name):
        found = re.search(rf'{role} "\s*{re.escape(name)}[^"]*"[^\n]*?ref=(e\d+)', text)
        if not found:
            raise RuntimeError(f"no {role} {name!r} in {text[:300]!r}")
        return "@" + found.group(1)


def task_cli(tool, here):
    read = []

    def step(*args):
        read.append(tool.run(*args))
        return read[-1]

    step("open", f"{here}/flow/login.html")
    shot = step("snapshot", "-i")
    step("fill", tool.ref(shot, "textbox", "Username or email address"), "ada")
    step("fill", tool.ref(shot, "textbox", "Password"), "correct horse")
    step("click", tool.ref(shot, "button", "Sign in"))
    step("wait", "--text", "Search Results")
    shot = step("snapshot", "-i")
    step("click", tool.ref(shot, "link", "pyo3-async-runtimes"))
    step("wait", "--text", "Empowering everyone")
    if "Empowering everyone" not in step("snapshot"):
        raise RuntimeError(f"{tool.name} did not reach the repository page")
    return "".join(read)


def task_mcp(tool, here):
    with tool.mcp() as server:
        server.open(f"{here}/flow/login.html")
        shot = server.snapshot(True)
        server.fill(tool.ref(shot, "textbox", "Username or email address"), "ada")
        server.fill(tool.ref(shot, "textbox", "Password"), "correct horse")
        server.click(tool.ref(shot, "button", "Sign in"))
        server.wait_text("Search Results")
        shot = server.snapshot(True)
        server.click(tool.ref(shot, "link", "pyo3-async-runtimes"))
        server.wait_text("Empowering everyone")
        if "Empowering everyone" not in server.snapshot(False):
            raise RuntimeError(f"{tool.name} did not reach the repository page over MCP")
        return "".join(server.read)
