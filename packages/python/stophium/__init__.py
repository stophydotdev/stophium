"""The open-source stealth browser for scrapers and AI agents.

``launch`` starts stophium through Playwright and returns a normal Playwright ``Browser``.
"""

from __future__ import annotations

import asyncio
import subprocess
from os import environ
from typing import TYPE_CHECKING, Literal, Unpack

from stophium._cli import cli_path
from stophium._options import LaunchArgs, LaunchOptions, merge, parse

if TYPE_CHECKING:
    from playwright.async_api import Browser as AsyncBrowser
    from playwright.async_api import Playwright as AsyncPlaywright
    from playwright.sync_api import Browser, Playwright

__all__ = ["LaunchArgs", "LaunchOptions", "launch", "launch_args", "launch_async"]

Os = Literal["windows", "macos", "linux"]
"""An OS to look like, taken from a real device captured on it."""

BrowserName = Literal["chrome", "edge", "brave", "helium"]
"""A browser to look like. Only ``chrome`` ships today."""


def launch_args(
    *,
    chrome: str | None = None,
    os: Os | None = None,
    browser: BrowserName | None = None,
    device: str | None = None,
    seed: int | None = None,
    timezone: str | None = None,
    webrtc_ip: str | None = None,
) -> LaunchArgs:
    """Ask the ``stophium`` CLI for the binary, switches and environment of an identity.

    ``chrome`` defaults to ``STOPHIUM_CHROME``, else the build ``stophium install`` downloaded.
    ``os`` looks like a real device captured on that OS; ``device`` names one captured record
    instead. Match ``timezone`` and ``webrtc_ip`` to your proxy's exit. The CLI is
    ``STOPHIUM_BIN``, else the one the stophium wheel installed, else ``stophium`` on ``PATH``.
    """
    command = _command(
        {
            "chrome": chrome,
            "os": os,
            "browser": browser,
            "device": device,
            "seed": seed,
            "timezone": timezone,
            "webrtc_ip": webrtc_ip,
        }
    )
    result = subprocess.run(  # noqa: S603 the configured stophium CLI, an argument list, no shell
        command, check=False, capture_output=True, encoding="utf-8"
    )
    return _parse_result(result.returncode, result.stdout, result.stderr)


async def _launch_args_async(identity: dict[str, str | int | None]) -> LaunchArgs:
    command = _command(identity)
    process = await asyncio.create_subprocess_exec(
        *command, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE
    )
    stdout, stderr = await process.communicate()
    return _parse_result(process.returncode, stdout.decode(), stderr.decode())


def _command(identity: dict[str, str | int | None]) -> list[str]:
    command = [cli_path(environ), "args"]
    for name, value in identity.items():
        if value is not None:
            command += ["--" + name.replace("_", "-"), str(value)]
    return command


def _parse_result(code: int | None, stdout: str, stderr: str) -> LaunchArgs:
    if code != 0:
        message = f"stophium args exited with {code}: {stderr.strip()}"
        raise RuntimeError(message)
    return parse(stdout)


def launch(  # noqa: PLR0913 one keyword per identity flag of the CLI
    playwright: Playwright,
    *,
    chrome: str | None = None,
    os: Os | None = None,
    browser: BrowserName | None = None,
    device: str | None = None,
    seed: int | None = None,
    timezone: str | None = None,
    webrtc_ip: str | None = None,
    **options: Unpack[LaunchOptions],
) -> Browser:
    """Start stophium with Playwright's own ``chromium.launch()``.

    Other keyword arguments, such as ``headless`` or ``proxy``, go to Playwright unchanged.
    """
    stophium = launch_args(
        chrome=chrome,
        os=os,
        browser=browser,
        device=device,
        seed=seed,
        timezone=timezone,
        webrtc_ip=webrtc_ip,
    )
    return playwright.chromium.launch(**merge(stophium, options, dict(environ)))


async def launch_async(  # noqa: PLR0913 one keyword per identity flag of the CLI
    playwright: AsyncPlaywright,
    *,
    chrome: str | None = None,
    os: Os | None = None,
    browser: BrowserName | None = None,
    device: str | None = None,
    seed: int | None = None,
    timezone: str | None = None,
    webrtc_ip: str | None = None,
    **options: Unpack[LaunchOptions],
) -> AsyncBrowser:
    """``launch`` for ``playwright.async_api``."""
    identity: dict[str, str | int | None] = {
        "chrome": chrome,
        "os": os,
        "browser": browser,
        "device": device,
        "seed": seed,
        "timezone": timezone,
        "webrtc_ip": webrtc_ip,
    }
    stophium = await _launch_args_async(identity)
    return await playwright.chromium.launch(**merge(stophium, options, dict(environ)))
