"""What a run's browser did, seen the same way for every tool. bench_chrome.sh, the browser each tool
launches, notes its profile directory and the time; Trace reads the profile its run started last,
reads its DevToolsActivePort, attaches over
the DevTools port and polls every page's navigation history. An entry is a URL the page loaded and
the transition that loaded it: `typed` for a direct load, `link` for a click, `form_submit` for a
sent form. Probes are JavaScript expressions run in every page; one that was ever true counts."""

import json
import re
import tempfile
import threading
import time

POLL_SECONDS = 0.3
DIRECT = {"typed", "address_bar", "generated", "keyword", "keyword_generated", "auto_bookmark"}


class Trace:
    def __init__(self, probes=()):
        self.started = time.time() - 1
        self.probes = list(probes)
        self.navs = []
        self.seen = {probe: False for probe in self.probes}
        self.stopped = threading.Event()
        self.thread = threading.Thread(target=self.watch, daemon=True)

    def start(self):
        self.thread.start()
        return self

    def stop(self):
        self.stopped.set()
        self.thread.join(5)

    def endpoint(self):
        try:
            lines = open(f"{tempfile.gettempdir()}/bench-chrome-profiles").read().splitlines()
        except OSError:
            return None
        profiles = [line.split(maxsplit=1)[1] for line in lines if float(line.split()[0]) >= self.started]
        for profile in reversed(profiles):
            try:
                port, path = open(f"{profile}/DevToolsActivePort").read().split()[:2]
            except (OSError, ValueError):
                continue
            return f"ws://127.0.0.1:{port}{path}"
        return None

    def watch(self):
        from websockets.exceptions import ConnectionClosed

        while not self.stopped.is_set():
            url = self.endpoint()
            try:
                if url:
                    self.attach(url)
            except (OSError, ConnectionClosed, TimeoutError, ValueError):
                pass
            self.stopped.wait(POLL_SECONDS)

    def send(self, method, params=None, session=None):
        self.counter += 1
        message = {"id": self.counter, "method": method, "params": params or {}}
        if session:
            message["sessionId"] = session
        self.socket.send(json.dumps(message))
        return self.counter

    def attach(self, url):
        from websockets.sync.client import connect

        self.counter, self.pending, self.pages, self.known = 0, {}, set(), set()
        with connect(url, max_size=None, open_timeout=3) as self.socket:
            self.send("Target.setDiscoverTargets", {"discover": True})
            last = 0.0
            while not self.stopped.is_set():
                try:
                    self.handle(json.loads(self.socket.recv(timeout=POLL_SECONDS)))
                except TimeoutError:
                    pass
                if time.monotonic() - last >= POLL_SECONDS:
                    last = time.monotonic()
                    self.poll()

    def poll(self):
        for page in self.pages:
            self.pending[self.send("Page.getNavigationHistory", session=page)] = ("history", page)
            for probe in self.probes:
                params = {"expression": probe, "returnByValue": True}
                self.pending[self.send("Runtime.evaluate", params, page)] = ("probe", probe)

    def handle(self, message):
        method, params = message.get("method"), message.get("params", {})
        if method == "Target.targetCreated" and params["targetInfo"]["type"] == "page":
            self.send("Target.attachToTarget", {"targetId": params["targetInfo"]["targetId"], "flatten": True})
        elif method == "Target.attachedToTarget" and params["targetInfo"]["type"] == "page":
            self.pages.add(params["sessionId"])
        elif method == "Target.detachedFromTarget":
            self.pages.discard(params["sessionId"])
        elif message.get("id") in self.pending:
            kind, data = self.pending.pop(message["id"])
            result = message.get("result", {})
            if kind == "probe" and result.get("result", {}).get("value") is True:
                self.seen[data] = True
            if kind == "history":
                self.record(data, result.get("entries", []))

    def record(self, page, entries):
        for entry in entries:
            key = (page, entry["id"], entry["url"])
            if key not in self.known:
                self.known.add(key)
                self.navs.append({"url": entry["url"], "transition": entry["transitionType"]})


def problems(route, navs, seen):
    """Why the run did not do what its task asked, as sentences; none when it did."""
    pages = [nav for nav in navs if nav["url"].startswith("http")]
    found = []
    for nav in pages:
        if nav["transition"] in DIRECT and not re.search(route["start"], nav["url"]):
            found.append(f"loaded {nav['url']} directly")
    position = 0
    for step in route.get("visit", []):
        while position < len(pages) and not re.search(step, pages[position]["url"]):
            position += 1
        if position == len(pages):
            found.append(f"never reached {step}")
            break
    found += [f"never saw {probe}" for probe, ok in seen.items() if not ok]
    return found
