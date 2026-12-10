"""The detection pages the scoreboard visits, and how each one's verdict is read.

Each reader loads its page, waits until the page's own result object has settled, and
returns a ``Reading``: whether the browser passed, the page's own score where it has one,
the sub-tests that flagged the browser out of how many were checked, and the raw result.
"""

from __future__ import annotations

import time
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from collections.abc import Callable

    from playwright.sync_api import Page

POLL_SECONDS = 0.5
STABLE_POLLS = 4
FINGERPRINT_SIGNALS = ("tampering", "developer_tools", "virtual_machine", "incognito")


@dataclass
class Reading:
    """What one page concluded about the browser."""

    passed: bool
    flagged: list[str]
    checked: int
    score: str | None = None
    raw: dict[str, object] = field(default_factory=dict)


@dataclass(frozen=True)
class DetectionPage:
    """A public detection page, what passing it means, and how to read its verdict."""

    name: str
    url: str
    passes_when: str
    read: Callable[[Page, str, float], Reading]


def ms_left(deadline: float) -> int:
    return max(1, round((deadline - time.monotonic()) * 1000))


def goto(page: Page, url: str, deadline: float) -> None:
    """Navigate and return once the response arrives: readers poll for their verdict, and
    third-party scripts can hold up DOMContentLoaded for half a minute."""
    page.goto(url, wait_until="commit", timeout=ms_left(deadline))


def settle(page: Page, script: str, deadline: float) -> Any:
    """Evaluate ``script`` until it returns the same non-null value on four polls in a row.

    Pages fill their verdicts in progressively, so a value that held for 1.5 s is final.
    """
    previous, same = None, 0
    while True:
        value = page.evaluate(script)
        same = same + 1 if value is not None and value == previous else 0
        if same == STABLE_POLLS - 1:
            return value
        if time.monotonic() > deadline:
            state = "no verdict appeared" if value is None else "the verdict had not settled"
            raise TimeoutError(state)
        previous = value
        page.wait_for_timeout(POLL_SECONDS * 1000)


CREEPJS = """() => {
  const root = document.querySelector('#headless-resistance-detection-results');
  const found = {};
  for (const group of ['like-headless', 'headless', 'stealth']) {
    const rating = root && root.querySelector(`.${group}-rating`);
    const list = rating && rating.querySelector('.modal-content div');
    const percent = rating && parseInt(rating.textContent);
    if (!list || Number.isNaN(percent)) return null;
    const tests = {};
    for (const node of list.childNodes) {
      const [name, value] = node.nodeType === 3 ? node.textContent.split(': ') : [];
      if (value === 'true' || value === 'false') tests[name.trim()] = value === 'true';
    }
    found[group] = {percent, tests};
  }
  const sections = [...document.querySelectorAll('div[class*="col-"] > strong')];
  found.sections = sections.length;
  found.lied = sections.filter(title => title.parentElement.classList.contains('rejected'))
      .map(title => title.textContent.trim());
  return found;
}"""


def read_creepjs(page: Page, url: str, deadline: float) -> Reading:
    """Read the rendered Headless panel and the sections CreepJS marks as lying.

    ``window.Fingerprint`` holds the same data, but patchright and Camoufox evaluate in an
    isolated world that cannot see it, so the reader stays on the DOM.
    """
    goto(page, url, deadline)
    found = settle(page, CREEPJS, deadline)
    flagged = [
        f"{group}.{name}"
        for group in ("headless", "stealth")
        for name, hit in found[group]["tests"].items()
        if hit
    ]
    flagged += [f"lied.{section}" for section in found["lied"]]
    ratings = ("headless", "like-headless", "stealth")
    headless, like, stealth = (found[group]["percent"] for group in ratings)
    tests = len(found["headless"]["tests"]) + len(found["stealth"]["tests"])
    return Reading(
        passed=(headless, stealth, found["lied"]) == (0, 0, []),
        flagged=flagged,
        checked=tests + found["sections"],
        score=f"{headless}% headless, {like}% like headless, {stealth}% stealth, "
        f"{len(found['lied'])} lied",
        raw={"likeHeadless": [n for n, hit in found["like-headless"]["tests"].items() if hit]},
    )


SANNYSOFT = """() => {
  const rows = [...document.querySelectorAll('tr')].flatMap(row => {
    const cell = row.querySelector('td.passed, td.failed, td.warn');
    if (!cell) return [];
    const state = ['failed', 'warn', 'passed'].find(c => cell.classList.contains(c));
    return [[row.cells[0].innerText.split('\\n')[0].trim(), state]];
  });
  const done = ['#fp2 td', '#broken-image-dimensions'].every(cells =>
      document.querySelector(['passed', 'failed', 'warn'].map(c => `${cells}.${c}`).join()));
  return done ? rows : null;
}"""


def read_sannysoft(page: Page, url: str, deadline: float) -> Reading:
    goto(page, url, deadline)
    rows = settle(page, SANNYSOFT, deadline)
    return Reading(
        passed=all(state != "failed" for _, state in rows),
        flagged=[name for name, state in rows if state == "failed"],
        checked=len(rows),
        raw={"warn": [name for name, state in rows if state == "warn"]},
    )


