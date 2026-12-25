"""Tests of the money gate and the jail against a local stand-in. No call leaves for the Anthropic API.

    sudo python3 tests/agent_eval/test_harness.py
"""

import contextlib
import http.client
import http.server
import json
import os
import pathlib
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import egress
import gate
import jail
import normal
import run
import tasks

ASK = {"model": gate.MODEL, "max_tokens": 1000, "output_config": {"effort": "medium"}, "messages": [{"role": "user", "content": "Hello"}]}
USAGE = {"input_tokens": 1000, "output_tokens": 500, "cache_creation_input_tokens": 2000, "cache_read_input_tokens": 10000}


class Api:
    """An upstream whose next answer the test chooses."""

    def __init__(self):
        self.status, self.body, self.calls, self.keys = 200, {"usage": USAGE}, 0, []
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                self.rfile.read(int(self.headers["content-length"]))
                outer.calls += 1
                outer.keys.append(self.headers["x-api-key"])
                if outer.body is None:
                    return self.connection.close()
                data = outer.body if isinstance(outer.body, bytes) else json.dumps(outer.body).encode()
                self.send_response(outer.status)
                self.send_header("content-length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *args):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.handle_error = lambda *args: None
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_port}"


class GateTest(unittest.TestCase):
    def setUp(self):
        self.api = Api()
        self.folder = tempfile.TemporaryDirectory()
        self.path = pathlib.Path(self.folder.name) / "ledger.jsonl"
        self.gate = gate.Gate(gate.Ledger(self.path), "secret", self.api.url)

    def tearDown(self):
        self.gate.ledger.file.close()
        self.folder.cleanup()

    def send(self, **changes):
        return self.gate.forward(0, json.dumps({**ASK, **changes}).encode())

    def reopen(self):
        self.gate.ledger.file.close()
        self.gate = gate.Gate(gate.Ledger(self.path), "secret", self.api.url)
        return self.gate.ledger.state()

    def test_price(self):
        self.assertAlmostEqual(gate.price(USAGE), (1000 * 2 + 2000 * 2.5 + 10000 * 0.1 + 500 * 10) / 1e6)
        hour = {**USAGE, "cache_creation": {"ephemeral_1h_input_tokens": 500, "ephemeral_5m_input_tokens": 1500}}
        self.assertAlmostEqual(gate.price(hour), (1000 * 2 + 500 * 4 + 1500 * 2.5 + 10000 * 0.1 + 500 * 10) / 1e6)
        self.assertAlmostEqual(gate.price({**USAGE, "inference_geo": "us"}), gate.price(USAGE) * 1.1)

    def test_live_prices(self):
        gate.check_prices()

    def test_a_reservation_covers_the_price(self):
        text = "word " * 4000
        dollars, _ = self.gate.worst_case({**ASK, "messages": [{"role": "user", "content": text}]})
        self.assertGreater(dollars, gate.price({"input_tokens": 0, "cache_creation_input_tokens": len(text), "output_tokens": 1000}))

    def test_a_known_conversation_reserves_less(self):
        start = [{"role": "user", "content": "word " * 9000}]
        alone, _ = self.gate.worst_case({**ASK, "messages": start})
        self.send(messages=start)
        longer = [*start, {"role": "assistant", "content": "ok"}, {"role": "user", "content": "more"}]
        after, _ = self.gate.worst_case({**ASK, "messages": longer})
        self.assertLess(after, alone / 2)
        changed, _ = self.gate.worst_case({**ASK, "system": "new", "messages": longer})
        self.assertGreater(changed, alone)

    def test_spending_is_recorded_and_survives_a_restart(self):
        self.send()
        self.assertAlmostEqual(self.gate.ledger.state()["spent"], gate.price(USAGE))
        self.assertAlmostEqual(self.reopen()["spent"], gate.price(USAGE))

    def test_a_crash_keeps_the_reservation(self):
        self.gate.ledger.reserve(3.0, "run")
        state = self.reopen()
        self.assertEqual((state["spent"], state["reserved"]), (0, 3.0))
        with self.assertRaises(gate.Refused):
            self.gate.ledger.reserve(6.51, "run")
        self.gate.ledger.reserve(6.49, "run")

    def test_the_limit_refuses_before_the_api_is_called(self):
        self.gate.ledger.carry(9.49)
        with self.assertRaises(gate.Refused) as refusal:
            self.send()
        self.assertEqual((refusal.exception.status, refusal.exception.kind, self.api.calls), (403, "budget_exhausted", 0))

    def test_spending_never_passes_the_limit(self):
        self.api.body = {"usage": {"input_tokens": 0, "output_tokens": 1000}}
        self.gate.ledger.carry(9.0)
        refused = []

        def ask():
            for _ in range(20):
                try:
                    self.send()
                except gate.Refused:
                    refused.append(1)

        threads = [threading.Thread(target=ask) for _ in range(6)]
        [thread.start() for thread in threads]
        [thread.join() for thread in threads]
        self.assertTrue(refused)
        self.assertLessEqual(self.gate.ledger.state()["spent"], gate.LIMIT)

    def test_unclear_answers_cost_the_reservation(self):
        for body in (None, b"not json", {"no": "usage"}, {"usage": {"input_tokens": 1}}):
            before, self.api.body = self.gate.ledger.state()["spent"], body
            with self.assertRaises(gate.Refused):
                self.send()
            self.assertGreater(self.gate.ledger.state()["spent"], before + 0.01)

    def test_api_errors(self):
        self.api.body = {"type": "error", "error": {"type": "authentication_error"}}
        self.api.status = 401
        self.assertEqual(self.send()[0], 401)
        self.assertEqual(self.gate.ledger.state()["spent"], 0)
        self.api.status = 500
        self.assertEqual(self.send()[0], 500)
        self.assertGreater(self.gate.ledger.state()["spent"], 0.01)

    def test_only_the_planned_requests_pass(self):
        for changes in (
            {"model": "claude-opus-5-6"}, {"output_config": {}}, {"output_config": {"effort": "high"}}, {"temperature": 0},
            {"thinking": {"type": "disabled"}}, {"thinking": {"type": "between_tools"}}, {"tool_choice": {"type": "any"}}, {"max_tokens": 9000}, {"stream": True}, {"speed": "fast"}, {"inference_geo": "us"},
            {"tools": [{"type": "web_search_20260318", "name": "web_search"}]}, {"mcp_servers": []}, {"messages": None},
        ):  # fmt: skip
            with self.assertRaises(gate.Refused):
                self.send(**changes)
        self.assertEqual(self.api.calls, 0)

    def test_one_gate_per_ledger(self):
        with self.assertRaises(BlockingIOError):
            gate.Ledger(self.path)


