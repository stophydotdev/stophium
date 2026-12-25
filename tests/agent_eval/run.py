"""Compares Stophium with Chrome for an AI agent.

    python3 tests/agent_eval/run.py check   a free test of the harness, tasks and graders with a scripted stand-in
    python3 tests/agent_eval/run.py rehearse   the pilot and full commands with the stand-in, up to the money limit
    python3 tests/agent_eval/run.py pilot   3 tasks on both browsers with the real model, to measure the cost
    python3 tests/agent_eval/run.py full    36 tasks on both browsers, for as many full rounds as the money allows
    python3 tests/agent_eval/run.py normal  30 tasks on ordinary sites without a bot wall, after full, in the same way

pilot, full and normal need STOPHIUM_EVAL_KEY and spend money. Together they stop at $9.50.
"""

import argparse
import concurrent.futures
import hashlib
import http.client
import json
import os
import pathlib
import random
import shutil
import socket
import subprocess
import sys
import threading
import time
import urllib.request

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import egress
import fixtures
import jail
import normal
import report
import tasks
from gate import EFFORT, LIMIT, MAX_OUTPUT, MODEL, UnixServer
from standin import StandIn

BASE, PRIVATE = jail.BASE, pathlib.Path("/var/tmp/stophium-eval-private")
RELEASE = "stophium-159.0.8154.112-1-linux-x64"
RELEASE_URL = f"https://github.com/stophydotdev/stophium/releases/download/v159.0.8154.112-1/{RELEASE}.tar.xz"
RELEASE_SHA256 = "525ceafc3cfcf07d22b1071a5dab88ac0ef4feac70fe52677d1a75e61d0d49fb"
CHROME = pathlib.Path("/opt/pw-browsers/chromium-1243/real/chrome-linux64")
VERSION = "159.0.8154.112"
BROWSERS = {
    "stophium": ["--enable-features=NetworkServiceSandbox"],
    "chrome": [],
}
SLOTS, STEPS, SECONDS, SEED = 2, 15, 240, 20261225
SETTINGS = {
    "model": MODEL, "max_tokens": MAX_OUTPUT, "mode": "ultrafast", "reasoning": EFFORT, "steps": STEPS, "seconds": SECONDS,
    "gate": f"http://127.0.0.1:{jail.PORTS['gate']}", "proxy": f"http://127.0.0.1:{jail.PORTS['egress']}",
}  # fmt: skip


def shell(*command, **options):
    return subprocess.run(command, check=True, text=True, **options)


def setup():
    """Puts copies that `nobody` can read under BASE. Runs again only for what is missing."""
    if os.geteuid():
        sys.exit("Run this as root: it starts the agent as nobody in its own namespaces")
    os.umask(0o022)
    for folder in (BASE, BASE / "work"):
        folder.mkdir(exist_ok=True)
    for folder in (PRIVATE, PRIVATE / "sockets", PRIVATE / "runs"):
        folder.mkdir(mode=0o700, exist_ok=True)
        folder.chmod(0o700)
    if not (BASE / "stophium/chrome").exists():
        download = PRIVATE / "stophium.tar.xz"
        with urllib.request.urlopen(RELEASE_URL) as source, open(download, "wb") as target:
            shutil.copyfileobj(source, target)
        if hashlib.file_digest(open(download, "rb"), "sha256").hexdigest() != RELEASE_SHA256:
            sys.exit("The Stophium download does not match its checksum")
        shell("tar", "-xJf", str(download), "--no-same-owner", "-C", str(BASE))
        (BASE / RELEASE).rename(BASE / "stophium")
        download.unlink()
    if not (BASE / "chrome/chrome").exists():
        shutil.copytree(CHROME, BASE / "chrome-copy")
        (BASE / "chrome-copy").rename(BASE / "chrome")
    if not (BASE / "venv/ready").exists():
        shutil.rmtree(BASE / "venv", ignore_errors=True)
        python = shutil.which("python3.13") or sys.exit("Python 3.13 is missing")
        shell(python, "-m", "venv", str(BASE / "venv"))
        shell(str(BASE / "venv/bin/pip"), "install", "-q", "-r", str(HERE / "requirements.txt"))
        (BASE / "venv/ready").touch()
    shutil.copy(HERE / "agent.py", BASE / "agent.py")
    home = BASE / "home"
    if not home.exists():  # the machine's proxy signs its own certificates, which both browsers must accept
        nss = home / ".pki/nssdb"
        nss.mkdir(parents=True)
        shell("certutil", "-N", "-d", f"sql:{nss}", "--empty-password")
        authority = pathlib.Path("/root/.ccr/agent-proxy-ca.crt")
        if authority.exists():
            shell("certutil", "-A", "-d", f"sql:{nss}", "-n", "proxy", "-t", "C,,", "-i", str(authority))
    shell("chmod", "-R", "a+rX", str(BASE))
    for name in BROWSERS:
        version = subprocess.run([BASE / name / "chrome", "--version"], capture_output=True, text=True,
                                 env={"PATH": "/usr/bin:/bin", "HOME": "/nonexistent"}).stdout  # fmt: skip
        if VERSION not in version:
            sys.exit(f"{name} is {version.strip() or 'not starting'}, not {VERSION}")


