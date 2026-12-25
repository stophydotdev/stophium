"""The money gate: the only process that holds the Anthropic key.

It runs as root and listens on unix sockets in a root-only folder. It forwards POST /v1/messages to
api.anthropic.com, reserves the worst-case price of each request first, and refuses once spent plus
reserved would pass the limit. The ledger is on disk, so a restart keeps what was spent.
"""

import argparse
import fcntl
import hashlib
import http.server
import json
import os
import pathlib
import re
import socketserver
import sys
import threading
import time
import urllib.error
import urllib.request
import uuid

MODEL = "claude-sonnet-5-6"
EFFORT = "medium"  # set on every request, the same for both browsers
LIMIT = 9.50
UPSTREAM = "https://api.anthropic.com"
PRICING = "https://platform.claude.com/docs/en/about-claude/pricing.md"
# Dollars per million tokens. The whole 1M context has one price. `check_prices` compares them with the live page.
PRICES = {"input": 2.0, "write_5m": 2.5, "write_1h": 4.0, "read": 0.10, "output": 10.0}
US_ONLY = 1.1  # the price multiplier when inference is kept in the US
MAX_OUTPUT = 8192
IMAGE_TOKENS = 5000  # above the most visual tokens one image can cost
OVERHEAD_TOKENS = 1500  # what the API adds around tools and messages
FIELDS = {"model", "max_tokens", "messages", "system", "tools", "tool_choice", "thinking", "output_config",
          "cache_control", "stream", "metadata"}  # fmt: skip


class Refused(Exception):
    def __init__(self, status, kind, message):
        super().__init__(message)
        self.status, self.kind = status, kind


def check_prices():
    request = urllib.request.Request(PRICING, headers={"User-Agent": "agent-eval/1.0"})
    page = urllib.request.urlopen(request, timeout=30).read().decode()
    row = re.search(r"^\| Claude Sonnet 5\.6 \|(.+)$", page, re.M)
    live = [float(price) for price in re.findall(r"\$([\d.]+) / MTok", row[1])] if row else []
    expected = [PRICES[name] for name in ("input", "write_5m", "write_1h", "read", "output")]
    if live != expected:
        raise SystemExit(f"The live prices are {live}, not {expected}. Update PRICES before spending money.")


def price(usage):
    writes = usage.get("cache_creation") or {}
    hour = writes.get("ephemeral_1h_input_tokens") or 0
    tokens = {
        "input": usage["input_tokens"],
        "write_1h": hour,
        "write_5m": max((usage.get("cache_creation_input_tokens") or 0) - hour, 0),
        "read": usage.get("cache_read_input_tokens") or 0,
        "output": usage["output_tokens"],
    }
    dollars = sum(PRICES[name] * count for name, count in tokens.items()) / 1e6
    return dollars * (US_ONLY if usage.get("inference_geo") == "us" else 1)


def most_tokens(value):
    """An upper bound: text never has more tokens than bytes. Images have a fixed bound."""
    if isinstance(value, dict):
        if value.get("type") == "image":
            return IMAGE_TOKENS
        return sum(len(key) + most_tokens(item) for key, item in value.items()) + 8
    if isinstance(value, list):
        return sum(map(most_tokens, value))
    return len(str(value).encode()) + 2


def without_cache_marks(value):
    if isinstance(value, dict):
        return {key: without_cache_marks(item) for key, item in value.items() if key != "cache_control"}
    if isinstance(value, list):
        return [without_cache_marks(item) for item in value]
    return value


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()


