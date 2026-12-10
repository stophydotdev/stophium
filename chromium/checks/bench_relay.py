#!/usr/bin/env python3
"""Measures `stophium relay`, the local SOCKS5 relay a browser goes through when its proxy
needs a login: throughput, CPU and user-space instructions per MB and per connection, and
resident anonymous memory and threads per open connection.

A local origin sends bodies with sendfile, a local SOCKS5 proxy that wants a login splices
bytes in the kernel, and curl runs the transfers through the relay, so the relay is the only
program here that copies the bytes through user space. Each phase starts a new relay:

- bulk: `--parallel` downloads of `--mb` MB at once
- small: ten times as many 64 KiB downloads, `--parallel` at a time
- hold: `--parallel` tunnels held open and idle

  chromium/checks/bench_relay.py --stophium target/release/stophium [--syscalls]
"""

import argparse
import json
import os
import resource
import signal
import socket
import struct
import tempfile
import threading
import time

from counters import Process, syscall_counts

USER, PASSWORD = b"user", b"p@ss"
SMALL = 64 * 1024


def exact(sock, size):
    data = b""
    while len(data) < size:
        part = sock.recv(size - len(data))
        if not part:
            raise ConnectionError("closed")
        data += part
    return data


def serve(handler):
    listener = socket.create_server(("127.0.0.1", 0), backlog=4096)

    def accept():
        while True:
            try:
                client, _ = listener.accept()
            except OSError:
                return
            threading.Thread(target=handler, args=(client,), daemon=True).start()

    threading.Thread(target=accept, daemon=True).start()
    return listener.getsockname()[1]


def splice(source, sink):
    """Moves bytes from one socket to the other in the kernel, then passes the end on."""
    r, w = os.pipe()
    try:
        while n := os.splice(source.fileno(), w, 1 << 16, flags=os.SPLICE_F_MOVE):
            while n:
                n -= os.splice(r, sink.fileno(), n, flags=os.SPLICE_F_MOVE)
    except OSError:
        pass
    finally:
        os.close(r)
        os.close(w)
        try:
            sink.shutdown(socket.SHUT_WR)
        except OSError:
            pass


class Origin:
    """`GET /bytes/N` answers N bytes through sendfile; `GET /hold` waits until released."""

    def __init__(self, largest):
        self.file = tempfile.TemporaryFile()
        for _ in range(0, largest, 1 << 20):
            self.file.write(os.urandom(1 << 20))
        self.file.flush()
        self.held, self.released = 0, threading.Event()
        self.port = serve(self.handle)

    def handle(self, client):
        with client:
            head = b""
            while b"\r\n\r\n" not in head:
                part = client.recv(4096)
                if not part:
                    return
                head += part
            path = head.split(b" ")[1].decode()
            if path == "/hold":
                self.held += 1
                self.released.wait()
                return
            size = int(path.split("/")[2].split("?")[0])
            client.sendall(f"HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n"
                           "Connection: close\r\n\r\n".encode())
            sent = 0
            while sent < size:
                sent += os.sendfile(client.fileno(), self.file.fileno(), sent, size - sent)


def upstream(client):
    """A SOCKS5 proxy that wants USER and PASSWORD."""
    with client:
        _, count = exact(client, 2)
        if 2 not in exact(client, count):
            return client.sendall(b"\x05\xff")
        client.sendall(b"\x05\x02")
        _, length = exact(client, 2)
        user = exact(client, length)
        password = exact(client, exact(client, 1)[0])
        if (user, password) != (USER, PASSWORD):
            return client.sendall(b"\x01\x01")
        client.sendall(b"\x01\x00")
        _, _, _, kind = exact(client, 4)
        host = socket.inet_ntoa(exact(client, 4)) if kind == 1 else exact(
            client, exact(client, 1)[0]).decode()
        port = struct.unpack(">H", exact(client, 2))[0]
        with socket.create_connection((host, port)) as site:
            client.sendall(b"\x05\x00\x00\x01" + bytes(6))
            up = threading.Thread(target=splice, args=(client, site))
            up.start()
            splice(site, client)
            up.join()


class Relay:
    """`stophium relay` serving a listener of ours, in a process group of its own."""

    def __init__(self, stophium, proxy_port, traced=False, host="127.0.0.1"):
        self.listener = socket.create_server(("127.0.0.1", 0), backlog=4096)
        self.port = self.listener.getsockname()[1]
        login = {"user": USER.decode(), "password": PASSWORD.decode()}
        given = json.dumps({"scheme": "Socks5", "host": host, "port": proxy_port,
                            "login": login}).encode()
        r, w = os.pipe()
        os.write(w, given)
        os.close(w)
        argv = [stophium, "relay"]
        if traced:
            self.ready, self.counts = threading.Event(), {}

            def trace():
                self.counts.update(syscall_counts(argv, stdin=r, stdout=self.listener.fileno(),
                                                  group=True, started=self.started))

            self.tracer = threading.Thread(target=trace)
            self.tracer.start()
            self.ready.wait()
        else:
            self.process = Process(argv, stdin=r, stdout=self.listener.fileno(), group=True)
            self.pid = self.process.pid
        os.close(r)
        while os.readlink(f"/proc/{self.pid}/exe") != os.path.realpath(stophium):
            time.sleep(0.001)
        time.sleep(0.05)

    def started(self, pid):
        self.pid = pid
        self.ready.set()

    def status(self):
        with open(f"/proc/{self.pid}/status") as status:
            fields = dict(line.split(":", 1) for line in status if ":" in line)
        return int(fields["RssAnon"].split()[0]), int(fields["Threads"])

    def stop(self):
        if hasattr(self, "tracer"):
            os.kill(self.pid, signal.SIGTERM)
            self.tracer.join()
            return self.counts
        return self.process.stop()


