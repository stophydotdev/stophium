#!/usr/bin/env python3
"""Counts what a process costs, without perf or strace: user-space instructions through
`perf_event_open` (allowed for your own processes at `perf_event_paranoid` 2), every system
call through ptrace, and CPU time, peak memory and context switches from `wait4`.

  chromium/checks/counters.py [--syscalls] -- target/release/stophium get title
"""

import argparse
import ctypes
import os
import re
import signal
import struct
import sys
import time

LIBC = ctypes.CDLL(None, use_errno=True)
LIBC.syscall.restype = ctypes.c_long
LIBC.ptrace.restype = ctypes.c_long
LIBC.ptrace.argtypes = [ctypes.c_long, ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p]

PERF_EVENT_OPEN = 298
INSTRUCTIONS = (0, 1)
DISABLED, INHERIT, EXCLUDE_KERNEL, EXCLUDE_HV, ENABLE_ON_EXEC = 1, 2, 32, 64, 4096
TRACEME, SYSCALL, SETOPTIONS, GET_SYSCALL_INFO = 0, 24, 0x4200, 0x420E
TRACESYSGOOD, TRACEFORK, TRACEVFORK, TRACECLONE, TRACEEXEC, EXITKILL = (
    1, 2, 4, 8, 16, 1 << 20)
WALL, NOTHREAD = 0x40000000, 0x20000000


def syscall_names():
    """Number to name, from the kernel headers when they are there."""
    try:
        with open("/usr/include/asm/unistd_64.h") as header:
            found = re.findall(r"#define __NR_(\w+) (\d+)", header.read())
    except OSError:
        return {}
    return {int(number): name for name, number in found}


def instruction_counter(pid):
    """An inherited counter of `pid`'s user-space instructions that starts at its exec."""
    flags = DISABLED | INHERIT | EXCLUDE_KERNEL | EXCLUDE_HV | ENABLE_ON_EXEC
    attr = struct.pack("IIQQQQQIIQ", INSTRUCTIONS[0], 64, INSTRUCTIONS[1], 0, 0, 0, flags, 0,
                       0, 0)
    buffer = ctypes.create_string_buffer(attr, 64)
    fd = LIBC.syscall(PERF_EVENT_OPEN, buffer, pid, -1, -1, 8)
    if fd < 0:
        raise OSError(ctypes.get_errno(), "perf_event_open")
    return fd


class Process:
    """A process started stopped, so its counters see everything from its exec on."""

    def __init__(self, argv, env=None, stdin=None, stdout=None, stderr=None, group=False):
        ready, go = os.pipe()
        self.started = time.perf_counter()
        self.pid = os.fork()
        if self.pid == 0:
            os.close(go)
            if group:
                os.setpgid(0, 0)
            for fd, target in ((stdin, 0), (stdout, 1), (stderr, 2)):
                if fd is not None:
                    os.dup2(fd, target, inheritable=True)
            os.read(ready, 1)
            os.execvpe(argv[0], argv, env if env is not None else os.environ)
        os.close(ready)
        self.counter = instruction_counter(self.pid)
        os.write(go, b"x")
        os.close(go)

    def stop(self, signum=signal.SIGTERM):
        os.kill(self.pid, signum)
        return self.wait()

    def wait(self):
        """Wall and CPU seconds, page faults, context switches and instructions. Peak memory
        is left out: `wait4` counts the forking Python's pages in it."""
        _, status, usage = os.wait4(self.pid, 0)
        wall = time.perf_counter() - self.started
        count = struct.unpack("Q", os.read(self.counter, 8))[0]
        os.close(self.counter)
        return {
            "status": os.waitstatus_to_exitcode(status),
            "wall_s": wall,
            "cpu_s": usage.ru_utime + usage.ru_stime,
            "user_s": usage.ru_utime,
            "sys_s": usage.ru_stime,
            "minor_faults": usage.ru_minflt,
            "voluntary_switches": usage.ru_nvcsw,
            "involuntary_switches": usage.ru_nivcsw,
            "instructions": count,
        }


