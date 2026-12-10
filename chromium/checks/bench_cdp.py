#!/usr/bin/env python3
"""Counts what a command costs stophium itself: user-space instructions, CPU time and system
calls per command, one process each and inside `batch`, on a local page. Instructions and
system calls do not move with the machine's load, so two builds compare run to run.

`--version` is the floor of a process. In `batch`, a command's cost is that of a batch of 21
less a batch of one, over 20. System calls come from one run under ptrace.

  STOPHIUM_CHROME=/usr/lib/chromium/chromium chromium/checks/bench_cdp.py \\
    --stophium target/release/stophium [--runs 7]
"""

import argparse
import json
import os
import shutil
import statistics
import subprocess
import tempfile

from counters import run, syscall_counts
from harness import serve

PAGE = """<!doctype html><title>Form</title><main><h1>Sign up</h1>
<label>Name <input id=name></label> <button id=go type=button
onclick="out.textContent='Hello '+document.querySelector('#name').value">Go</button>
<p id=out>waiting</p><label>Email <input type=email></label></main>"""

COMMANDS = {
    "version": ["--version"],
    "get title": ["get", "title"],
    "get text": ["get", "text", "#out"],
    "click": ["click", "#go"],
    "snapshot -i": ["snapshot", "-i"],
}

WATCHED = ("setsockopt", "recvfrom", "read", "sendto", "write", "poll", "futex", "mmap",
           "openat", "connect")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--stophium", required=True)
    parser.add_argument("--runs", type=int, default=7)
    args = parser.parse_args()
    home = tempfile.mkdtemp(prefix="stophium-cdp-")
    env = {**os.environ, "STOPHIUM_HOME": home}
    page = serve({"/": PAGE})
    url = f"http://127.0.0.1:{page.server_address[1]}/"
    stophium = os.path.realpath(args.stophium)
    null = os.open(os.devnull, os.O_WRONLY)
    line = {}
    try:
        subprocess.run([stophium, "open", url], env=env, check=True, capture_output=True)
        for name, argv in COMMANDS.items():
            key = name.replace(" ", "_").replace("-", "")
            costs = [run([stophium] + argv, env) for _ in range(args.runs)]
            if any(cost["status"] != 0 for cost in costs):
                raise RuntimeError(f"{name} failed")
            for field in ("instructions", "cpu_s", "minor_faults"):
                values = sorted(cost[field] for cost in costs)
                line[f"{key}_{field}"] = statistics.median(values)
                line[f"{key}_{field}_p95"] = values[min(len(values) - 1, int(len(values) * .95))]
            counts = syscall_counts([stophium] + argv, env, stdout=null)
            line[f"{key}_syscalls"] = sum(counts.values())
            for watched in WATCHED:
                line[f"{key}_{watched}"] = counts.get(watched, 0)
            if name == "version":
                continue
            line.update(batched(stophium, argv, env, key, args.runs))
    finally:
        subprocess.run([stophium, "close"], env=env, capture_output=True)
        shutil.rmtree(home, ignore_errors=True)
    line["load"] = os.getloadavg()[0]
    print(" ".join(f"{k}={v:.6g}" if isinstance(v, float) else f"{k}={v}"
                   for k, v in line.items()))
    return 0


def batched(stophium, argv, env, key, runs):
    """One command's cost inside `batch`: a batch of 21 less a batch of one, over 20."""
    files = {}
    for count in (1, 21):
        handle, path = tempfile.mkstemp(suffix=".json")
        with os.fdopen(handle, "w") as out:
            json.dump([argv] * count, out)
        files[count] = path
    per = {"instructions": [], "cpu_s": []}
    syscalls = []
    try:
        for _ in range(runs):
            costs = {}
            for count, path in files.items():
                with open(path) as given:
                    costs[count] = run_batch(stophium, env, given)
            for field in per:
                per[field].append((costs[21][field] - costs[1][field]) / 20)
        for path in files.values():
            with open(path) as given:
                syscalls.append(sum(syscall_counts_from(stophium, env, given).values()))
    finally:
        for path in files.values():
            os.remove(path)
    return {f"batch_{key}_instructions": statistics.median(per["instructions"]),
            f"batch_{key}_cpu_s": statistics.median(per["cpu_s"]),
            f"batch_{key}_syscalls": (syscalls[1] - syscalls[0]) / 20}


def run_batch(stophium, env, given):
    saved = os.dup(0)
    os.dup2(given.fileno(), 0)
    try:
        cost = run([stophium, "batch"], env)
    finally:
        os.dup2(saved, 0)
        os.close(saved)
    if cost["status"] != 0:
        raise RuntimeError("batch failed")
    return cost


def syscall_counts_from(stophium, env, given):
    null = os.open(os.devnull, os.O_WRONLY)
    try:
        return syscall_counts([stophium, "batch"], env, stdout=null, stdin=given.fileno())
    finally:
        os.close(null)


if __name__ == "__main__":
    raise SystemExit(main())
