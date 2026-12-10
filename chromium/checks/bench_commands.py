#!/usr/bin/env python3
"""Times each command stophium and Vercel's agent-browser both have, one process each, on a
local page: wall time and CPU (the command, agent-browser's daemon and the browser) per command,
and memory per session (PSS of browser and daemon; one command's peak RSS, polled untimed).

Each round opens the page, takes `snapshot -i` for refs and runs COMMANDS in order; the tools
take turns going first. A command that fails, or prints other than the page shows, is an error.
`+set` rows run under `set media dark`, which stophium holds while each command runs.
`--keep` adds `kept`, --stophium with STOPHIUM_KEEP=1; its CPU and memory count its keeper.

  STOPHIUM_CHROME=/usr/lib/chromium/chromium chromium/checks/bench_commands.py \\
    --stophium target/release/stophium --agent-browser agent-browser
"""

import argparse
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

import bench_pages
import harness
from bench_procs import on_cpu, pss, read, tree

EXTRAS = "<button id=ask onclick=\"out.textContent=confirm('Sure?')\">Ask</button><input type=file id=file>"

# name | stophium [| agent-browser, when it differs [| what the output holds]]; `;` runs two, and
# a row named `-` runs untimed
COMMANDS = """snapshot | snapshot | | Sign up
get text | get text #out | | waiting
get html | get html #out | | waiting
get value | get value {name}
get attr | get attr #name id | | name
get title | get title | | Form
get url | get url | | form.html
get count | get count input | | 4
get box | get box #go
get styles | get styles #go color | | color
is visible | is visible #go | | true
is enabled | is enabled #go | | true
is checked | is checked {agree} | | false
fill | fill {name} Ada
click | click {go}
get text (changed) | get text #out | | Hello Ada
type | type {email} hi
press | press Tab
keydown | keydown Shift
keyup | keyup Shift
keyboard type | keyboard type hi
hover | hover {go}
focus | focus {name}
dblclick | dblclick {go}
check | check {agree}
uncheck | uncheck {agree}
select | select {plan} Pro
scroll | scroll down 100
scrollintoview | scrollintoview {go}
mouse move | mouse move 10 10
drag | drag {go} #out
upload | upload #file upload.txt
find | find label Name fill Ada
wait ms | wait 1
wait element | wait --ref #go | wait #go
wait text | wait --text Sign
wait fn | wait --fn true
eval | eval 1+1 | | 2
dialog | dialog accept; click #ask | click #ask; dialog accept
dialog (answered) | get text #out | | true
screenshot | screenshot shot.png
pdf | pdf page.pdf
cookies set | cookies set k v
cookies | cookies | | k
storage set | storage local set k v
storage | storage local | | k
state save | state save state.json
network requests | network requests
network route | network route */no --abort
network unroute | network unroute */no
console | console
errors | errors
highlight | highlight #go
- | highlight | get title
tab list | tab list | | form.html
tab new | tab new
tab close | tab close
window new | window new
window close | tab close
set media | set media dark
get text +set | get text #out | | true
snapshot -i +set | snapshot -i | | Go
fill +set | fill {name} Ada
click +set | click {go}
back | back
forward | forward
reload | reload"""

REFS = {"name": ("textbox", "Name"), "go": ("button", "Go"), "email": ("textbox", "Email"),
        "plan": ("combobox", "Plan"), "agree": ("checkbox", "I agree to the terms")}