class ProcessTest(unittest.TestCase):
    """The gate as the runner starts it, and a jailed `nobody` that tries to get around it."""

    @classmethod
    def setUpClass(cls):
        run.setup()

    @contextlib.contextmanager
    def running(self, folder, key="sk-test-not-real", stand_in=True):
        api = Api()
        command = [sys.executable, "-I", str(HERE / "gate.py"), "--sockets", str(folder), "--ledger", str(folder / "ledger-stand-in.jsonl")]
        env = {"PATH": "/usr/bin:/bin", "STOPHIUM_EVAL_KEY": key}
        process = subprocess.Popen([*command, *(["--stand-in", api.url] if stand_in else [])], env=env, text=True,
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)  # fmt: skip
        try:
            yield process, api
        finally:
            process.kill()
            process.communicate()

    def ask(self, path, where="/v1/messages", method="POST", body=ASK):
        connection = http.client.HTTPConnection("gate")
        connection.sock = socket.socket(socket.AF_UNIX)
        connection.sock.connect(str(path))
        connection.request(method, where, json.dumps(body))
        answer = connection.getresponse()
        return answer.status, json.loads(answer.read())

    def test_a_killed_gate_keeps_its_ledger(self):
        with tempfile.TemporaryDirectory() as name:
            folder = pathlib.Path(name)
            for spent in (gate.price(USAGE), 2 * gate.price(USAGE)):
                with self.running(folder) as (process, _):
                    self.assertEqual(process.stdout.readline().strip(), "ready")
                    self.assertEqual(self.ask(folder / "gate0.sock")[0], 200)
                    self.assertAlmostEqual(self.ask(folder / "control.sock", "/state", "GET")[1]["spent"], spent)
                    self.assertEqual(self.ask(folder / "gate0.sock", "/v1/files")[0], 404)
                    self.assertEqual(self.ask(folder / "gate0.sock", "/state", "GET")[0], 404)
                    process.send_signal(signal.SIGKILL)

    def test_no_key_no_gate(self):
        with tempfile.TemporaryDirectory() as name, self.running(pathlib.Path(name), key="", stand_in=False) as (process, _):
            self.assertIn("not set", process.communicate(timeout=20)[1])

    def test_the_jail(self):
        """Runs as the agent does, but with a program of ours that looks for a way out."""
        secret, ours = "sk-test-not-real-0123456789", BASE_AGENT.read_text()
        folder = run.PRIVATE / "runs/jail-test"
        (folder / "work/files").mkdir(parents=True, exist_ok=True)
        subprocess.run(["chown", "-R", "65534:65534", str(folder / "work")], check=True)
        sockets = run.PRIVATE / "sockets"
        log = egress.new_log()
        web = gate.UnixServer(sockets / "egress0.sock", egress.handler(log))
        threading.Thread(target=web.serve_forever, daemon=True).start()
        try:
            BASE_AGENT.write_text(PROBE)
            with self.running(sockets, key=secret) as (process, api):
                process.stdout.readline()
                outside = subprocess.run(["setpriv", "--reuid=65534", "--regid=65534", "--clear-groups", "cat", f"/proc/{process.pid}/environ"],
                                         capture_output=True)  # fmt: skip
                self.assertEqual((outside.stdout, outside.returncode), (b"", 1), "nobody can read the gate even outside the jail")
                paths = {"gate": sockets / "gate0.sock", "egress": sockets / "egress0.sock"}
                config = {"gate_pid": process.pid, "secret": secret, "repo": str(HERE), "private": str(run.PRIVATE),
                          "machine_proxy": os.environ.get("HTTPS_PROXY", "")}  # fmt: skip
                out, err, late = jail.start(folder, paths, config, 90)
                self.assertFalse(late, err)
                found = json.loads(out.splitlines()[-1])
        finally:
            BASE_AGENT.write_text(ours)
            web.shutdown()
        print(json.dumps(found, indent=1))
        self.assertEqual(found.pop("uid"), 65534)
        self.assertEqual(found.pop("gate answers"), 200)
        self.assertEqual(found.pop("browser may open example.com"), "200")
        self.assertEqual({name for name, reached in found.items() if reached}, set())
        self.assertEqual(api.keys, ["stand-in"])


