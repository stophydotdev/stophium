"""Runs one agent and its browser as `nobody`, cut off from the machine.

`start` is called by the runner. The file is also the first process inside the new namespaces: it brings
up a loopback that reaches only the gate, the web proxy and the two fixture sites, hides the machine's
files, and drops to `nobody` with an empty environment.
"""

import asyncio
import ctypes
import fcntl
import json
import os
import pathlib
import socket
import struct
import subprocess
import sys

BASE = pathlib.Path("/var/tmp/stophium-eval")  # readable by nobody: browsers, Python, agent.py
WORK = BASE / "work"  # every run sees its own folder here, so the prompt is the same and stays cached
PORTS = {"gate": 8101, "egress": 8102, "site": 8103, "other": 8104}
NOBODY = 65534


def start(folder, sockets, config, seconds):
    """folder: the run's root-only folder. Returns (output, error output, timed out)."""
    command = ["unshare", "--net", "--pid", "--mount", "--ipc", "--uts", "--fork", "--kill-child", "--mount-proc",
               sys.executable, "-I", __file__, str(folder), json.dumps({k: str(v) for k, v in sockets.items()})]  # fmt: skip
    process = subprocess.Popen(
        command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        env={"PATH": "/usr/sbin:/usr/bin:/sbin:/bin"},
    )  # fmt: skip
    try:
        out, err = process.communicate(json.dumps(config), timeout=seconds)
        return out, err, False
    except subprocess.TimeoutExpired:
        process.kill()
        out, err = process.communicate()
        return out, err, True


def mount(source, target, kind=None, flags=0, data=None):
    libc = ctypes.CDLL(None, use_errno=True)
    text = [str(value).encode() if value else None for value in (source, target, kind, data)]
    if libc.mount(text[0], text[1], text[2], flags, text[3]):
        raise OSError(ctypes.get_errno(), f"mount {target}")


def loopback_up():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        fcntl.ioctl(probe, 0x8914, struct.pack("16sH14x", b"lo", 0x49))  # SIOCSIFFLAGS: up, loopback, running


async def bridge(sockets):
    async def pump(reader, writer):
        try:
            while data := await reader.read(65536):
                writer.write(data)
                await writer.drain()
            writer.write_eof()
        except OSError:
            writer.close()

    def serve(path):
        async def connected(reader, writer):
            try:
                far_reader, far_writer = await asyncio.open_unix_connection(path)
            except OSError:
                return writer.close()
            await asyncio.gather(pump(reader, far_writer), pump(far_reader, writer))
            far_writer.close()
            writer.close()

        return connected

    for name, path in sockets.items():
        await asyncio.start_server(serve(path), "127.0.0.1", PORTS[name])


async def inside(folder, sockets):
    loopback_up()
    work = pathlib.Path(folder) / "work"
    MS_BIND = 0x1000
    mount(work, WORK, flags=MS_BIND)
    for hidden in ("/tmp", "/run", "/dev/shm"):
        mount("tmpfs", hidden, "tmpfs", data="mode=1777")
    for hidden in ("/home", "/root", "/mnt", "/srv", "/workspace"):
        if os.path.isdir(hidden):
            mount("tmpfs", hidden, "tmpfs", data="mode=0755")
    await bridge(sockets)
    agent = await asyncio.create_subprocess_exec(
        "setpriv", f"--reuid={NOBODY}", f"--regid={NOBODY}", "--clear-groups", "--no-new-privs", "--inh-caps=-all",
        "--bounding-set=-all", "env", "-i", "PATH=/usr/bin:/bin", "LANG=C.UTF-8", f"HOME={WORK}/home", "TMPDIR=/tmp",
        "ANONYMIZED_TELEMETRY=false", str(BASE / "venv/bin/python"), "-I", str(BASE / "agent.py"),
        cwd=WORK,
    )  # fmt: skip
    sys.exit(await agent.wait())


if __name__ == "__main__":
    asyncio.run(inside(sys.argv[1], json.loads(sys.argv[2])))
