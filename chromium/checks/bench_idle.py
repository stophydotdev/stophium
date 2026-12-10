#!/usr/bin/env python3
"""Counts what the long-lived stophium processes cost while nothing happens: CPU time and
wakeups (context switches, every thread) per second of an `mcp` server that has opened a page
and answered a call, of `serve` holding a browser, and of the proxy relay.

  STOPHIUM_CHROME=/usr/lib/chromium/chromium chromium/checks/bench_idle.py \\
    --stophium target/release/stophium [--seconds 10]
"""

import argparse
import glob
import json
import os
import shutil
import socket
import subprocess
import tempfile
import time

from bench_held import Mcp
from harness import serve

TICK = os.sysconf("SC_CLK_TCK")


def costs(pid):
    """CPU seconds and context switches so far, over every thread of `pid`."""
    with open(f"/proc/{pid}/stat") as stat:
        fields = stat.read().rsplit(")", 1)[1].split()
    cpu = (int(fields[11]) + int(fields[12])) / TICK
    switches = 0
    for status in glob.glob(f"/proc/{pid}/task/*/status"):
        try:
            with open(status) as task:
                for line in task:
                    if "ctxt_switches:" in line:
                        switches += int(line.split()[-1])
        except OSError:
            pass
    return cpu, switches


def idle(name, pid, seconds):
    time.sleep(1)
    cpu, switches = costs(pid)
    time.sleep(seconds)
    cpu_after, switches_after = costs(pid)
    threads = len(os.listdir(f"/proc/{pid}/task"))
    return {f"{name}_cpu_ms_per_s": (cpu_after - cpu) * 1000 / seconds,
            f"{name}_wakeups_per_s": (switches_after - switches) / seconds,
            f"{name}_threads": threads}


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--stophium", required=True)
    parser.add_argument("--seconds", type=float, default=10)
    args = parser.parse_args()
    home = tempfile.mkdtemp(prefix="stophium-idle-")
    env = {**os.environ, "STOPHIUM_HOME": home}
    page = serve({"/": "<title>Idle</title><p id=out>Hello</p>"})
    url = f"http://127.0.0.1:{page.server_address[1]}/"
    line = {}
    try:
        server = Mcp([args.stophium], env)
        tab = json.loads(server.call("open", {"url": url}))["tab"]
        if "Idle" not in server.call("get", {"tab": tab, "what": "title"}):
            raise RuntimeError("the mcp server did not read the page")
        line.update(idle("mcp", server.process.pid, args.seconds))
        server.close()
        subprocess.run([args.stophium, "close"], env=env, check=True, capture_output=True)

        served = subprocess.Popen([args.stophium, "serve"], env=env, stdout=subprocess.PIPE,
                                  text=True)
        if not served.stdout.readline().startswith("ws://"):
            raise RuntimeError("serve printed no DevTools address")
        line.update(idle("serve", served.pid, args.seconds))
        served.terminate()
        served.wait(timeout=30)

        listener = socket.create_server(("127.0.0.1", 0))
        given = json.dumps({"scheme": "Socks5", "host": "127.0.0.1", "port": 9, "login": None})
        relay = subprocess.Popen([args.stophium, "relay"], stdin=subprocess.PIPE,
                                 stdout=listener.fileno(), process_group=0)
        relay.stdin.write(given.encode())
        relay.stdin.close()
        line.update(idle("relay", relay.pid, args.seconds))
        relay.kill()
        relay.wait()
    finally:
        shutil.rmtree(home, ignore_errors=True)
    line["load"] = os.getloadavg()[0]
    print(" ".join(f"{k}={v:.4g}" if isinstance(v, float) else f"{k}={v}"
                   for k, v in line.items()))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