class Tool:
    def __init__(self, name, argv, env, ours):
        self.name, self.argv, self.env, self.ours = name, argv, env, ours
        self.hwm = self.spent = 0
        self.keepers = []

    def root(self):
        """Stophium's browser, or agent-browser's daemon, which started its browser."""
        try:
            if self.ours:
                return json.loads(read(f"{self.env['STOPHIUM_HOME']}/sessions/bench.json"))["pid"]
            return int(read(f"{self.env['AGENT_BROWSER_SOCKET_DIR']}/bench.pid"))
        except (ValueError, KeyError):
            return None

    def run(self, words, cwd, poll=False):
        """One command's milliseconds, output and CPU nanoseconds."""
        pids = tree(self.root()) + self.keepers
        before = on_cpu(pids)
        started = time.perf_counter()
        child = subprocess.Popen([*self.argv, *words], cwd=cwd, env=self.env, text=True,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        while poll and child.poll() is None:
            hwm = re.search(r"VmHWM:\s+(\d+)", read(f"/proc/{child.pid}/status"))
            self.hwm = max(self.hwm, int(hwm.group(1)) if hwm else 0)
        out, err = child.communicate()
        took = (time.perf_counter() - started) * 1000
        spent = (os.times().children_user + os.times().children_system) * 1e9
        after = on_cpu(pids)
        ran = sum(after[pid] - before[pid] for pid in after.keys() & before.keys())
        cpu, self.spent = ran + spent - self.spent, spent
        if child.returncode != 0:
            raise RuntimeError(f"{self.name} {' '.join(words)}: {err or out}")
        return took, out, cpu

    def ref(self, text, role, name):
        """The ref `snapshot -i` printed for the element."""
        if not self.ours:
            found = re.search(rf'{role} " ?{re.escape(name)} ?".*?ref=(e\d+)', text)
            return found and "@" + found.group(1)
        found = re.search(rf'^\s*(@e\d+[a-z]{{3}}) {role} "{re.escape(name)}"', text, re.M)
        return found and found.group(1)


def flow(tool, urls, cwd, poll=False):
    """One round: (milliseconds, CPU nanoseconds) by command."""
    tool.run(["open", urls["big"]], cwd)
    took, _, cpu = tool.run(["open", urls["form"]], cwd)
    timings = {"open": (took, cpu)}
    took, snapshot, cpu = tool.run(["snapshot", "-i"], cwd, poll)
    timings["snapshot -i"] = (took, cpu)
    refs = {key: tool.ref(snapshot, *wanted) for key, wanted in REFS.items()}
    if not all(refs.values()):
        raise RuntimeError(f"{tool.name} snapshot -i: {refs}")
    for row in COMMANDS.splitlines():
        name, ours, theirs, expected = ([part.strip() for part in row.split("|")] + ["", ""])[:4]
        took, out, cpu = 0.0, "", 0
        for words in (ours if tool.ours or not theirs else theirs).split(";"):
            more, out, used = tool.run(words.format(**refs).split(), cwd, poll)
            took, cpu = took + more, cpu + used
        if expected not in out:
            raise RuntimeError(f"{tool.name} {name}: no {expected!r} in {out[:200]!r}")
        timings.update({name: (took, cpu)} if name != "-" else {})
    tool.run(["set", "clear"] if tool.ours else ["set", "media", "light"], cwd)
    return timings


def tools(args, work):
    env = lambda **more: dict(os.environ, **more)
    chosen = [Tool(name, [os.path.abspath(binary), "--session", "bench"],
                   env(STOPHIUM_HOME=f"{work}/{name}", STOPHIUM_CHROME=args.chrome, **keep), True)
              for name, binary, keep in (("stophium", args.stophium, {}),
                                         ("kept", args.keep and args.stophium, {"STOPHIUM_KEEP": "1"}),
                                         ("baseline", args.baseline, {}))
              if binary]
    if args.agent_browser:
        binary = shutil.which(args.agent_browser) or os.path.abspath(args.agent_browser)
        chosen.append(Tool("agent-browser", [binary, "--session", "bench"], env(
            AGENT_BROWSER_SOCKET_DIR=f"{work}/ab", AGENT_BROWSER_NO_VERSION_CHECK="1",
            AGENT_BROWSER_EXECUTABLE_PATH=args.chrome), False))
    return chosen


def report(names, samples, memory, errors, rounds):
    print("| command | " + " | ".join(f"{n} median / p95 ms" for n in names) + " | "
          + " | ".join(f"{n} CPU ms" for n in names) + " |\n|---|" + "---:|" * 2 * len(names))
    for command in dict.fromkeys(c for tool in samples.values() for c in tool):
        cells, cpus = [], []
        for runs in (samples[name].get(command, [(0, 0)]) for name in names):
            taken = sorted(t for t, _ in runs)
            p95 = taken[min(len(taken) - 1, -(-95 * len(taken) // 100) - 1)]
            cells.append(f"{statistics.median(taken):.1f} / {p95:.1f}")
            cpus.append(f"{statistics.median(c / 1e6 for _, c in runs):.1f}")
        print(f"| {command} | " + " | ".join(cells + cpus) + " |")
    print("\n| tool | browser PSS MB | daemon PSS MB | command RSS MB |\n|---|---:|---:|---:|")
    for name, used in memory.items():
        print(f"| {name} | {used['browser']} | {used['daemon']} | {used['command']} |")
    print(f"\n{rounds} rounds, taking turns. {os.cpu_count()} CPUs, load average "
          f"{os.getloadavg()[0]:.1f} at the end. Errors: { {n: len(e) for n, e in errors.items()} }")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--rounds", type=int, default=10)
    parser.add_argument("--stophium", default="target/release/stophium")
    parser.add_argument("--baseline", help="an earlier stophium build to time beside it")
    parser.add_argument("--keep", action="store_true", help="time --stophium with a keeper too")
    parser.add_argument("--agent-browser")
    parser.add_argument("--chrome", default=os.environ.get("STOPHIUM_CHROME"))
    parser.add_argument("--json", help="write the samples here")
    args = parser.parse_args()
    if not args.chrome:
        sys.exit("set STOPHIUM_CHROME or pass --chrome")
    work = tempfile.mkdtemp(prefix="bc-")
    server = harness.serve({"/form.html": bench_pages.FORM + EXTRAS, "/big.html": bench_pages.big()})
    urls = {page: f"http://127.0.0.1:{server.server_port}/{page}.html" for page in ("form", "big")}
    chosen = tools(args, work)
    samples, errors, memory = {t.name: {} for t in chosen}, {t.name: [] for t in chosen}, {}
    cwd = lambda tool: f"{work}/{tool.name}-files"
    try:
        for tool in chosen:
            os.makedirs(cwd(tool))
            with open(f"{cwd(tool)}/upload.txt", "w") as upload:
                upload.write("hello")
            tool.run(["open", urls["form"]] + ["--allow", "eval,route"] * tool.ours, cwd(tool))
            home = f"STOPHIUM_HOME={tool.env.get('STOPHIUM_HOME')}\0"
            tool.keepers = [int(p) for p in filter(str.isdigit, os.listdir("/proc")) if "\0keep\0"
                            in read(f"/proc/{p}/cmdline") and home in read(f"/proc/{p}/environ")]
        for number in range(args.rounds + 1):
            for tool in chosen[number % len(chosen):] + chosen[:number % len(chosen)]:
                try:
                    timings = flow(tool, urls, cwd(tool))
                except (RuntimeError, OSError) as error:
                    errors[tool.name].append(f"round {number}: {error}")
                    print(error, file=sys.stderr)
                    continue
                for name, value in timings.items() if number else ():
                    samples[tool.name].setdefault(name, []).append(value)
            print(f"round {number} of {args.rounds}", file=sys.stderr)
        for tool in chosen:
            flow(tool, urls, cwd(tool), poll=True)
            root = tool.root()
            daemon = tool.keepers if tool.ours else [root]
            browser = [pid for pid in tree(root) if pid not in daemon]
            memory[tool.name] = {"browser": pss(browser), "daemon": pss(daemon),
                                 "command": round(tool.hwm / 1024, 1)}
    finally:
        for tool in chosen:
            subprocess.run([*tool.argv, "close"], env=tool.env, capture_output=True, timeout=60)
        server.shutdown()
        shutil.rmtree(work, ignore_errors=True)
    report([tool.name for tool in chosen], samples, memory, errors, args.rounds)
    if args.json:
        with open(args.json, "w") as out:
            json.dump({"samples": samples, "memory": memory, "errors": errors}, out, indent=1)
    return 1 if any(errors.values()) else 0


if __name__ == "__main__":
    sys.exit(main())