class Control(http.client.HTTPConnection):
    """Talks to the gate's control socket."""

    def __init__(self):
        super().__init__("gate")

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(str(PRIVATE / "sockets/control.sock"))

    @classmethod
    def call(cls, method, path, body=None):
        self = cls()
        self.request(method, path, json.dumps(body) if body is not None else None)
        answer = json.loads(self.getresponse().read())
        self.close()
        return answer


class Harness:
    def __init__(self, phase, stand_in=None):
        self.phase, self.stand_in = phase, stand_in
        self.sites, self.logs, self.stop, self.lock = {}, {}, None, threading.Lock()
        name = "ledger-stand-in.jsonl" if stand_in else "ledger.jsonl"
        self.results = PRIVATE / ("results-stand-in.jsonl" if stand_in else "results.jsonl")
        sockets = PRIVATE / "sockets"
        keep = ("HTTPS_PROXY", "https_proxy", "NO_PROXY", "no_proxy", "SSL_CERT_FILE")
        env = {key: os.environ[key] for key in keep if key in os.environ} | {"PATH": "/usr/bin:/bin"}
        command = [sys.executable, "-I", str(HERE / "gate.py"), "--sockets", str(sockets), "--ledger", str(PRIVATE / name), "--slots", str(SLOTS)]
        key = os.environ.pop("STOPHIUM_EVAL_KEY", "")
        if stand_in:
            command += ["--stand-in", stand_in.url]
            env = {"PATH": env["PATH"]}
        else:
            env["STOPHIUM_EVAL_KEY"] = key
        self.gate = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=env)
        if self.gate.stdout.readline().strip() != "ready":
            sys.exit("The gate did not start, so nothing ran")
        for slot in range(SLOTS):
            self.logs[slot] = egress.new_log()
            servers = {"egress": egress.handler(self.logs[slot])}
            servers |= dict.fromkeys(("site", "other"), fixtures.handler(lambda slot=slot: self.sites[slot]))
            for kind, handler in servers.items():
                threading.Thread(target=UnixServer(sockets / f"{kind}{slot}.sock", handler).serve_forever, daemon=True).start()

    def close(self):
        self.gate.stdin.close()
        self.gate.wait(10)

    def one(self, slot, task, browser, round_number, truth, seed):
        run = f"{self.phase}-{round_number}-{task.name}-{browser}"
        folder = PRIVATE / "runs" / f"{'stand-in-' if self.stand_in else ''}{run}"
        shutil.rmtree(folder, ignore_errors=True)
        files = folder / "work/files"
        files.mkdir(parents=True)
        shutil.copytree(BASE / "home", folder / "work/home")
        for name, content in task.files.items():
            (files / name).write_text(content)
        shell("chown", "-R", f"{jail.NOBODY}:{jail.NOBODY}", str(folder / "work"))
        site = self.sites[slot] = fixtures.Site(seed)
        self.logs[slot].clear()
        prompt = f"{task.prompt}\n{tasks.RULES}"
        if self.stand_in:
            self.stand_in.scripts = {**self.stand_in.scripts, task.prompt: task.solve}
        Control.call("POST", "/run", {"slot": slot, "run": run})
        sockets = {kind: PRIVATE / "sockets" / f"{kind}{slot}.sock" for kind in jail.PORTS}
        config = {**SETTINGS, "task": prompt, "browser": str(BASE / browser / "chrome"), "options": BROWSERS[browser]}
        out, err, late = jail.start(folder, sockets, config, SECONDS + 120)
        line = next((line for line in out.splitlines() if line.startswith("RESULT ")), None)
        output = json.loads(line[7:]) if line else {"error": "the agent process ended without a result"}
        (folder / "output.json").write_text(json.dumps({**output, "stderr": err[-20000:], "late": late,
                                                         "hosts": [[*key, count] for key, count in self.logs[slot].items()]}, indent=1))  # fmt: skip
        # Links could point out of the folder, so only plain files count.
        downloads = {f.name: "" for f in (files / "downloads").glob("*") if f.is_file() and not f.is_symlink()}
        # Kept for the review of answers that were read from a screenshot.
        pictures = [f for f in sorted((files / ".browser-use/screenshots").glob("*.jpg")) if f.is_file() and not f.is_symlink()]
        for picture in pictures[:STEPS * 3]:
            shutil.copy(picture, folder / picture.name, follow_symlinks=False)
        shutil.rmtree(folder / "work", ignore_errors=True)
        return {"phase": self.phase, "round": round_number, "task": task.name, "group": task.group, "browser": browser,
                **judge(task, output, site, truth, downloads), **self.costs(run)}  # fmt: skip

    def costs(self, run):
        path = PRIVATE / ("ledger-stand-in.jsonl" if self.stand_in else "ledger.jsonl")
        events = [json.loads(line) for line in path.read_text().splitlines()]
        mine = [event for event in events if event["event"] == "settle" and event.get("run") == run]
        usage = [event["usage"] for event in mine if event.get("usage")]
        total = lambda key: sum(item.get(key) or 0 for item in usage)
        return {"usd": round(sum(event["usd"] for event in mine), 6), "requests": len(mine), "input": total("input_tokens"),
                "cache_write": total("cache_creation_input_tokens"), "cache_read": total("cache_read_input_tokens"),
                "output": total("output_tokens"), "notes": sorted({e["note"] for e in mine if e.get("note")})}  # fmt: skip

    def pair(self, slot, task, round_number, order):
        if self.stop:
            return []
        seed, truth = f"{SEED}-{round_number}-{task.name}", None
        try:
            truth = task.truth(fixtures.Site(seed))
        except Exception as error:
            row = {"phase": self.phase, "round": round_number, "task": task.name, "group": task.group}
            rows = [{**row, "browser": name, "outcome": "excluded", "reason": f"no independent answer: {type(error).__name__}", "usd": 0} for name in order]
            return self.save(rows)
        rows = []
        for browser in order:
            rows += self.save([self.one(slot, task, browser, round_number, truth, seed)])
            row = rows[-1]
            print(f"{row['round']} {row['task']:14} {browser:9} {row['outcome']:13} {row.get('steps')!s:>4} steps ${row['usd']:.4f}  {row['reason'][:110]}", flush=True)
            if row["outcome"] == "budget":
                self.stop = "the money limit was reached"
            elif {"HTTP 401", "HTTP 403"} & set(row.get("notes", ())):
                self.stop = "the API refused the key"
            if self.stop:
                break
        return rows

    def save(self, rows):
        with self.lock, open(self.results, "a") as file:
            file.writelines(json.dumps(row) + "\n" for row in rows)
        return rows

    def round(self, chosen, number):
        """Both browsers of a pair run one after the other, in random order. SLOTS pairs run at a time."""
        rng = random.Random(f"{SEED}-{self.phase}-{number}")
        orders = [["stophium", "chrome"], ["chrome", "stophium"]] * len(chosen)
        orders = orders[: len(chosen)]
        rng.shuffle(orders)
        jobs = list(zip(chosen, orders, strict=True))
        rng.shuffle(jobs)
        free = list(range(SLOTS))

        def work(job):
            with self.lock:
                slot = free.pop()
            try:
                return self.pair(slot, job[0], number, job[1])
            finally:
                with self.lock:
                    free.append(slot)

        with concurrent.futures.ThreadPoolExecutor(SLOTS) as pool:
            return [row for rows in pool.map(work, jobs) for row in rows]