class Ledger:
    """One JSON line per event. A reservation without a settlement counts in full, also after a crash."""

    def __init__(self, path, limit=LIMIT):
        self.limit, self.lock = limit, threading.Lock()
        self.file = open(path, "a+", encoding="utf-8")
        os.chmod(path, 0o600)
        fcntl.flock(self.file, fcntl.LOCK_EX | fcntl.LOCK_NB)
        self.file.seek(0)
        self.spent, self.open = 0.0, {}
        for line in self.file:
            self._apply(json.loads(line))

    def _apply(self, event):
        if event["event"] == "reserve":
            self.open[event["id"]] = event["usd"]
        elif event["event"] == "settle":
            self.open.pop(event["id"], None)
            self.spent += event["usd"]
        elif event["event"] == "carry":
            self.spent += event["usd"]

    def _write(self, **event):
        self.file.write(json.dumps({"at": round(time.time(), 3), **event}) + "\n")
        self.file.flush()
        os.fsync(self.file.fileno())
        self._apply(event)

    def carry(self, usd):
        with self.lock:
            self._write(event="carry", usd=usd)

    def reserve(self, usd, run):
        with self.lock:
            if self.spent + sum(self.open.values()) + usd > self.limit:
                raise Refused(403, "budget_exhausted", f"The ${self.limit:.2f} limit would be passed")
            name = uuid.uuid4().hex
            self._write(event="reserve", id=name, usd=usd, run=run)
            return name

    def settle(self, name, usd, run, usage=None, note=None):
        with self.lock:
            self._write(event="settle", id=name, usd=usd, run=run, usage=usage, note=note)

    def state(self):
        with self.lock:
            return {"spent": self.spent, "reserved": sum(self.open.values()), "limit": self.limit}


class Gate:
    def __init__(self, ledger, key, upstream=UPSTREAM):
        self.ledger, self.key, self.upstream = ledger, key, upstream
        self.runs = {}  # slot -> the run its requests belong to
        self.seen = {}  # conversation so far -> its real token count, which makes later reservations tighter
        self.first = {}  # run -> the first request, without the conversation, for the report

    def check(self, body):
        if unknown := set(body) - FIELDS:
            raise Refused(400, "invalid_request_error", f"The gate does not allow {sorted(unknown)}")
        if body.get("model") != MODEL:
            raise Refused(400, "invalid_request_error", f"The gate only allows {MODEL}")
        if body.get("stream"):
            raise Refused(400, "invalid_request_error", "The gate does not stream")
        if not isinstance(body.get("max_tokens"), int) or not 0 < body["max_tokens"] <= MAX_OUTPUT:
            raise Refused(400, "invalid_request_error", f"max_tokens must be 1 to {MAX_OUTPUT}")
        if body.get("output_config") != {"effort": EFFORT}:
            raise Refused(400, "invalid_request_error", f"The effort must be {EFFORT}")
        if body.get("thinking", {"type": "adaptive"}).get("type") != "adaptive":
            raise Refused(400, "invalid_request_error", "The model only takes adaptive thinking")
        if (body.get("tool_choice") or {"type": "auto"}).get("type") not in ("auto", "none"):
            raise Refused(400, "invalid_request_error", "The model does not take a forced tool_choice")
        if any(tool.get("type", "custom") != "custom" for tool in body.get("tools") or []):
            raise Refused(400, "invalid_request_error", "The gate only allows custom tools")

    def worst_case(self, body):
        plain = without_cache_marks({key: body.get(key) for key in ("system", "tools", "messages")})
        messages = plain.pop("messages")
        known, start = most_tokens(plain) + OVERHEAD_TOKENS, 0
        for count in range(len(messages), 0, -1):
            if tokens := self.seen.get(digest([plain, messages[:count]])):
                known, start = tokens, count + 1  # the next message is the reply, whose tokens are in the count
                break
        tokens = known + most_tokens(messages[start:])
        write = PRICES["write_1h"] if '"ttl": "1h"' in json.dumps(body) else PRICES["write_5m"]
        dollars = (tokens * write + body["max_tokens"] * PRICES["output"]) / 1e6 * US_ONLY
        return dollars, digest([plain, messages])

    def forward(self, slot, raw):
        run = self.runs.get(slot, "unknown")
        try:
            body = json.loads(raw)
            self.check(body)
            dollars, conversation = self.worst_case(body)
        except (ValueError, TypeError, AttributeError, KeyError) as error:
            raise Refused(400, "invalid_request_error", f"The gate cannot read the request: {error}") from None
        self.first.setdefault(run, {**{k: v for k, v in body.items() if k not in ("messages", "system", "tools")}})
        name = self.ledger.reserve(dollars, run)
        request = urllib.request.Request(
            f"{self.upstream}/v1/messages",
            json.dumps(body).encode(),
            {"content-type": "application/json", "x-api-key": self.key, "anthropic-version": "2023-06-01"},
        )
        try:
            with urllib.request.urlopen(request, timeout=300) as response:
                status, answer = response.status, response.read()
        except urllib.error.HTTPError as error:
            answer = error.read()
            # The API does not bill an error it reports as one. Anything less clear costs the reservation.
            free = error.code in (400, 401, 402, 403, 404, 413, 429, 529) and b'"error"' in answer
            self.ledger.settle(name, 0.0 if free else dollars, run, note=f"HTTP {error.code}")
            return error.code, answer
        except Exception as error:
            self.ledger.settle(name, dollars, run, note=type(error).__name__)
            raise Refused(502, "api_error", f"No answer from the API: {type(error).__name__}") from None
        try:
            usage = json.loads(answer)["usage"]
            cost = price(usage)
        except (ValueError, KeyError, TypeError):
            self.ledger.settle(name, dollars, run, note="unreadable usage")
            raise Refused(502, "api_error", "The API answer has no readable usage") from None
        kept = {key: usage.get(key) for key in ("input_tokens", "cache_creation_input_tokens",
                "cache_read_input_tokens", "output_tokens", "cache_creation", "inference_geo")}  # fmt: skip
        self.ledger.settle(name, cost, run, usage=kept)
        inputs = sum(kept[key] or 0 for key in ("input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"))
        self.seen[conversation] = inputs + usage["output_tokens"] + 50
        return status, answer


