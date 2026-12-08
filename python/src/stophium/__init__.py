"""The open-source stealth browser for scrapers and AI agents.

``launch`` starts stophium through Playwright and returns a normal Playwright ``Browser``.
"""

from __future__ import annotations

import os
import subprocess
from typing import TYPE_CHECKING, Unpack

from stophium._options import LaunchArgs, LaunchOptions, merge, parse

if TYPE_CHECKING:
    from playwright.async_api import Browser as AsyncBrowser
    from playwright.async_api import Playwright as AsyncPlaywright
    from playwright.sync_api import Browser, Playwright

__all__ = ["LaunchArgs", "LaunchOptions", "launch", "launch_args", "launch_async"]


def launch_args(
    *,
    chrome: str | None = None,
    persona: str | None = None,
    seed: int | None = None,
    timezone: str | None = None,
    webrtc_ip: str | None = None,
) -> LaunchArgs:
    """Ask the ``stophium`` CLI for the binary, switches and environment of an identity.

    ``chrome`` defaults to ``STOPHIUM_CHROME``. Match ``timezone`` and ``webrtc_ip`` to your
    proxy's exit. The CLI is ``STOPHIUM_BIN``, or ``stophium`` on ``PATH``.
    """
    flags = ["args"]
    for flag, value in (
        ("--chrome", chrome),
        ("--persona", persona),
        ("--seed", None if seed is None else str(seed)),
        ("--timezone", timezone),
        ("--webrtc-ip", webrtc_ip),
    ):
        if value is not None:
            flags += [flag, value]
    binary = os.environ.get("STOPHIUM_BIN", "stophium")
    result = subprocess.run(  # noqa: S603 the configured stophium CLI, an argument list, no shell
        [binary, *flags], check=True, capture_output=True, text=True
    )
    return parse(result.stdout)


def launch(
    playwright: Playwright,
    *,
    chrome: str | None = None,
    persona: str | None = None,
    seed: int | None = None,
    timezone: str | None = None,
    webrtc_ip: str | None = None,
    **options: Unpack[LaunchOptions],
) -> Browser:
    """Start stophium with Playwright's own ``chromium.launch()``.

    Other keyword arguments, such as ``headless`` or ``proxy``, go to Playwright unchanged.
    """
    stophium = launch_args(
        chrome=chrome, persona=persona, seed=seed, timezone=timezone, webrtc_ip=webrtc_ip
    )
    return playwright.chromium.launch(**merge(stophium, options, dict(os.environ)))


async def launch_async(
    playwright: AsyncPlaywright,
    *,
    chrome: str | None = None,
    persona: str | None = None,
    seed: int | None = None,
    timezone: str | None = None,
    webrtc_ip: str | None = None,
    **options: Unpack[LaunchOptions],
) -> AsyncBrowser:
    """``launch`` for ``playwright.async_api``."""
    stophium = launch_args(
        chrome=chrome, persona=persona, seed=seed, timezone=timezone, webrtc_ip=webrtc_ip
    )
    return await playwright.chromium.launch(**merge(stophium, options, dict(os.environ)))
