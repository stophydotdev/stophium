"""Measure Linux CLI peak RSS for identical large batches, excluding the running browser.

STOPHIUM_CHROME=/usr/bin/chromium python3 chromium/checks/bench_batch.py BEFORE AFTER
"""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
from functools import partial
from http.server import HTTPServer, SimpleHTTPRequestHandler
from pathlib import Path
from threading import Thread
from time import perf_counter


def measure(binary, count):
    commands = json.dumps([["get", "text", "body"]] * count).encode()
    with tempfile.TemporaryFile() as output:
        start = perf_counter()
        with subprocess.Popen([binary, "--json", "batch"], stdin=subprocess.PIPE, stdout=output) as child:
            child.stdin.write(commands)
            child.stdin.close()
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
            if child.returncode:
                raise subprocess.CalledProcessError(child.returncode, child.args)
        elapsed = perf_counter() - start
        size = output.tell()
        output.seek(0)
        digest = hashlib.file_digest(output, "sha256").hexdigest()
    print(json.dumps(dict(binary=binary, reads=count, seconds=round(elapsed, 3),
                          peakKiB=usage.ru_maxrss, bytes=size, sha256=digest)), flush=True)
    return digest


def compare(before, after, home):
    os.environ["STOPHIUM_HOME"] = home
    Path(home, "article.html").write_text("<body>" + "article text " * 40000 + "</body>")
    with HTTPServer(("127.0.0.1", 0), partial(SimpleHTTPRequestHandler, directory=home)) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            url = f"http://127.0.0.1:{server.server_port}/article.html"
            subprocess.run([after, "open", url], check=True, stdout=subprocess.DEVNULL)
            for count in (48, 96):
                hashes = {measure(binary, count) for binary in (before, after, after, before)}
                if len(hashes) != 1:
                    raise ValueError(f"batch outputs differ for {count} reads")
        finally:
            server.shutdown()
            subprocess.run([after, "close"], check=True, stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        compare(*sys.argv[1:], directory)