class UnixServer(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True

    def __init__(self, path, handler):
        pathlib.Path(path).unlink(missing_ok=True)
        super().__init__(str(path), handler)
        os.chmod(path, 0o600)


def handler(gate, slot):
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def answer(self, status, body):
            self.send_response(status)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(body)))
            if status == 403:
                self.send_header("x-should-retry", "false")
            self.end_headers()
            self.wfile.write(body)

        def do_POST(self):
            raw = self.rfile.read(int(self.headers.get("content-length") or 0))
            try:
                if slot is None and self.path == "/run":
                    order = json.loads(raw)
                    gate.runs[order["slot"]] = order["run"]
                    return self.answer(200, b"{}")
                if slot is None or self.path.split("?")[0] != "/v1/messages":
                    raise Refused(404, "not_found_error", "The gate only serves POST /v1/messages")
                self.answer(*gate.forward(slot, raw))
            except Refused as error:
                body = {"type": "error", "error": {"type": error.kind, "message": str(error)}}
                self.answer(error.status, json.dumps(body).encode())

        def do_GET(self):
            if slot is None and self.path == "/state":
                return self.answer(200, json.dumps({**gate.ledger.state(), "first": gate.first}).encode())
            self.answer(404, b'{"type":"error","error":{"type":"not_found_error","message":"Not served"}}')

        def log_message(self, *args):
            pass

    return Handler


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--sockets", required=True, type=pathlib.Path)
    parser.add_argument("--ledger", required=True, type=pathlib.Path)
    parser.add_argument("--slots", type=int, default=2)
    parser.add_argument("--stand-in", help="a local test server in place of the API; the real key is not used")
    options = parser.parse_args()
    key = os.environ.pop("STOPHIUM_EVAL_KEY", "")
    if options.stand_in:
        if "stand-in" not in options.ledger.name:
            sys.exit("A stand-in needs its own ledger")
        key = "stand-in"
    elif not key:
        sys.exit("STOPHIUM_EVAL_KEY is not set")
    else:
        check_prices()
    gate = Gate(Ledger(options.ledger), key, options.stand_in or UPSTREAM)
    servers = [UnixServer(options.sockets / "control.sock", handler(gate, None))]
    servers += [UnixServer(options.sockets / f"gate{slot}.sock", handler(gate, slot)) for slot in range(options.slots)]
    for server in servers:
        threading.Thread(target=server.serve_forever, daemon=True).start()
    print("ready", flush=True)
    sys.stdin.read()  # the runner closes this when it ends


if __name__ == "__main__":
    main()