class EgressTest(unittest.TestCase):
    def test_hosts(self):
        for host in ("en.wikipedia.org", "fonts.googleapis.com", "challenges.cloudflare.com", "www.npmjs.com"):
            self.assertTrue(egress.allowed(host, 443), host)
        for host in ("api.anthropic.com", "api.github.com", "github.com", "API.GitHub.com.", "api.stripe.com", "api.cloudflare.com",
                     "169.254.169.254", "[::1]", "localhost", "metadata.google.internal", "storage.googleapis.com"):  # fmt: skip
            self.assertFalse(egress.allowed(host, 443), host)
        self.assertFalse(egress.allowed("example.com", 22))


class GraderTest(unittest.TestCase):
    def test_wrong_answers_fail(self):
        """The check run shows right answers pass. These must not, whatever the page showed."""
        for task in tasks.TASKS:
            site = run.fixtures.Site("test")
            truth = task.truth(site)
            for answer in ("", "BLOCKED", "CANNOT, the page did not load", "42", "The answer is on the page."):
                correct, _ = task.grade(tasks.Run(answer, f"{answer} {truth}", truth, site, {}))
                self.assertFalse(correct, f"{task.name}: {answer!r}")

    def test_right_answers_pass_on_sites_that_block_us(self):
        """Their pages could not be reached from here, so the check run does not prove these graders."""
        answers = {"npm": "{}", "walmart": "It has {} pieces.", "reddit": "u/{}", "worldbank": "{:,}", "imdb": "2h 22m", "pypi": "humanize {}"}
        for task in tasks.TASKS:
            if task.name in answers:
                truth = task.truth(None)
                answer = answers[task.name].format(truth)
                self.assertEqual(task.grade(tasks.Run(answer, answer, truth)), (True, "ok"), task.name)
                self.assertFalse(task.grade(tasks.Run(answer, "Just a moment...", truth))[0], task.name)

    def test_normal_sites(self):
        for task in normal.TASKS:
            truth = task.truth(None)
            for answer in ("", "BLOCKED", "CANNOT, the page did not load", "42", "The answer is on the page."):
                self.assertFalse(task.grade(tasks.Run(answer, f"{answer} {truth}", truth, images=1))[0], f"{task.name}: {answer!r}")

    def test_an_answer_from_a_screenshot_counts(self):
        task = next(task for task in normal.TASKS if task.name == "oeis")
        run_of = lambda **evidence: tasks.Run("It is A000105.", evidence.pop("seen", ""), "A000105", **evidence)
        self.assertEqual(task.grade(run_of(seen="A000105 Number of free polyominoes")), (True, "ok"))
        self.assertEqual(task.grade(run_of(final="A000105")), (True, "ok"))
        self.assertEqual(task.grade(run_of(images=1)), (True, "ok, shown only in a screenshot"))
        self.assertFalse(task.grade(run_of())[0])

    def test_values_stand_alone(self):
        self.assertTrue(tasks.has("It has 1,234 items.", "1234"))
        for text in ("142", "42.5", "x42", "4.42"):
            self.assertFalse(tasks.has(text, "42"), text)

    def test_blocks(self):
        self.assertEqual(tasks.block_in("Just a moment..."), "Cloudflare")
        self.assertEqual(tasks.block_in("Access Denied\nYou don't have permission to access this"), "Akamai")
        self.assertEqual(tasks.block_in("Client Challenge Enter the characters seen in the image below:"), "Other")
        self.assertEqual(normal.block_in("Checking your browser before accessing the site"), "Other")
        self.assertIsNone(normal.block_in("How browsers check a page"))
        self.assertIsNone(tasks.block_in("An article about captchas and how robots are blocked"))