def run(argv, env=None, stdout=None):
    """Runs `argv` to its end and returns what it cost."""
    with open(os.devnull, "wb") as null:
        return Process(argv, env, stdout=stdout or null.fileno()).wait()


def syscall_counts(argv, env=None, stdout=None, stdin=None, group=False, started=None):
    """Runs `argv` under ptrace, following threads and children, and counts each system call
    as it enters. Slow, so its timings mean nothing; the counts are exact. `started`, when
    given, is called with the pid once it runs (from this thread, which must stay the
    tracer). Waits only for this thread's tracees, never other threads' children."""
    names = syscall_names()
    pid = os.fork()
    if pid == 0:
        if group:
            os.setpgid(0, 0)
        for fd, target in ((stdin, 0), (stdout, 1)):
            if fd is not None:
                os.dup2(fd, target, inheritable=True)
        LIBC.ptrace(TRACEME, 0, None, None)
        os.kill(os.getpid(), signal.SIGSTOP)
        os.execvpe(argv[0], argv, env if env is not None else os.environ)
    os.waitpid(pid, WALL | NOTHREAD)
    if started:
        started(pid)
    options = TRACESYSGOOD | TRACEFORK | TRACEVFORK | TRACECLONE | TRACEEXEC | EXITKILL
    LIBC.ptrace(SETOPTIONS, pid, None, ctypes.c_void_p(options))
    LIBC.ptrace(SYSCALL, pid, None, None)
    info = ctypes.create_string_buffer(88)
    counts, live = {}, {pid}
    while live:
        stopped, status = os.waitpid(-1, WALL | NOTHREAD)
        if os.WIFEXITED(status) or os.WIFSIGNALED(status):
            live.discard(stopped)
            continue
        live.add(stopped)
        sig = os.WSTOPSIG(status)
        deliver = 0
        if sig == signal.SIGTRAP | 0x80:
            LIBC.ptrace(GET_SYSCALL_INFO, stopped, ctypes.c_void_p(88), info)
            if info.raw[0] == 1:
                number = struct.unpack_from("Q", info.raw, 24)[0]
                name = names.get(number, str(number))
                counts[name] = counts.get(name, 0) + 1
        elif sig not in (signal.SIGTRAP, signal.SIGSTOP):
            deliver = sig
        LIBC.ptrace(SYSCALL, stopped, None, ctypes.c_void_p(deliver))
    return counts


def sweep(argv, small, big, units, repeat):
    """What one unit of work costs: `argv` runs with `{}` as `small` and as `big`, which differ
    by `units` units of work, and the difference is divided by `units`. Start-up cancels out."""
    costs = {"small": [], "big": []}
    for _ in range(repeat):
        for size, value in (("small", small), ("big", big)):
            costs[size].append(run([word.replace("{}", value) for word in argv]))
    per = {}
    for key in ("instructions", "cpu_s", "minor_faults", "voluntary_switches"):
        diffs = sorted((b[key] - s[key]) / units for s, b in zip(costs["small"], costs["big"]))
        per[key] = diffs[len(diffs) // 2]
    return per


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--syscalls", action="store_true", help="also count system calls")
    parser.add_argument("--sweep", help="SMALL,BIG,UNITS: cost per unit, `{}` in argv")
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("argv", nargs="+")
    args = parser.parse_args()
    if args.sweep:
        small, big, units = args.sweep.split(",")
        per = sweep(args.argv, small, big, float(units), args.repeat)
        print(" ".join(f"{key}_per_unit={value:.6g}" for key, value in per.items()))
        return 0
    cost = run(args.argv)
    print(" ".join(f"{key}={value:.6g}" if isinstance(value, float) else f"{key}={value}"
                   for key, value in cost.items()))
    if args.syscalls:
        counts = syscall_counts(args.argv)
        print(f"syscalls={sum(counts.values())}",
              " ".join(f"{k}={v}" for k, v in sorted(counts.items(), key=lambda kv: -kv[1])))
    return 0


if __name__ == "__main__":
    sys.exit(main())
