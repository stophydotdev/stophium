"""Summarize paired live scrapes. Each input file is one complete pass over the same URLs."""

import json
import sys
from math import ceil
from statistics import median

DRIVERS = ("stophium", "patchright", "camoufox")


def read(lines):
    versions, results = {}, {}
    for line in lines:
        row = json.loads(line)
        name = row["name"]
        if name not in DRIVERS:
            raise ValueError(f"unknown driver {name}")
        if "version" in row:
            versions[name] = (row["version"], row["text"], row["width"], row["sites"], row.get("native-text", False))
            continue
        pair = results.setdefault(row["url"], {})
        if name in pair:
            raise ValueError(f"duplicate result for {name} on {row['url']}")
        pair[name] = row
    if len(versions) != 2 or "stophium" not in versions or not results:
        raise ValueError("missing driver metadata or results")
    if len({meta[1:] for meta in versions.values()}) != 1:
        raise ValueError("drivers must use the same workload")
    if any(len(results) != metadata[3] for metadata in versions.values()):
        raise ValueError("incomplete run")
    for pair in results.values():
        if not pair.keys() <= versions.keys():
            raise ValueError("result without driver metadata")
        if len(pair) != 2 and not any(row["status"] == 429 for row in pair.values()):
            raise ValueError("unpaired result without rate limit")
    return versions, results


def summarize(runs):
    versions, first = runs[0]
    for metadata, results in runs:
        if metadata != versions or results.keys() != first.keys():
            raise ValueError("only combine runs with the same versions, mode and URLs")
    if len(runs) > 1:
        for url in first:
            first_count = sum(next(iter(results[url])) == "stophium" for _, results in runs)
            if first_count * 2 != len(runs):
                raise ValueError(f"unbalanced order for {url}: pair each pass with --reverse")
    reference, = versions.keys() - {"stophium"}
    drivers = ("stophium", reference)
    pairs = [pair for _, results in runs for pair in results.values()]
    def passed_pair(pair):
        return all(name in pair and "error" not in pair[name] for name in drivers)

    matched = [pair for pair in pairs if passed_pair(pair)]
    report = {
        "sites": len(first),
        "rounds": len(runs),
        "pairs": len(matched),
        "identicalText": sum(pair["stophium"]["digest"] == pair[reference]["digest"] for pair in matched),
    }
    if versions["stophium"][4]:
        report["nativeText"] = True
    savings = []
    for url in first:
        visits = [results[url] for _, results in runs]
        if all(map(passed_pair, visits)):
            savings.append(sum(pair[reference]["ms"] - pair["stophium"]["ms"] for pair in visits) / len(visits))
    report["completeSites"] = len(savings)
    report["medianSiteSavingMs"] = median(savings) if savings else None
    for name, other in (drivers, drivers[::-1]):
        attempts = [pair[name] for pair in pairs if name in pair]
        times = sorted(pair[name]["ms"] for pair in matched)
        elapsed = sum(sum({pair[name]["batch"]: pair[name]["batchMs"]
                           for pair in results.values() if name in pair}.values()) for _, results in runs)
        passed = sum("error" not in attempt for attempt in attempts)
        report[name] = {
            "version": versions[name][0],
            "textOnly": versions[name][1],
            "attempts": len(attempts),
            "passed": passed,
            "concurrency": versions[name][2],
            "wins": sum(pair[name]["ms"] < pair[other]["ms"] for pair in matched),
            "siteWins": sum((delta > 0 if name == "stophium" else delta < 0) for delta in savings),
            "medianMs": median(times) if times else None,
            "p95Ms": times[ceil(0.95 * len(times)) - 1] if times else None,
            "elapsedSeconds": elapsed / 1000,
            "pagesPerSecond": round(1000 * passed / elapsed, 3) if elapsed else None,
        }
    return report


if __name__ == "__main__":
    if not sys.argv[1:]:
        sys.exit("usage: python3 live.py RUN.jsonl [RUN.jsonl ...]")
    runs = []
    for path in sys.argv[1:]:
        with open(path) as source:
            runs.append(read(source))
    print(json.dumps(summarize(runs), indent=2))
