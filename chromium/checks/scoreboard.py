#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["playwright==1.65.3"]
# ///
"""Score one browser against public bot-detection pages, and catch regressions.

A run drives one browser through Playwright, visits every page in scoreboard_pages.py,
and writes <browser>.json and <browser>.md to --out. Run it headless, or headed only
inside xvfb-run. The comparison browsers need one more package, pinned here:

  uv run --script chromium/checks/scoreboard.py --browser chromium --executable PATH
  STOPHIUM_CHROME=PATH uv run --script chromium/checks/scoreboard.py --browser stophium
  uv run --with patchright==1.64.4 --script chromium/checks/scoreboard.py --browser patchright
  uv run --with camoufox==0.5.9 --script chromium/checks/scoreboard.py --browser camoufox

stophium launches the way the wrappers launch it: ``stophium args`` (STOPHIUM_BIN, else
stophium on PATH) names the binary, switches, environment and ignored default switches.

With --baseline, the run exits 1 when a page that passed in the baseline now fails. A
page that errored is reported but is not a regression. --current compares a saved result
instead of running a browser.
"""

from __future__ import annotations

import argparse
import datetime
import json
import os
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

from scoreboard_pages import PAGES

BROWSERS = ("chromium", "stophium", "patchright", "camoufox")
LISTED_FLAGS = 6


def stophium_options(executable: str | None) -> dict:
    command = [os.environ.get("STOPHIUM_BIN", "stophium"), "args"]
    if executable:
        command += ["--chrome", executable]
    printed = subprocess.run(command, capture_output=True, text=True, check=False)
    if printed.returncode != 0:
        sys.exit(f"stophium args exited with {printed.returncode}: {printed.stderr.strip()}")
    launch = json.loads(printed.stdout)
    return {
        "executable_path": launch["executablePath"],
        "args": launch["args"],
        "env": {**os.environ, **launch["env"]},
        "ignore_default_args": launch["ignoreDefaultArgs"],
    }


@contextmanager
def open_browser(name: str, launch: dict, headless: bool):
    if name == "camoufox":
        from camoufox.sync_api import Camoufox

        with Camoufox(headless=headless) as browser:
            yield browser
        return
    if name == "patchright":
        from patchright.sync_api import sync_playwright
    else:
        from playwright.sync_api import sync_playwright
    with sync_playwright() as driver:
        browser = driver.chromium.launch(headless=headless, **launch)
        yield browser
        browser.close()


def first_line(error: Exception) -> str:
    lines = str(error).strip().splitlines()
    return f"{type(error).__name__}: {lines[0] if lines else ''}"


def visit(browser, page, timeout: float) -> dict:
    """Read one page in a fresh context. Any failure becomes an error entry, not a crash."""
    started = time.monotonic()
    entry = {"page": page.name, "url": page.url, "passes_when": page.passes_when}
    try:
        context = browser.new_context()
        try:
            reading = page.read(context.new_page(), page.url, started + timeout)
        finally:
            context.close()
    except Exception as error:
        entry |= {"verdict": "error", "error": first_line(error)}
    else:
        entry |= {
            "verdict": "pass" if reading.passed else "fail",
            "score": reading.score,
            "flagged": reading.flagged,
            "checked": reading.checked,
            "raw": reading.raw,
        }
    entry["seconds"] = round(time.monotonic() - started, 1)
    print(f"{page.name}: {entry['verdict']} in {entry['seconds']}s", file=sys.stderr)
    return entry


def score(options: argparse.Namespace) -> dict:
    pages = [page for page in PAGES if not options.page or page.name in options.page]
    headless = not options.headed
    launch = {"executable_path": options.executable}
    if options.browser == "stophium":
        launch = stophium_options(options.executable)
    with open_browser(options.browser, launch, headless) as browser:
        return {
            "browser": options.browser,
            "version": browser.version,
            "executable": launch["executable_path"],
            "headless": headless,
            "date": datetime.datetime.now(datetime.UTC).isoformat(timespec="seconds"),
            "pages": [visit(browser, page, options.timeout) for page in pages],
        }