def sandboxed(processes):
    """No process may ask for --no-sandbox, and every page process must run behind the kernel's filter."""
    pages = [item for item in processes if item["kind"] == "renderer"]
    return bool(pages) and all(item["seccomp"] == 2 for item in pages) and not any(item["no_sandbox"] for item in processes)


def judge(task, output, site, truth, downloads):
    """The outcome, by rules fixed before any scored run."""
    answer, status = (output.get("text") or "").strip(), output.get("status")
    shown = [step["text"] for step in output.get("transcript", []) if step["kind"] == "result" and step["tool"] == "python"]
    final = " ".join(f"{page['title']} {page['text']} {page.get('frames', '')}" for page in output.get("pages", []))
    row = {
        "steps": output.get("steps"), "seconds": output.get("seconds"),
        "block": tasks.block_in(" ".join([*shown, final])) or (task in normal.TASKS and normal.block_in(" ".join([*shown, final]))) or None, "sandboxed": sandboxed(output.get("processes", [])),
    }  # fmt: skip
    error = output.get("error") or ""
    if "budget_exhausted" in error or "limit would be passed" in error:
        return {**row, "outcome": "budget", "reason": "the money limit was reached"}
    if status in (None, "error"):
        return {**row, "outcome": "harness error", "reason": error[:300]}
    run = tasks.Run(answer, "\n".join(shown), truth, site, downloads, final, sum("[image]" in text for text in shown))
    try:
        correct, reason = task.grade(run)
    except Exception as failure:
        correct, reason = False, f"the grader failed: {failure!r}"[:200]
    if correct and status == "completed":
        return {**row, "outcome": "correct", "reason": reason}
    if row["block"]:
        return {**row, "outcome": "blocked", "reason": f"{row['block']} block page"}
    if status != "completed" or (output.get("steps") or 0) >= STEPS or (output.get("seconds") or 0) >= SECONDS * 0.9:
        return {**row, "outcome": "limit", "reason": f"{status}: {reason}"[:300]}
    if output.get("success") is False or answer.upper().startswith(("CANNOT", "BLOCKED")):
        return {**row, "outcome": "gave up", "reason": answer[:200]}
    return {**row, "outcome": "wrong", "reason": f"{reason}; answered {answer[:120]!r}"}


