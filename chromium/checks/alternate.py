#!/usr/bin/env python3
"""Runs two or more commands in turn, A B A B ..., and reports the median, range and p95 of
every `name=number` its output prints, so drift and warm-up favour neither side.

  chromium/checks/alternate.py --runs 7 --label before --label after \\
    -- bench-before --rounds 7 lists... ::: bench-after --rounds 7 lists...
"""

import argparse
import os
import re
import statistics
import subprocess
import sys

NUMBER = re.compile(r"([A-Za-z_][\w.]*)=(-?\d+(?:\.\d+)?(?:e[+-]?\d+)?)\b")


def percentile(values, share):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(len(ordered) * share))]


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--runs", type=int, default=7)
    parser.add_argument("--label", action="append", default=[])
    parser.add_argument("--only", action="append", default=[], help="metrics to report")
    parser.add_argument("argv", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    argv = args.argv[1:] if args.argv[:1] == ["--"] else args.argv
    commands, current = [], []
    for word in argv:
        if word == ":::":
            commands.append(current)
            current = []
        else:
            current.append(word)
    commands.append(current)
    labels = args.label + [f"cmd{i}" for i in range(len(args.label), len(commands))]
    seen = {label: {} for label in labels}
    print(f"load before: {os.getloadavg()[0]:.2f}", flush=True)
    for run in range(args.runs):
        for label, command in zip(labels, commands):
            out = subprocess.run(command, capture_output=True, text=True)
            if out.returncode != 0:
                print(f"{label} run {run}: exit {out.returncode}\n{out.stderr}", file=sys.stderr)
                return 1
            for name, value in NUMBER.findall(out.stdout):
                if not args.only or name in args.only:
                    seen[label].setdefault(name, []).append(float(value))
    print(f"load after: {os.getloadavg()[0]:.2f}, {args.runs} runs each, taking turns")
    names = sorted({name for metrics in seen.values() for name in metrics})
    for name in names:
        for label in labels:
            values = seen[label].get(name, [])
            if values:
                print(f"{name:32} {label:10} median {statistics.median(values):12.3f}  "
                      f"range {min(values):.3f}..{max(values):.3f}  "
                      f"p95 {percentile(values, 0.95):.3f}  n={len(values)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
