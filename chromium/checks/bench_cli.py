#!/usr/bin/env python3
"""Times one agent flow in stophium and in Vercel's agent-browser, on the same local pages.

Each run opens a fresh session, then on a form page, a page of about 2,000 elements and a page
with a cross-site iframe: opens it, takes `snapshot -i`, fills the Name field and clicks Go by
the refs that snapshot printed, reads the result with `get text #out` and saves a screenshot.
It closes the session last. The tools take turns going first; a run where any command fails or
prints something other than what the page shows counts as an error, not a sample.

  STOPHIUM_CHROME=/usr/lib/chromium/chromium chromium/checks/bench_cli.py --runs 10 \\
    --stophium target/release/stophium --agent-browser agent-browser --json bench.json
"""

import argparse
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time

import bench_pages


class Tool:
    def __init__(self, name, argv, env, ref):
        self.name, self.argv, self.env, self.ref = name, argv, env, ref

    def run(self, *args, cwd):
        started = time.perf_counter()
        done = subprocess.run([*self.argv, *args], cwd=cwd, env=self.env,
                              capture_output=True, text=True, timeout=120)
        took = (time.perf_counter() - started) * 1000
        if done.returncode != 0:
            raise RuntimeError(f"{self.name} {' '.join(args)}: {done.stderr or done.stdout}")
        return took, done.stdout

    def close(self, cwd):
        subprocess.run([*self.argv, "close"], env=self.env, cwd=cwd, capture_output=True,
                       timeout=60)


def stophium_ref(text, role, name):
    found = re.search(rf'^\s*(@e?\d+[a-z]{{3}}) (?:\S+ )*?{role} "?{name}"?$', text, re.M)
    return found and found.group(1)


def agent_browser_ref(text, role, name):
    found = re.search(rf'{role} "{name} ?".*\[ref=(e\d+)\]', text)
    return found and "@" + found.group(1)


def tools(args, work):
    def stophium(name, binary):
        env = dict(os.environ, STOPHIUM_HOME=f"{work}/{name}", STOPHIUM_CHROME=args.chrome)
        return Tool(name, [os.path.abspath(binary), "--session", "bench"], env, stophium_ref)

    chosen = [stophium("stophium", args.stophium)]
    if args.baseline:
        chosen.append(stophium("baseline", args.baseline))
    env = dict(os.environ, AGENT_BROWSER_SOCKET_DIR=f"{work}/ab",
               AGENT_BROWSER_NO_VERSION_CHECK="1")
    if not args.ab_own_chrome:
        env["AGENT_BROWSER_EXECUTABLE_PATH"] = args.chrome
    mode = ["--input-mode", args.ab_input_mode] if args.ab_input_mode else []
    chosen.append(Tool("agent-browser", [args.agent_browser, "--session", "bench", *mode],
                       env, agent_browser_ref))
    return [tool for tool in chosen if args.only in (None, tool.name)]


def flow(tool, urls, cwd, sizes):
    """One run: each command's milliseconds, by command and page."""
    times = {}

    def timed(key, *args):
        took, out = tool.run(*args, cwd=cwd)
        times[key] = took
        return out

    timed(("open (cold)", "form"), "open", urls["form"])
    for page, url in urls.items():
        timed(("open (warm)", page), "open", url)
        snapshot = timed(("snapshot -i", page), "snapshot", "-i")
        field, button = tool.ref(snapshot, "textbox", "Name"), tool.ref(snapshot, "button", "Go")
        if not field or not button:
            raise RuntimeError(f"{tool.name} snapshot -i of {page} has no Name or Go ref")
        if page not in sizes:
            full = timed(("snapshot", page), "snapshot")
            sizes[page] = {"snapshot -i": len(snapshot.encode()), "snapshot": len(full.encode())}
        timed(("fill", page), "fill", field, "Ada")
        timed(("click", page), "click", button)
        text = timed(("get text", page), "get", "text", "#out").strip()
        if text != "Hello Ada":
            raise RuntimeError(f"{tool.name} read {text!r} on {page}, not 'Hello Ada'")
        shot = f"{cwd}/{page}.png"
        timed(("screenshot", page), "screenshot", f"{page}.png")
        with open(shot, "rb") as png:
            if png.read(8) != b"\x89PNG\r\n\x1a\n":
                raise RuntimeError(f"{tool.name} screenshot of {page} is not a PNG")
    timed(("close", "-"), "close")
    return times


