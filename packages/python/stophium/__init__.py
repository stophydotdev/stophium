"""The open-source stealth browser for scrapers and AI agents.

``launch`` starts stophium through Playwright and returns a normal Playwright ``Browser``.
"""

from __future__ import annotations

import asyncio
import os
import subprocess
from typing import TYPE_CHECKING, Unpack

from stophium._cli import cli_path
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

    ``chrome`` defaults to ``STOPHIUM_CHROME``, else the build ``stophium install`` downloaded.
    Match ``timezone`` and ``webrtc_ip`` to your proxy's exit. The CLI is ``STOPHIUM_BIN``, else
    the one the stophium wheel installed, else ``stophium`` on ``PATH``.
    """
    command = _command(chrome, persona, seed, timezone, webrtc_ip)
    result = subprocess.run(  # noqa: S603 the configured stophium CLI, an argument list, no shell
        command, check=False, capture_output=True, encoding="utf-8"
    )
    return _parse_result(result.returncode, result.stdout, result.stderr)


async def _launch_args_async(
    chrome: str | None,
    persona: str | None,
    seed: int | None,
    timezone: str | None,
    webrtc_ip: str | None,
) -> LaunchArgs:
    command = _command(chrome, persona, seed, timezone, webrtc_ip)
    process = await asyncio.create_subprocess_exec(
        *command, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE
    )
    stdout, stderr = await process.communicate()
    return _parse_result(process.returncode, stdout.decode(), stderr.decode())


def _command(
    chrome: str | None,
    persona: str | None,
    seed: int | None,
    timezone: str | None,
    webrtc_ip: str | None,
) -> list[str]:
    command = [cli_path(os.environ), "args"]
    for flag, value in (
        ("--chrome", chrome),
        ("--persona", persona),
        ("--seed", None if seed is None else str(seed)),
        ("--timezone", timezone),
        ("--webrtc-ip", webrtc_ip),
    ):
        if value is not None:
            command += [flag, value]
    return command


def _parse_result(code: int | None, stdout: str, stderr: str) -> LaunchArgs:
    if code != 0:
        message = f"stophium args exited with {code}: {stderr.strip()}"
        raise RuntimeError(message)
    return parse(stdout)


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
    stophium = await _launch_args_async(chrome, persona, seed, timezone, webrtc_ip)
    return await playwright.chromium.launch(**merge(stophium, options, dict(os.environ)))
