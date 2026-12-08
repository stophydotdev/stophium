"""Run Crawlee's ``PlaywrightCrawler`` on stophium. Needs ``pip install stophium[crawlee]``."""

from __future__ import annotations

import os
from typing import TYPE_CHECKING, TypedDict, Unpack

from crawlee.browsers import BrowserPool

from stophium import launch_args
from stophium._options import LaunchOptions, merge

if TYPE_CHECKING:
    from stophium._options import PlaywrightLaunch

__all__ = ["CrawleeOptions", "crawlee_options"]


class CrawleeOptions(TypedDict):
    """The ``PlaywrightCrawler`` keyword arguments that run it on stophium."""

    browser_pool: BrowserPool


def crawlee_options(
    *,
    chrome: str | None = None,
    persona: str | None = None,
    seed: int | None = None,
    timezone: str | None = None,
    webrtc_ip: str | None = None,
    **options: Unpack[LaunchOptions],
) -> CrawleeOptions:
    """Build the arguments that run ``PlaywrightCrawler(**crawlee_options())`` on stophium.

    Crawlee's generated fingerprints are off, because stophium's personas live in C++. Crawlee's
    header generator is off too: it would send a ``User-Agent`` and client hints that contradict
    the persona. Other keyword arguments, such as ``headless`` or ``proxy``, go to Playwright
    unchanged. The crawler starts and closes the pool itself.
    """
    stophium = launch_args(
        chrome=chrome, persona=persona, seed=seed, timezone=timezone, webrtc_ip=webrtc_ip
    )
    launch: PlaywrightLaunch = merge(stophium, options, dict(os.environ))
    return {
        "browser_pool": BrowserPool.with_default_plugin(
            browser_launch_options=launch,
            browser_new_context_options={"extra_http_headers": {}},
            fingerprint_generator=None,
        )
    }