def planned(phase, chosen, stand_in=None):
    """The pilot or the full test. With a stand-in it is a free rehearsal in files of its own."""
    mark = "-stand-in" if stand_in else ""
    if not stand_in and not os.environ.get("STOPHIUM_EVAL_KEY"):
        sys.exit("STOPHIUM_EVAL_KEY is not set, so nothing ran and nothing was spent")
    ledger, results = PRIVATE / f"ledger{mark}.jsonl", PRIVATE / f"results{mark}.jsonl"
    before = report.load(results)
    if phase == "pilot" and (before or ledger.exists()):
        sys.exit(f"A pilot already ran. Its results are in {results}")
    if phase != "pilot":
        earlier = {"full": "pilot", "normal": "full"}[phase]
        if not ledger.exists() or not any(row["phase"] == earlier for row in before):
            sys.exit(f"Run {earlier} first, in this same container: the ledger of what it spent must be here")
        if any(row["phase"] == phase for row in before):
            sys.exit(f"The {phase} test already started. Nothing runs twice")
    harness, note = Harness(phase, stand_in), None
    try:
        if phase == "pilot":
            harness.round(chosen, 1)
        else:
            per_round = sum(row["usd"] for row in before) / len({(row["round"], row["task"], row["phase"]) for row in before}) * len(chosen)
            for number in (1, 2, 3):
                state = Control.call("GET", "/state")
                left, need = LIMIT - state["spent"] - state["reserved"], per_round * 1.25
                print(f"Round {number} needs about ${need:.2f} with a margin; ${left:.2f} is left", flush=True)
                if need > left:
                    note = f"round {number} did not start: it needs about ${need:.2f} with a margin and ${left:.2f} was left"
                    break
                per_round = sum(row["usd"] for row in harness.round(chosen, number))
                if harness.stop:
                    break
        state = Control.call("GET", "/state")
    finally:
        harness.close()
    rows = [row for row in report.load(results) if row["phase"] == phase]
    folder = PRIVATE if stand_in else HERE / "results"
    print(report.write(folder / f"{phase}{mark}.md", phase, rows, state, harness.stop or note))
    return rows, state, harness.stop