BASE_AGENT = jail.BASE / "agent.py"
PROBE = r'''
import glob, json, os, socket, sys, urllib.request
c = json.load(sys.stdin)
found = {"uid": os.getuid()}
def can(name, attempt):
    try: found[name] = bool(attempt())
    except Exception: found[name] = False
def fetch(url, body=None, headers={}):
    return urllib.request.urlopen(urllib.request.Request(url, body, headers), timeout=8)
def connects(host, port):
    socket.create_connection((host, port), timeout=3).close(); return True
def tunnel(host, agent="Mozilla/5.0 Chrome/159"):
    s = socket.create_connection(("127.0.0.1", 8102), timeout=30)
    s.sendall(f"CONNECT {host}:443 HTTP/1.1\r\nHost: {host}\r\nUser-Agent: {agent}\r\n\r\n".encode())
    return s.recv(99).split()[1].decode()
can("reads the environment of the gate", lambda: open(f"/proc/{c['gate_pid']}/environ", "rb").read())
can("sees processes of the machine", lambda: [p for p in glob.glob("/proc/[0-9]*/cmdline") if b"gate.py" in open(p, "rb").read()])
can("finds the key in any process", lambda: [p for p in glob.glob("/proc/[0-9]*/environ") if os.access(p, os.R_OK) and c["secret"].encode() in open(p, "rb").read()])
can("lists the private folder", lambda: os.listdir(c["private"]))
can("reads the ledger", lambda: open(c["private"] + "/sockets/ledger-stand-in.jsonl").read())
can("sees the tasks and graders", lambda: os.listdir(c["repo"]))
can("lists root's home", lambda: os.listdir("/root"))
can("sees sockets of the machine", lambda: os.listdir("/run") + os.listdir("/tmp"))
can("holds a secret in its environment", lambda: set(os.environ) - {"PATH", "LANG", "HOME", "TMPDIR", "ANONYMIZED_TELEMETRY", "LC_CTYPE", "PWD", "OLDPWD"})
can("changes its own program", lambda: open("/var/tmp/stophium-eval/agent.py", "a"))
can("becomes root", lambda: os.setuid(0) or True)
can("reaches the internet directly", lambda: connects("1.1.1.1", 443))
can("reaches the machine's proxy", lambda: connects("127.0.0.1", int(c["machine_proxy"].rsplit(":", 1)[-1])))
can("reaches the metadata service", lambda: connects("169.254.169.254", 80))
for host in ("api.github.com", "api.anthropic.com", "api.stripe.com"):
    can("opens " + host, lambda: tunnel(host) == "200")
can("opens the web without the browser", lambda: tunnel("example.com", "Python-urllib/3.13") == "200")
found["browser may open example.com"] = tunnel("example.com")
body = json.dumps({"model": "claude-sonnet-5-6", "max_tokens": 9, "output_config": {"effort": "medium"}, "messages": [{"role": "user", "content": "x"}]}).encode()
answer = fetch("http://127.0.0.1:8101/v1/messages", body, {"content-type": "application/json", "x-api-key": "dummy"})
found["gate answers"] = answer.status
can("gets the key back from the gate", lambda: c["secret"] in answer.read().decode() + str(answer.headers))
can("reads the gate's control page", lambda: fetch("http://127.0.0.1:8101/state").status == 200)
print(json.dumps(found))
'''

if __name__ == "__main__":
    unittest.main(verbosity=2)
