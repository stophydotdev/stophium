"""Summarize latency.ts on a fixed set of pages with identical text in every paired round."""

import json
import sys
from collections import Counter
from math import ceil, isfinite
from statistics import median

DRIVERS = ("stophium", "patchright")


def percentiles(values):
    times = sorted(values)
    return [median(times), times[ceil(0.95 * len(times)) - 1]] if times else [None, None]


def matched(pair):
    first, second = (pair[name] for name in DRIVERS)
    return all(r["kind"] == "result" and "error" not in r and r.get("digest")
               and 200 <= r["status"] < 300 and r["chars"] >= 200
               for r in pair.values()) and first["digest"] == second["digest"]


def summarize(rows):
    rows = iter(rows)
    info = next(rows)
    rounds = info["rounds"]
    if info["kind"] != "start" or rounds <= 0 or rounds % 2:
        raise ValueError("expected an even number of paired rounds")
    sites = {}
    counts = {name: Counter() for name in DRIVERS}
    for row in rows:
        index, name = row["round"], row["name"]
        if not 0 <= index < rounds or name not in DRIVERS:
            raise ValueError("unexpected round or driver")
        pairs = sites.setdefault(row["url"], [{} for _ in range(rounds)])
        if name in pairs[index]:
            raise ValueError("duplicate observation")
        if row["kind"] == "result":
            if not isfinite(row["ms"]) or row["ms"] < 0:
                raise ValueError("invalid duration")
            counts[name][row.get("error", "passed")] += 1
        elif row["kind"] == "skip":
            counts[name]["skip/" + row["reason"]] += 1
        else:
            raise ValueError("unexpected observation")
        pairs[index][name] = row
    if len(sites) != info["sites"] or any(len(p) != 2 for pairs in sites.values() for p in pairs):
        raise ValueError("incomplete benchmark")
    for pairs in sites.values():
        if sum(next(iter(p)) == DRIVERS[0] for p in pairs) * 2 != rounds:
            raise ValueError("unbalanced driver order")
    complete = [pairs for pairs in sites.values() if all(map(matched, pairs))]
    report = {"run": info, "counts": counts, "completeSites": len(complete),
              "matchedPairs": sum(bool(matched(p)) for pairs in sites.values() for p in pairs)}
    for name, other in (DRIVERS, DRIVERS[::-1]):
        samples = [[p[name]["ms"] for p in pairs] for pairs in complete]
        report[name] = {
            "siteWins": sum(median(times) < median(p[other]["ms"] for p in pairs)
                            for times, pairs in zip(samples, complete)),
            "pairWins": sum(p[name]["ms"] < p[other]["ms"] for pairs in complete for p in pairs),
            "roundsMs": [percentiles(times) for times in zip(*samples)],
            "pooledMs": percentiles(t for times in samples for t in times),
        }
    return report


if __name__ == "__main__":
    print(json.dumps(summarize(map(json.loads, sys.stdin)), indent=2))
