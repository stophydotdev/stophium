#!/usr/bin/env python3

import http.server
import json
import os
import re
import shutil
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

SERVICE_WEBRTC = [
    "--webrtc-ip-handling-policy=disable_non_proxied_udp",
    "--force-webrtc-ip-handling-policy",
]
QUIET = ["--disable-background-networking", "--disable-component-update",
         "--no-default-browser-check"]
EXIT_IP = "203.0.113.7"
STUN_HOST = "stun:stun.l.google.com:19302"
STUN_IP = "stun:74.125.250.129:19302"

WEBRTC_PAGE = """<!doctype html><script>
async function gather(iceServers) {
  const pc = new RTCPeerConnection({iceServers});
  pc.createDataChannel('x');
  const candidates = [], t0 = performance.now(), at = [];
  const done = new Promise(resolve => pc.onicecandidate = e => {
    if (!e.candidate) return resolve();
    candidates.push(e.candidate.candidate);
    at.push(Math.round(performance.now() - t0));
  });
  await pc.setLocalDescription(await pc.createOffer());
  await Promise.race([done, new Promise(r => setTimeout(r, 8000))]);
  const sdp = pc.localDescription.sdp.split('\\r\\n')
      .filter(l => /^(m=|c=|a=candidate)/.test(l));
  const stats = [];
  (await pc.getStats()).forEach(s => {
    if (s.type !== 'local-candidate') return;
    stats.push([s.candidateType, s.protocol, s.address, s.port,
                s.relatedAddress, s.relatedPort, s.url]);
  });
  const gathering = pc.iceGatheringState;
  return {pc, candidates, at, sdp, stats, gathering};
}
const host = c => c.split(' ')[4];
(async () => {
  if (location.search === '?child') {
    const r = await gather([]);
    parent.postMessage(r.candidates.map(host), '*');
    return;
  }
  const out = {};
  for (const [name, servers] of [
      ['none', []],
      ['stunHost', [{urls: '%(stun_host)s'}]],
      ['stunIp', [{urls: '%(stun_ip)s'}]]]) {
    const r = await gather(servers);
    r.pc.close();
    delete r.pc;
    out[name] = r;
  }
  const [a, b] = await Promise.all([gather([]), gather([])]);
  const child = await new Promise(resolve => {
    addEventListener('message', e => resolve(e.data));
    const f = document.createElement('iframe');
    f.src = '/webrtc.html?child';
    document.body.appendChild(f);
  });
  out.names = {pcA: a.candidates.map(host), pcB: b.candidates.map(host),
               iframe: child};
  await fetch('/result', {method: 'POST', body: JSON.stringify(out)});
})();
</script>""" % {"stun_host": STUN_HOST, "stun_ip": STUN_IP}

PROXY_PAGE = """<!doctype html><script>
const keys = ['fetchStart', 'domainLookupStart', 'domainLookupEnd',
              'connectStart', 'secureConnectionStart', 'connectEnd',
              'requestStart', 'responseStart'];
function timing(e) {
  const t = {proto: e.nextHopProtocol};
  for (const k of keys) {
    t[k] = e[k] ? +(e[k] - e.fetchStart).toFixed(1) : 0;
  }
  return t;
}
(async () => {
  const urls = %(urls)s;
  const resources = [];
  for (const url of urls) {
    const seen = await (await fetch(url, {cache: 'no-store'})).json();
    await new Promise(r => setTimeout(r, 50));
    const e = performance.getEntriesByName(url).pop();
    resources.push({url, timing: timing(e), seen});
  }
  const nav = timing(performance.getEntriesByType('navigation')[0]);
  const seen = await (await fetch('/seen', {cache: 'no-store'})).json();
  await fetch('/result', {method: 'POST',
                          body: JSON.stringify({nav, navSeen: seen, resources})});
})();
</script>"""