BROWSERSCAN = """() => {
  const status = root => {
    for (const use of root.querySelectorAll('use')) {
      const ref = use.getAttribute('xlink:href') || use.getAttribute('href') || '';
      if (ref.startsWith('#status_')) return ref.slice('#status_'.length);
    }
    return null;
  };
  const label = [...document.querySelectorAll('strong')]
      .find(strong => strong.textContent.trim() === 'Test Results:');
  const verdict = label && status(label.parentElement);
  if (!verdict) return null;
  const tests = {};
  for (const heading of document.querySelectorAll('h3')) {
    let row = heading.parentElement;
    while (row && !status(row)) row = row.parentElement;
    if (row && row.querySelectorAll('h3').length === 1) {
      tests[heading.textContent.trim()] = status(row);
    }
  }
  const categories = {};
  const list = label.parentElement.nextElementSibling;
  for (const item of list && list.tagName === 'UL' ? list.children : []) {
    const name = item.querySelector('div');
    if (name) {
      categories[name.textContent.trim()] =
          getComputedStyle(name).color !== getComputedStyle(item).color;
    }
  }
  const headline = label.parentElement.textContent.replace('Test Results:', '').trim();
  return {verdict, headline, tests, categories};
}"""


def read_browserscan(page: Page, url: str, deadline: float) -> Reading:
    """Pass or fail comes from the headline's status icon, a stable SVG symbol id.

    The four category badges explain it: a flagged badge's label is drawn in a colour that
    differs from its item's. Only the explanation depends on that styling.
    """
    goto(page, url, deadline)
    result = settle(page, BROWSERSCAN, deadline)
    tests, categories = result["tests"], result["categories"]
    return Reading(
        passed=result["verdict"] == "success",
        flagged=[f"category.{name}" for name, hit in categories.items() if hit]
        + [name for name, state in tests.items() if state != "success"],
        checked=len(categories) + len(tests),
        raw={"headline": result["headline"]},
    )


DEVICEANDBROWSERINFO = """() => {
  try {
    const result = JSON.parse(document.querySelector('#jsonResult').textContent);
    return typeof result.isBot === 'boolean' ? result : null;
  } catch {
    return null;
  }
}"""


def read_deviceandbrowserinfo(page: Page, url: str, deadline: float) -> Reading:
    goto(page, url, deadline)
    result = settle(page, DEVICEANDBROWSERINFO, deadline)
    details = result["details"]
    return Reading(
        passed=result["isBot"] is False,
        flagged=[name for name, hit in details.items() if hit is True],
        checked=len(details),
    )


def read_fingerprint(page: Page, url: str, deadline: float) -> Reading:
    """Read the Server API event the playground fetches for its own results table."""
    with page.expect_response(
        lambda response: "/api/event/" in response.url and response.request.method == "POST",
        timeout=ms_left(deadline),
    ) as answer:
        goto(page, url, deadline)
    if not answer.value.ok:
        message = f"event API answered {answer.value.status}"
        raise RuntimeError(message)
    event = answer.value.json()
    bot = event.get("bot")
    if bot is None:
        message = "the event has no bot verdict"
        raise RuntimeError(message)
    flagged = [f"bot:{event.get('bot_type') or bot}"] if bot != "not_detected" else []
    flagged += [signal for signal in FINGERPRINT_SIGNALS if event.get(signal) is True]
    kept = ("bot", "bot_type", "bot_info", "suspect_score", "tampering_details")
    return Reading(
        passed=bot == "not_detected",
        flagged=flagged,
        checked=1 + len(FINGERPRINT_SIGNALS),
        score=f"suspect score {event.get('suspect_score')}",
        raw={key: event.get(key) for key in kept + FINGERPRINT_SIGNALS},
    )


BOTD = """() => {
  try {
    const result = JSON.parse(document.querySelector('#detection-result').textContent);
    const detectors = JSON.parse(document.querySelector('#detectors').textContent);
    return typeof result.bot === 'boolean' ? {result, detectors} : null;
  } catch {
    return null;
  }
}"""


def read_botd(page: Page, url: str, deadline: float) -> Reading:
    goto(page, url, deadline)
    found = settle(page, BOTD, deadline)
    detectors = found["detectors"]
    return Reading(
        passed=found["result"]["bot"] is False,
        flagged=[f"{name}:{hit.get('botKind')}" for name, hit in detectors.items() if hit["bot"]],
        checked=len(detectors),
        raw=found["result"],
    )


PAGES = (
    DetectionPage(
        "creepjs",
        "https://abrahamjuliot.github.io/creepjs/",
        "The Headless panel shows 0% headless and 0% stealth, and no section is marked as "
        "lying. Like headless is recorded, not judged: desktop Linux Chrome scores 25% there "
        "by itself. CreepJS no longer shows a trust score.",
        read_creepjs,
    ),
    DetectionPage(
        "sannysoft",
        "https://bot.sannysoft.com/",
        "No result cell in either table is marked failed. Warn cells are recorded only.",
        read_sannysoft,
    ),
    DetectionPage(
        "browserscan",
        "https://www.browserscan.net/bot-detection",
        "The Test Results headline shows the success icon (Normal), not Robot.",
        read_browserscan,
    ),
    DetectionPage(
        "deviceandbrowserinfo",
        "https://deviceandbrowserinfo.com/are_you_a_bot",
        'The page\'s JSON result says "isBot": false.',
        read_deviceandbrowserinfo,
    ),
    DetectionPage(
        "fingerprint",
        "https://demo.fingerprint.com/playground",
        'Fingerprint Pro\'s playground event says "bot": "not_detected". The playground runs '
        "a reduced signal set and an older model than production.",
        read_fingerprint,
    ),
    DetectionPage(
        "botd",
        "https://fingerprintjs.github.io/BotD/main/",
        'The open-source BotD demo\'s detection result says "bot": false.',
        read_botd,
    ),
)
