"""What the benchmarks read from /proc: process trees, the CPU time each process ran, the
memory a set of processes holds and a stophium session's keepers."""

import os
import re


def read(path):
    """The text of the file at `path`, or nothing when it cannot be read."""
    try:
        with open(path) as entry:
            return entry.read()
    except OSError:
        return ""


def tree(root):
    """`root` and every process below it."""
    children = {}
    for pid in filter(str.isdigit, os.listdir("/proc")):
        fields = read(f"/proc/{pid}/stat").rsplit(")", 1)[-1].split()
        if len(fields) > 1:
            children.setdefault(int(fields[1]), []).append(int(pid))
    found, todo = [], [root] if root else []
    while todo:
        found.append(todo.pop())
        todo.extend(children.get(found[-1], []))
    return found


def on_cpu(pids):
    """Nanoseconds each process ran; one that exited is left out."""
    ran = {pid: read(f"/proc/{pid}/schedstat").split()[:1] for pid in pids}
    return {pid: int(ns[0]) for pid, ns in ran.items() if ns}


def pss(pids):
    """Megabytes of proportional set size the processes hold."""
    rollups = "".join(read(f"/proc/{pid}/smaps_rollup") for pid in pids)
    return round(sum(map(int, re.findall(r"^Pss:\s+(\d+)", rollups, re.M))) / 1024, 1)


def keepers(env):
    """The `stophium keep` processes run with the STOPHIUM_HOME of `env`, if it has one."""
    home = f"STOPHIUM_HOME={env.get('STOPHIUM_HOME')}\0"
    pids = filter(str.isdigit, os.listdir("/proc")) if "STOPHIUM_HOME" in env else ()
    return [int(pid) for pid in pids if "\0keep\0" in read(f"/proc/{pid}/cmdline")
            and home in read(f"/proc/{pid}/environ")]