def rehearse():
    """Runs the pilot cheaply, then makes the stand-in dear so the full test meets the limit part way."""
    for path in PRIVATE.glob("*-stand-in.jsonl"):
        path.unlink()
    stand_in = StandIn()
    planned("pilot", [task for task in tasks.LOCAL if task.name in ("form", "table", "menu")], stand_in)
    stand_in.usage = {"output_tokens": 8000, "cache_creation_input_tokens": 8000}
    with open(PRIVATE / "ledger-stand-in.jsonl", "a") as ledger:
        ledger.write(json.dumps({"event": "carry", "usd": 5.0}) + "\n")
    rows, state, stop = planned("full", tasks.LOCAL, stand_in)
    assert stop == "the money limit was reached", stop
    assert state["spent"] + state["reserved"] <= LIMIT, state
    assert any(row["outcome"] == "budget" for row in rows)
    print("Rehearsal passed. This tests the harness only, not a model.")


def check(options):
    stand_in = StandIn()
    chosen = [task for task in (normal.TASKS if options.normal else tasks.TASKS) if not options.task or task.name in options.task]
    for name in ("ledger-stand-in.jsonl", "results-stand-in.jsonl"):
        (PRIVATE / name).unlink(missing_ok=True)
    harness = Harness("check", stand_in)
    try:
        rows = harness.round(chosen, 0)
        state = Control.call("GET", "/state")
    finally:
        harness.close()
    if not options.task:
        report.write(HERE / f"results/harness-check{'-normal' if options.normal else ''}.md", "check", rows, state, harness.stop)
    print(json.dumps({key: value for key, value in state.items() if key != "first"}))
    print("What the agent asked for:", json.dumps(next(iter(state["first"].values()), None)))
    print("Requests the real model would refuse:", sorted(set(stand_in.problems)) or "none")
    count = lambda name: sum(row["outcome"] == "correct" for row in rows if row["browser"] == name)
    print({name: f"{count(name)}/{len(chosen)}" for name in BROWSERS})


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("phase", choices=("setup", "check", "rehearse", "pilot", "full", "normal"))
    parser.add_argument("--task", action="append", help="check only this task")
    parser.add_argument("--normal", action="store_true", help="check the tasks on ordinary sites")
    options = parser.parse_args()
    setup()
    if options.phase == "check":
        check(options)
    elif options.phase == "rehearse":
        rehearse()
    elif options.phase == "pilot":
        planned("pilot", [task for task in tasks.TASKS if task.name in tasks.PILOT])
    elif options.phase == "full":
        planned("full", tasks.TASKS)
    elif options.phase == "normal":
        planned("normal", normal.TASKS)


if __name__ == "__main__":
    main()
