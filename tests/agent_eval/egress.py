"""The only way out for the agent: an HTTPS proxy that opens public web hosts for the browser.

The machine's own proxy may add credentials to requests for services this account uses, so those
hosts are closed here, for both browsers alike.
"""

import collections
import http.server
import ipaddress
import os
import select
import socket
import urllib.parse

CLOSED = (
    "anthropic.com", "claude.ai", "claude.com", "github.com", "githubusercontent.com", "githubassets.com", "ghcr.io",
    "stripe.com", "cloudflare.com", "cloudflarestorage.com", "workos.com", "stophy.dev", "amazonaws.com",
    "googleapis.com", "browser-use.com", "internal", "local", "localhost",
)  # fmt: skip
OPEN = ("fonts.googleapis.com", "ajax.googleapis.com", "www.googleapis.com", "maps.googleapis.com",
        "cdnjs.cloudflare.com", "js.stripe.com", "m.stripe.com")  # fmt: skip


def allowed(host, port):
    host = host.lower().rstrip(".")
    try:
        ipaddress.ip_address(host.strip("[]"))
        return False
    except ValueError:
        pass
    if port != 443 or "." not in host:
        return False
    if host in OPEN or f".{host}".endswith(".challenges.cloudflare.com"):  # the check itself must work, or it blocks everyone
        return True
    return not any(host == name or host.endswith(f".{name}") for name in CLOSED)


def handler(log):
    """log: a Counter of (host, what happened)."""

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_CONNECT(self):
            host, _, port = self.path.rpartition(":")
            # The model's own Python must not fetch pages past the browser.
            if "Chrome/" not in self.headers.get("user-agent", ""):
                log[host, "not the browser"] += 1
                return self.send_error(403)
            if not port.isdigit() or not allowed(host, int(port)):
                log[host, "closed"] += 1
                return self.send_error(403)
            try:
                upstream = connect(host, int(port))
            except OSError:
                log[host, "failed"] += 1
                return self.send_error(502)
            log[host, "open"] += 1
            self.send_response_only(200, "Connection established")
            self.end_headers()
            with upstream:
                splice(self.connection, upstream)
            self.close_connection = True

        def do_GET(self):
            log[self.path[:80], "plain http"] += 1
            self.send_error(403)

        do_POST = do_HEAD = do_GET

        def log_message(self, *args):
            pass

    return Handler


def connect(host, port):
    proxy = urllib.parse.urlsplit(os.environ.get("HTTPS_PROXY") or "")
    if not proxy.hostname:
        return socket.create_connection((host, port), timeout=30)
    upstream = socket.create_connection((proxy.hostname, proxy.port), timeout=60)
    upstream.sendall(f"CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n".encode())
    reply = b""
    while b"\r\n\r\n" not in reply:
        if not (part := upstream.recv(1)):
            break
        reply += part
    if b" 200" not in reply.split(b"\r\n")[0]:
        upstream.close()
        raise OSError(reply[:80])
    return upstream


def splice(left, right):
    for side in (left, right):
        side.settimeout(60)
    try:
        while True:
            ready = select.select([left, right], [], [], 300)[0]
            if not ready:
                return
            for side in ready:
                if not (data := side.recv(65536)):
                    return
                (right if side is left else left).sendall(data)
    except OSError:
        pass


def new_log():
    return collections.Counter()
