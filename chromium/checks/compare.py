"""Compare existing browser binaries on the same local workload, without building any browser."""

import argparse
import json
import subprocess
import sys
from pathlib import Path
from statistics import median

ROOT = Path(__file__).resolve().parents[2]


def coverage(twinr, driver, version):
    """Report version coverage only. Twinr's profiles describe network traffic."""
    family = "firefox" if driver == "camoufox" else "chrome"
    major = version.split(".")[0]
    profile = twinr / "profiles" / family / f"{major}.json"
    if not profile.is_file():
        return "missing"
    record = json.loads(profile.read_text())
    if record["browser"] != family or record["version"].split(".")[0] != major:
        raise ValueError(f"{profile} does not match {family} {major}")
    build = record["build"].split()[-1]
    return "exact" if build == version else "major-only"


def summarize(runs):
    """Each fresh browser launch contributes one observation per metric."""
    versions = {run["version"] for run in runs}
    if len(versions) != 1:
        raise ValueError("browser version changed during benchmark")
    passed = sum(run["passed"] for run in runs)
    total = sum(run["cycles"] for run in runs)
    return {
        "version": versions.pop(),
        "passed": passed,
        "attempts": total,
        "observed99.9pct": passed / total >= 0.999 if total >= 1000 else None,
        "launchMs": median(run["launchMs"] for run in runs),
        "loadedMiBPerContext": median(run["pssKiB"] / 1024 / run["contexts"] for run in runs),
        "afterCloseMiB": median(run["afterCloseKiB"] / 1024 for run in runs),
        "perSecond": median(run["perSecond"] for run in runs),
        "p50Ms": median(run["p50Ms"] for run in runs),
        "p95Ms": median(run["p95Ms"] for run in runs),
    }


def targets(candidate, baseline):
    return {
        "fasterLaunch": candidate["launchMs"] < baseline["launchMs"],
        "lessMemory": candidate["loadedMiBPerContext"] < baseline["loadedMiBPerContext"],
        "higherThroughput": candidate["perSecond"] > baseline["perSecond"],
        "lowerP50": candidate["p50Ms"] < baseline["p50Ms"],
        "lowerP95": candidate["p95Ms"] < baseline["p95Ms"],
        "startup2x": candidate["launchMs"] * 2 <= baseline["launchMs"],
        "memory30pctLess": candidate["loadedMiBPerContext"] <= baseline["loadedMiBPerContext"] * 0.7,
        "throughput2x": candidate["perSecond"] >= baseline["perSecond"] * 2,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stophium", required=True, type=Path)
    parser.add_argument("--chrome", required=True, type=Path)
    parser.add_argument("--camoufox", type=Path)
    parser.add_argument("--twinr", type=Path)
    parser.add_argument("--rounds", type=int, default=4)
    parser.add_argument("--cycles", type=int, default=10)
    parser.add_argument("--concurrency", type=int, default=2)
    args = parser.parse_args()
    if args.rounds < 1 or not 1 <= args.concurrency <= min(args.cycles, 64):
        parser.error("use positive rounds and 1 <= concurrency <= min(cycles, 64)")
    if args.stophium.samefile(args.chrome):
        parser.error("supply separate Stophium and stock Chrome binaries")
    browsers = {"stophium": args.stophium, "patchright": args.chrome, "playwright": args.chrome}
    if args.camoufox:
        browsers["camoufox"] = args.camoufox
    runs = {name: [] for name in browsers}
    order = list(browsers)
    failed = False
    for index in range(args.rounds):
        for name in order:
            command = ["node", ROOT / "packages/node/test/browser.ts", browsers[name].resolve(),
                       name, str(args.cycles), str(args.concurrency)]
            process = subprocess.run(command, stdout=subprocess.PIPE, text=True)
            events = {event["kind"]: event for event in map(json.loads, process.stdout.splitlines())}
            if "complete" not in events:
                sys.exit(f"{name} did not complete round {index + 1}")
            failed |= process.returncode != 0
            run = events["launch"] | events["loaded"] | events["complete"]
            del run["kind"]
            runs[name].append(run)
            print(json.dumps({"round": index + 1, **run}), flush=True)
        order.append(order.pop(0))
    summary = {name: summarize(series) for name, series in runs.items()}
    if args.twinr:
        for name, result in summary.items():
            result["twinr"] = coverage(args.twinr, name, result["version"])
    report = {"summary": summary}
    for name in ("patchright", "camoufox"):
        if name in summary:
            report["vs" + name.title()] = None if failed else targets(summary["stophium"], summary[name])
    print(json.dumps(report))
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