class Origin(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    pages = {}
    results = []
    first_request = None
    lock = threading.Lock()

    def log_message(self, *args):
        pass

    def handle(self):
        try:
            super().handle()
        except OSError:
            pass

    def seen(self):
        return {"line": self.requestline,
                "headers": [f"{k}: {v}" for k, v in self.headers.items()]}

    def reply(self, body, kind="application/json"):
        body = body.encode()
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Timing-Allow-Origin", "*")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        path = urllib.parse.urlsplit(self.path).path
        if path in Origin.pages:
            with Origin.lock:
                Origin.first_request = Origin.first_request or self.seen()
            self.reply(Origin.pages[path], "text/html")
        elif path == "/seen":
            self.reply(json.dumps(Origin.first_request))
        else:
            self.reply(json.dumps(self.seen()))

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        Origin.results.append(json.loads(body))
        self.reply("{}")


def serve(address, tls_context=None):
    server = http.server.ThreadingHTTPServer(address, Origin)
    if tls_context:
        server.socket = tls_context.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


class Relay(threading.Thread):

    HOP = ("connection", "proxy-connection", "keep-alive", "proxy-authorization")

    def __init__(self):
        super().__init__(daemon=True)
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.port = self.listener.getsockname()[1]
        self.heads = []

    def run(self):
        while True:
            client, _ = self.listener.accept()
            threading.Thread(target=self.serve, args=(client,), daemon=True).start()

    def serve(self, client):
        try:
            self.forward(client)
        except OSError:
            client.close()

    def forward(self, client):
        data = b""
        while b"\r\n\r\n" not in data:
            chunk = client.recv(65536)
            if not chunk:
                return client.close()
            data += chunk
        head, rest = data.split(b"\r\n\r\n", 1)
        lines = head.decode("latin1").split("\r\n")
        self.heads.append(lines)
        method, target, _ = lines[0].split(" ")
        if method == "CONNECT":
            host, port = target.rsplit(":", 1)
            upstream = socket.create_connection((host, int(port)))
            client.sendall(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        else:
            url = urllib.parse.urlsplit(target)
            upstream = socket.create_connection((url.hostname, url.port or 80))
            kept = [l for l in lines[1:] if l.split(":")[0].lower() not in self.HOP]
            out = "\r\n".join([lines[0]] + kept + ["Connection: close", "", ""])
            upstream.sendall(out.encode("latin1"))
        upstream.sendall(rest)
        pipe(client, upstream)


def pipe(a, b):
    def copy(src, dst):
        try:
            while chunk := src.recv(65536):
                dst.sendall(chunk)
        except OSError:
            pass
        for s in (src, dst):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
    threading.Thread(target=copy, args=(b, a), daemon=True).start()
    copy(a, b)


def run_chrome(chrome, url, flags, trace=None):
    profile = tempfile.mkdtemp()
    before = len(Origin.results)
    tracer = ["strace", "-f", "-qq", "-o", trace, "-e", "signal=none", "-e",
              "trace=connect,sendto,sendmsg,sendmmsg"] if trace else []
    process = subprocess.Popen(
        [*tracer, chrome, "--headless", "--no-sandbox", "--no-first-run",
         f"--user-data-dir={profile}", *QUIET, *flags, url],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        start_new_session=True)
    deadline = time.time() + 45
    while len(Origin.results) == before and time.time() < deadline:
        time.sleep(0.2)
    os.killpg(process.pid, signal.SIGKILL)
    process.wait()
    shutil.rmtree(profile, ignore_errors=True)
    return Origin.results[-1] if len(Origin.results) > before else {"error": "timeout"}


INET = re.compile(r'sin6?_port=htons\((\d+)\),(?: sin6_flowinfo=htonl\(\d+\),)? '
                  r'(?:sin_addr=inet_addr\("([^"]+)"\)|inet_pton\(AF_INET6, "([^"]+)")')


def outside_sends(trace):
    seen = {"loopback": 0}
    with open(trace) as lines:
        for line in lines:
            for port, ip4, ip6 in INET.findall(line):
                ip = ip4 or ip6
                if ip.startswith("127.") or ip == "::1":
                    seen["loopback"] += 1
                    continue
                key = f"{ip}:{port}"
                seen[key] = seen.get(key, 0) + 1
    return seen


def relay_flags(relay):
    return [f"--proxy-server=http://127.0.0.1:{relay.port}",
            "--proxy-bypass-list=<-loopback>"]


def webrtc(chrome):
    Origin.pages["/webrtc.html"] = WEBRTC_PAGE
    page = serve(("127.0.0.1", 0))
    url = f"http://127.0.0.1:{page.server_port}/webrtc.html"
    relay = Relay()
    relay.start()
    via = relay_flags(relay)
    trace = tempfile.mktemp() if shutil.which("strace") else None
    for name, flags in [
            ("service flags", via + SERVICE_WEBRTC),
            ("service flags + ip", via + SERVICE_WEBRTC + [f"--stophium-webrtc-ip={EXIT_IP}"]),
            ("ip, default policy", via + [f"--stophium-webrtc-ip={EXIT_IP}"])]:
        result = run_chrome(chrome, url, flags, trace)
        result["chromeSentTo"] = outside_sends(trace) if trace else "no strace"
        print(json.dumps({"scenario": name, **result}, separators=(",", ":")))
    if trace:
        os.remove(trace)
    page.shutdown()


def proxy(chrome):
    work = tempfile.mkdtemp()
    cert, key = f"{work}/cert.pem", f"{work}/key.pem"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                    "-keyout", key, "-out", cert, "-days", "1", "-subj", "/CN=localhost"],
                   check=True, capture_output=True)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    page = serve(("127.0.0.1", 0))
    other = serve(("127.0.0.2", 0))
    secure = serve(("127.0.0.1", 0), tls)
    a, b, c = page.server_port, other.server_port, secure.server_port
    urls = [f"http://localhost:{a}/echo?r=1", f"http://127.0.0.2:{b}/echo?r=2",
            f"http://127.0.0.2:{b}/echo?r=3", f"https://localhost:{c}/echo?r=4",
            f"https://localhost:{c}/echo?r=5", f"https://127.0.0.1:{c}/echo?r=6"]
    Origin.pages["/proxy.html"] = PROXY_PAGE % {"urls": json.dumps(urls)}
    relay = Relay()
    relay.start()
    common = ["--ignore-certificate-errors"]
    for name, flags in [
            ("direct", common),
            ("relay", common + relay_flags(relay))]:
        Origin.first_request = None
        relay.heads.clear()
        result = run_chrome(chrome, f"http://127.0.0.1:{a}/proxy.html", flags)
        result["relaySaw"] = [h for h in relay.heads
                              if "localhost:" in h[0] or "127.0.0." in h[0]]
        print(json.dumps({"scenario": name, **result}, separators=(",", ":")))
    for server in (page, other, secure):
        server.shutdown()
    shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    {"webrtc": webrtc, "proxy": proxy}[sys.argv[2]](sys.argv[1])