def summary(samples):
    ordered = sorted(samples)
    p95 = ordered[min(len(ordered) - 1, -(-95 * len(ordered) // 100) - 1)]
    middle = len(ordered) // 2
    median = (ordered[middle] + ordered[~middle]) / 2
    return {"runs": len(ordered), "median": round(median, 1), "p95": round(p95, 1),
            "min": round(ordered[0], 1), "max": round(ordered[-1], 1)}


def version(argv, env=None):
    done = subprocess.run([*argv, "--version"], capture_output=True, text=True, env=env)
    return done.stdout.strip()


def markdown(report):
    names = [tool["name"] for tool in report["tools"]]
    others = [name for name in names if name != "stophium"] if "stophium" in names else []
    lines = ["| command | page | " + " | ".join(f"{n} median / p95 ms" for n in names)
             + "".join(f" | {n} / stophium" for n in others) + " |",
             "|---|---|" + "---:|" * (len(names) + len(others))]
    for row in report["commands"]:
        cells = [f"{row[n]['median']} / {row[n]['p95']}" if n in row else "-" for n in names]
        cells += [f"{row[n]['median'] / row['stophium']['median']:.2f}x"
                  if n in row and "stophium" in row else "-" for n in others]
        lines.append(f"| {row['command']} | {row['page']} | " + " | ".join(cells) + " |")
    kinds = ("snapshot -i", "snapshot")
    lines += ["", "| page | elements | " + " | ".join(
        f"{n} {kind} bytes (tokens)" for kind in kinds for n in names) + " |",
        "|---|---:|" + "---:|" * (2 * len(names))]
    for page, count in report["elements"].items():
        sizes = [report["sizes"][n].get(page, {}).get(kind) for kind in kinds for n in names]
        cells = [f"{size} ({size // 4})" if size else "-" for size in sizes]
        lines.append(f"| {page} | {count} | " + " | ".join(cells) + " |")
    errors = {name: len(errs) for name, errs in report["errors"].items()}
    lines += ["", f"{report['runs']} runs per tool, taking turns. Errors: {errors}."]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--runs", type=int, default=10)
    parser.add_argument("--warmup", type=int, default=1, help="untimed runs first")
    parser.add_argument("--stophium", default="target/release/stophium")
    parser.add_argument("--baseline", help="an earlier stophium build to time beside it")
    parser.add_argument("--agent-browser", default="agent-browser")
    parser.add_argument("--chrome", default=os.environ.get("STOPHIUM_CHROME"))
    parser.add_argument("--ab-own-chrome", action="store_true",
                        help="agent-browser uses the Chrome `agent-browser install` fetched")
    parser.add_argument("--ab-input-mode", help="agent-browser --input-mode, such as human")
    parser.add_argument("--only", help="time one tool: stophium, baseline or agent-browser")
    parser.add_argument("--json", help="write the summary and every sample here")
    args = parser.parse_args()
    if not args.chrome:
        sys.exit("set STOPHIUM_CHROME or pass --chrome")
    if os.sep in args.agent_browser:
        args.agent_browser = os.path.abspath(args.agent_browser)
    work = tempfile.mkdtemp(prefix="sb-")
    server, urls, elements = bench_pages.serve()
    chosen = tools(args, work)
    samples, sizes = ({tool.name: {} for tool in chosen} for _ in range(2))
    errors = {tool.name: [] for tool in chosen}
    try:
        for run in range(-args.warmup, args.runs):
            for tool in chosen[run % len(chosen):] + chosen[:run % len(chosen)]:
                cwd = tempfile.mkdtemp(dir=work)
                try:
                    times = flow(tool, urls, cwd, sizes[tool.name])
                except (RuntimeError, OSError, subprocess.SubprocessError) as error:
                    errors[tool.name].append(f"run {run}: {error}")
                    print(f"error: run {run}: {error}", file=sys.stderr)
                    tool.close(cwd)
                    continue
                for key, took in times.items() if run >= 0 else ():
                    samples[tool.name].setdefault(key, []).append(took)
            print(f"run {run + 1} of {args.runs} done" if run >= 0 else "warm-up done",
                  file=sys.stderr)
    finally:
        for tool in chosen:
            tool.close(work)
        server.shutdown()
        shutil.rmtree(work, ignore_errors=True)
    keys = dict.fromkeys(key for tool in samples.values() for key in tool)
    report = {
        "runs": args.runs,
        "machine": {"cpus": os.cpu_count(), "system": platform.platform()},
        "tools": [{"name": tool.name, "version": version(tool.argv[:1], tool.env)}
                  for tool in chosen],
        "chrome": version([args.chrome]),
        "agent_browser_chrome": "own" if args.ab_own_chrome else "same as stophium",
        "agent_browser_input_mode": args.ab_input_mode or "default",
        "elements": elements,
        "commands": [{"command": command, "page": page,
                      **{name: summary(tool[command, page])
                         for name, tool in samples.items() if (command, page) in tool}}
                     for command, page in keys],
        "sizes": sizes,
        "errors": errors,
        "samples": {name: [{"command": c, "page": p, "ms": [round(t, 2) for t in times]}
                           for (c, p), times in tool.items()]
                    for name, tool in samples.items()},
    }
    if args.json:
        with open(args.json, "w") as out:
            json.dump(report, out, indent=1)
    print(markdown(report))
    return 1 if any(errors.values()) else 0


if __name__ == "__main__":
    sys.exit(main())