def transfers(relay, origin, size, count, parallel):
    """Downloads `count` bodies of `size` bytes through the relay with curl, `parallel` at a
    time. Returns curl's cost and how many transfers did not bring the whole body."""
    with tempfile.NamedTemporaryFile("w", suffix=".curl") as config, \
            tempfile.TemporaryFile("w+") as answers:
        for i in range(count):
            config.write(f'url = "http://127.0.0.1:{origin}/bytes/{size}?{i}"\n'
                         'output = "/dev/null"\n')
        config.flush()
        client = Process(["curl", "-sZ", "--parallel-immediate", "--parallel-max",
                          str(parallel), "--socks5", f"127.0.0.1:{relay}", "-K", config.name,
                          "-w", "%{http_code} %{size_download}\\n"], stdout=answers.fileno())
        cost = client.wait()
        answers.seek(0)
        words = answers.read().split()
    ok = sum(1 for code, got in zip(words[::2], words[1::2])
             if code == "200" and int(got) == size)
    return cost, count - ok


def phase(stophium, origin, proxy, size, count, parallel, host):
    relay = Relay(stophium, proxy, host=host)
    idle, _ = relay.status()
    before = resource.getrusage(resource.RUSAGE_SELF)
    started = time.perf_counter()
    client, errors = transfers(relay.port, origin.port, size, count, parallel)
    wall = time.perf_counter() - started
    helpers = resource.getrusage(resource.RUSAGE_SELF)
    cost = relay.stop()
    return {"wall": wall, "errors": errors, "relay": cost, "idle_rss": idle,
            "client_cpu": client["cpu_s"],
            "helpers_cpu": (helpers.ru_utime + helpers.ru_stime)
            - (before.ru_utime + before.ru_stime)}


def hold(stophium, origin, proxy, count):
    relay = Relay(stophium, proxy)
    idle_rss, idle_threads = relay.status()
    origin.held, held = 0, []
    for _ in range(count):
        tunnel = socket.create_connection(("127.0.0.1", relay.port))
        tunnel.sendall(b"\x05\x01\x00")
        exact(tunnel, 2)
        tunnel.sendall(b"\x05\x01\x00\x01" + socket.inet_aton("127.0.0.1")
                       + struct.pack(">H", origin.port))
        if exact(tunnel, 10)[1] != 0:
            raise ConnectionError("the relay refused the tunnel")
        tunnel.sendall(b"GET /hold HTTP/1.1\r\n\r\n")
        held.append(tunnel)
    while origin.held < count:
        time.sleep(0.01)
    time.sleep(0.2)
    rss, threads = relay.status()
    origin.released.set()
    for tunnel in held:
        tunnel.close()
    relay.stop()
    origin.released.clear()
    return {"hold_rss_kib_per_conn": (rss - idle_rss) / count,
            "hold_threads_per_conn": (threads - idle_threads) / count,
            "relay_idle_rss_kib": idle_rss}


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--stophium", required=True)
    parser.add_argument("--parallel", type=int, default=200)
    parser.add_argument("--mb", type=int, default=10)
    parser.add_argument("--syscalls", action="store_true", help="count system calls instead")
    parser.add_argument("--phases", default="bulk,small,hold")
    parser.add_argument("--host", default="127.0.0.1", help="the upstream's name, such as "
                        "localhost, which the relay resolves")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_NOFILE, (65536, 65536))
    origin = Origin(args.mb << 20)
    proxy = serve(upstream)
    size, mb = args.mb << 20, args.mb * args.parallel
    if args.syscalls:
        relay = Relay(args.stophium, proxy, traced=True, host=args.host)
        _, errors = transfers(relay.port, origin.port, size, args.parallel, args.parallel)
        counts = relay.stop()
        top = sorted(counts.items(), key=lambda kv: -kv[1])[:8]
        print(f"bulk_syscalls_per_mb={sum(counts.values()) / mb:.2f} errors={errors}",
              " ".join(f"{name}={count / mb:.2f}" for name, count in top))
        return 0
    phases, conns, line = args.phases.split(","), args.parallel * 10, {}
    if "bulk" in phases:
        bulk = phase(args.stophium, origin, proxy, size, args.parallel, args.parallel, args.host)
        line.update(bulk_line(bulk, mb))
    if "small" in phases:
        small = phase(args.stophium, origin, proxy, SMALL, conns, args.parallel, args.host)
        line.update({
            "small_conn_s": conns / small["wall"],
            "small_cpu_us_per_conn": small["relay"]["cpu_s"] * 1e6 / conns,
            "small_instructions_per_conn": small["relay"]["instructions"] / conns,
            "small_errors": small["errors"],
        })
    if "hold" in phases:
        line.update(hold(args.stophium, origin, proxy, args.parallel))
    line["load"] = os.getloadavg()[0]
    print(" ".join(f"{k}={v:.4g}" if isinstance(v, float) else f"{k}={v}"
                   for k, v in line.items()))
    return 0


def bulk_line(bulk, mb):
    return {
        "bulk_mb_s": mb / bulk["wall"],
        "bulk_cpu_us_per_mb": bulk["relay"]["cpu_s"] * 1e6 / mb,
        "bulk_instructions_per_mb": bulk["relay"]["instructions"] / mb,
        "bulk_switches_per_mb": (bulk["relay"]["voluntary_switches"]
                                 + bulk["relay"]["involuntary_switches"]) / mb,
        "bulk_client_cpu_s": bulk["client_cpu"],
        "bulk_helpers_cpu_s": bulk["helpers_cpu"],
        "bulk_relay_cpu_s": bulk["relay"]["cpu_s"],
        "bulk_errors": bulk["errors"],
    }


if __name__ == "__main__":
    raise SystemExit(main())
