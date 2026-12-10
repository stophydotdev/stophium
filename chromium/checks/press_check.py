#!/usr/bin/env python3
"""Compares what a page sees of stophium's input from two builds of the CLI on one browser: a
click, a click on a button whose hover opens a cover, a double click, a turn of the wheel and a
turn of the wheel on a page that cancels its first wheel event.

Each scenario opens a fresh page that logs every pointer, mouse and wheel event with what a
detection script reads of it. The checks print the events each build caused and fail when the
two differ in anything but where the press lands and when: event types and order, isTrusted,
buttons, click counts, pressure, targets, user activation, each wheel event's deltaY with its
wheelDeltaY, and where the page ends up scrolled. A turn of the wheel must also be one wheel
event of (100, -120) for each notch, so a dropped or merged notch fails whatever the other
build did. They also print the time from the last mouse move to the press.

  STOPHIUM_CHROME=out/release/chrome chromium/checks/press_check.py \\
    --before stophium-main --after target/release/stophium
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time

import harness

LOG = """<script>const log = [];
for (const type of ['pointerover', 'pointerenter', 'pointermove', 'pointerdown', 'pointerup',
  'pointerout', 'pointerleave', 'mouseover', 'mouseenter', 'mousemove', 'mousedown', 'mouseup',
  'click', 'dblclick', 'wheel', 'scroll'])
  addEventListener(type, (e) => {
    const u = navigator.userActivation;
    log.push({type, trusted: e.isTrusted, at: e.timeStamp, x: e.clientX, y: e.clientY,
      button: e.button, buttons: e.buttons, detail: e.detail, pressure: e.pressure,
      pointer: e.pointerType, target: e.target.id || e.target.nodeName, deltaY: e.deltaY,
      ticks: e.wheelDeltaY, mode: e.deltaMode, active: [u.hasBeenActive, u.isActive],
      top: scrollY});
    document.documentElement.dataset.log = JSON.stringify(log);
  }, true);</script>"""

CANCEL = """<script>let first = true;
addEventListener('wheel', (e) => { if (first) e.preventDefault(); first = false; },
  {passive: false});</script>"""

PAGE = LOG + """<style>body{margin:0;height:4000px}
#go{position:absolute;left:300px;top:200px;width:160px;height:50px}
#menu{position:absolute;left:300px;top:400px;width:160px;height:50px}
#tip{position:fixed;inset:0}</style><button id=go>go</button>
<button id=menu onmouseenter="tip.hidden = false">menu</button><div id=tip hidden></div>"""

SCENARIOS = {"click": ("press", ["click", "#go"]), "covered": ("press", ["click", "#menu"]),
             "dblclick": ("press", ["dblclick", "#go"]),
             "wheel": ("press", ["scroll", "down", "700"]),
             "cancelled wheel": ("cancel", ["scroll", "down", "300"])}
NOTCHES = {"wheel": 7, "cancelled wheel": 3}

SAME = ("type", "trusted", "button", "buttons", "detail", "pressure", "pointer", "target",
        "deltaY", "ticks", "mode", "active")


def events(binary, url, words, home):
    """What the command `words` printed, the events the page logged in the second after it
    started, once the mouse was moved to the same spot by each build: Chromium answers a wheel
    event before the page has it. And how far the page ended up scrolled."""
    env = dict(os.environ, STOPHIUM_HOME=home)
    run = lambda *argv: subprocess.run([binary, "--session", "p", *argv], env=env, text=True,
                                       capture_output=True, timeout=60)
    logged = lambda: json.loads(json.loads(run("get", "attr", "html", "data-log").stdout or "null")
                                or "[]")
    run("open", url)
    run("mouse", "move", "100", "100")
    start = len(logged())
    done = run(*words)
    time.sleep(1)
    everything = logged()
    log = [event for event in everything[start:] if event["type"] != "scroll"]
    run("close")
    return done.returncode, (done.stdout + done.stderr).strip(), log, everything[-1]["top"]


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--before", required=True)
    parser.add_argument("--after", required=True)
    args = parser.parse_args()
    server = harness.serve({"/press.html": PAGE, "/cancel.html": PAGE + CANCEL})
    base = f"http://127.0.0.1:{server.server_port}"
    work = tempfile.mkdtemp(prefix="press-")
    differ = 0
    for name, (page, words) in SCENARIOS.items():
        seen = {}
        for build in ("before", "after"):
            binary = getattr(args, build)
            code, said, log, top = events(binary, f"{base}/{page}.html", words, f"{work}/{build}")
            facts = [tuple(event.get(key) for key in SAME) for event in log]
            points = {(e["x"], e["y"]) for e in log if e["type"] not in ("wheel", "pointerout",
                                                                         "pointerleave")}
            press = next((e["at"] for e in log if e["type"] == "pointerdown"), None)
            moved = max((e["at"] for e in log if e["type"] == "mousemove"), default=None)
            gap = f"{press - moved:.1f} ms" if press is not None and moved is not None else "-"
            seen[build] = (code, facts, top)
            print(f"{name} {build}: exit {code} {said!r}; move to press {gap}; "
                  f"{len(points)} point(s); scrolled to {top}")
            for fact in facts:
                print("   ", dict(zip(SAME, fact)))
            if name in NOTCHES:
                pairs = [(fact[8], fact[9]) for fact in facts if fact[0] == "wheel"]
                notches = [(100.0, -120.0)] * NOTCHES[name]
                print(f"  {name} {build}: (deltaY, wheelDeltaY) {pairs}, a notch an event: "
                      f"{pairs == notches}")
                differ += pairs != notches
        if seen["before"] != seen["after"]:
            print(f"  {name}: the page saw different events or ended up scrolled differently")
            differ += 1
    server.shutdown()
    return 1 if differ else 0


if __name__ == "__main__":
    sys.exit(main())