def compare(baseline: dict, current: dict) -> tuple[int, list[str]]:
    """Exit code and notes: 1 when a page that passed in ``baseline`` fails in ``current``."""
    setup = ("browser", "headless")
    if [baseline[key] for key in setup] != [current[key] for key in setup]:
        return 2, [f"The baseline is {describe(baseline)}, this run is {describe(current)}."]
    before = {entry["page"]: entry for entry in baseline["pages"]}
    regressions, notes = [], []
    for entry in current["pages"]:
        page, now = entry["page"], entry["verdict"]
        was = before.get(page, {})
        if now == "error":
            notes.append(f"- {page} errored, not counted: {entry['error']}")
        elif was.get("verdict") == "pass" and now == "fail":
            regressions.append(page)
            notes.append(f"- REGRESSION {page}: passed, now fails on {', '.join(entry['flagged'])}")
        elif was.get("verdict") == "fail" and now == "pass":
            notes.append(f"- {page} now passes")
        elif was.get("verdict") == "fail":
            new = [flag for flag in entry["flagged"] if flag not in was["flagged"]]
            if new:
                notes.append(f"- {page} still fails, newly flagged: {', '.join(new)}")
    count = f"{len(regressions)} regression" + ("" if len(regressions) == 1 else "s")
    summary = f"Against the baseline from {baseline['date']}: {count}"
    notes.insert(0, summary + (f" ({', '.join(regressions)})." if regressions else "."))
    return (1 if regressions else 0), notes


def describe(result: dict) -> str:
    mode = "headless" if result["headless"] else "headed"
    binary = f" ({result['executable']})" if result["executable"] else ""
    return f"{result['browser']} {result['version']}{binary}, {mode}"


def cell(text: object) -> str:
    return str(text).replace("|", "\\|").replace("\n", " ")


def flagged_cell(entry: dict) -> str:
    if entry["verdict"] == "error":
        return cell(entry["error"])
    names = entry["flagged"]
    listed = ", ".join(names[:LISTED_FLAGS])
    if len(names) > LISTED_FLAGS:
        listed += f", +{len(names) - LISTED_FLAGS} more"
    return cell(f"{len(names)}/{entry['checked']}" + (f": {listed}" if names else ""))


def markdown(result: dict, notes: list[str]) -> str:
    lines = [
        f"### {describe(result)}, {result['date']}",
        "",
        "| Page | Verdict | Score | Flagged |",
        "| --- | --- | --- | --- |",
    ]
    lines += [
        f"| [{entry['page']}]({entry['url']}) | {entry['verdict']} "
        f"| {cell(entry.get('score') or '')} | {flagged_cell(entry)} |"
        for entry in result["pages"]
    ]
    return "\n".join([*lines, *([""] + notes if notes else [])]) + "\n"


def arguments() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--browser", choices=BROWSERS)
    parser.add_argument(
        "--executable",
        help="Chromium binary for chromium and patchright, or stophium's --chrome. "
        "Playwright's own Chromium when left out.",
    )
    parser.add_argument("--headed", action="store_true", help="Show a window: xvfb-run only.")
    parser.add_argument("--timeout", type=float, default=60, help="Seconds for each page.")
    parser.add_argument("--page", action="append", choices=[page.name for page in PAGES])
    parser.add_argument("--out", type=Path, default=Path(tempfile.gettempdir(), "scoreboard"))
    parser.add_argument("--baseline", type=Path, help="An earlier result for this browser.")
    parser.add_argument("--current", type=Path, help="Compare this saved result, run nothing.")
    options = parser.parse_args()
    if not (options.browser or options.current):
        parser.error("give --browser to run, or --current with --baseline to compare")
    if options.current and not options.baseline:
        parser.error("--current needs --baseline")
    return options


def main() -> int:
    options = arguments()
    if options.current:
        result = json.loads(options.current.read_text())
    else:
        result = score(options)
        options.out.mkdir(parents=True, exist_ok=True)
        (options.out / f"{result['browser']}.json").write_text(json.dumps(result, indent=2))
    code, notes = 0, []
    if options.baseline:
        code, notes = compare(json.loads(options.baseline.read_text()), result)
    report = markdown(result, notes)
    if not options.current:
        (options.out / f"{result['browser']}.md").write_text(report)
    sys.stdout.write(report)
    return code


if __name__ == "__main__":
    sys.exit(main())
