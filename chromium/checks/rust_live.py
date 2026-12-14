"""Time the release CLI and Patchright on eight public pages, using one fresh tab per driver.

Run after npm ci --prefix packages/node and cargo build --release -p stophium:
  python3 chromium/checks/rust_live.py --stophium /path/to/stophium/chrome --stock /path/to/chrome

Pass the same Chrome path twice to isolate driver differences. Use --batch to combine open and read.
Both drivers wait for --until (load by default), then return visible body text. Startup includes process launch
and opening about:blank. Timed navigation reuses the tab. Stop on the first failure.
"""

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import tempfile
from time import perf_counter
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[2]
HOSTS = {
    "books.toscrape.com", "quotes.toscrape.com", "go.dev", "docs.python.org",
    "doc.rust-lang.org", "www.sqlite.org", "www.postgresql.org", "react.dev",
}
PATCHRIGHT = """
import { createInterface } from "node:readline";
import { chromium } from "patchright-core";
import { pages } from "./test/live-pages.ts";

const [executablePath, waitUntil] = process.argv.slice(1) as [string, "load" | "domcontentloaded"];
const browser = await chromium.launch({ executablePath });
try {
  const page = await browser.newPage({ locale: "en-US" });
  await page.goto("about:blank");
  console.log(JSON.stringify({ pages, version: browser.version() }));
  for await (const line of createInterface({ input: process.stdin })) {
    const url: string = JSON.parse(line);
    const response = await page.goto(url, { waitUntil });
    if (!response?.ok()) throw Error("HTTP " + response?.status());
    console.log("true");
    console.log(JSON.stringify(await page.locator("body").innerText()));
  }
} finally {
  await browser.close();
}
"""


def emit(**data):
    print(json.dumps(data), flush=True)


def elapsed(started):
    return round(1000 * (perf_counter() - started), 2)


def compare(args, home):
    env = dict(os.environ, STOPHIUM_HOME=home, STOPHIUM_CHROME=str(args.stophium.resolve()))

    def cli(*argv, commands=None):
        proc = subprocess.run([args.cli, "--session", "rust-live", "--json", *argv],
                              input=json.dumps(commands).encode() if commands else None,
                              env=env, capture_output=True, timeout=60, check=True)
        return json.loads(proc.stdout)

    def visit(name, url, expected):
        start = perf_counter()
        if name == "batch":
            commands = [["open", url, "--challenge-wait", "0ms", "--until", args.until], ["get", "text", "body"]]
            body = cli("batch", commands=commands)[1]["value"]
        elif name == "rust":
            cli("open", url, "--challenge-wait", "0ms", "--until", args.until)
            opened = perf_counter()
            body = cli("get", "text", "body")["value"]
        else:
            node.stdin.write(json.dumps(url) + "\n")
            node.stdin.flush()
            if node.stdout.readline() != "true\n":
                raise RuntimeError(f"Patchright did not load {url}")
            opened = perf_counter()
            body = json.loads(node.stdout.readline())
        end = perf_counter()
        text = " ".join(body.split())
        if len(text) < 200 or expected.casefold() not in text.casefold():
            raise RuntimeError(f"{name} did not extract expected text from {url}")
        sample = dict(totalMs=(end - start) * 1000)
        if name != "batch":
            sample.update(loadMs=(opened - start) * 1000, readMs=(end - opened) * 1000)
        emit(name=name, url=url, chars=len(text), matched=expected, digest=sha256(text.encode()).hexdigest(),
             **{k: round(v, 2) for k, v in sample.items()})
        return sample

    driver = "batch" if args.batch else "rust"
    runs = {driver: [], "patchright": []}
    try:
        start = perf_counter()
        cli("open", "about:blank", "--locale", "en-US", "--challenge-wait", "0ms")
        emit(name=driver, startupMs=elapsed(start), sameBrowser=args.stophium.samefile(args.stock))
        start = perf_counter()
        command = ["node", "--input-type=module-typescript", "-e", PATCHRIGHT, args.stock.resolve(), args.until]
        with subprocess.Popen(command, cwd=ROOT / "packages/node", stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, text=True) as node:
            try:
                info = json.loads(node.stdout.readline())
                emit(name="patchright", version=info["version"], startupMs=elapsed(start))
                selected = [(url, phrase) for url, phrase in info["pages"]
                            if urlsplit(url).hostname in HOSTS]
                if len(selected) != len(HOSTS):
                    raise ValueError("live page selection changed")
                for i, (url, phrase) in enumerate(selected):
                    for name in (runs if i % 2 == args.reverse else reversed(runs)):
                        runs[name].append(visit(name, url, phrase))
            finally:
                node.stdin.close()
                node.wait(timeout=30)
        if node.returncode:
            raise RuntimeError("Patchright failed to close")
    finally:
        cli("close")
    for name, samples in runs.items():
        emit(name=name, passed=len(samples), sumMs=round(sum(s["totalMs"] for s in samples), 2),
             medians={k: round(median(s[k] for s in samples), 2) for k in samples[0]})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=ROOT / "target/release/stophium")
    parser.add_argument("--stophium", type=Path, required=True)
    parser.add_argument("--stock", type=Path, required=True)
    parser.add_argument("--batch", action="store_true", help="open and read in one Rust process")
    parser.add_argument("--until", choices=["load", "domcontentloaded"], default="load",
                        help="the load state both drivers wait for before reading")
    parser.add_argument("--reverse", action="store_true", help="swap which driver visits each URL first")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as home:
        compare(args, home)


if __name__ == "__main__":
    main()
