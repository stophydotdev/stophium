"""The open-source stealth browser for scrapers and AI agents.

``launch`` starts stophium through Playwright and returns a normal Playwright ``Browser``.
"""

from __future__ import annotations

import asyncio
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
    block: list[str] | None = None,
    rules: list[str] | None = None,
    rules_file: str | None = None,
) -> LaunchArgs:
    """Ask the ``stophium`` CLI for the binary, switches and environment of an identity.

    ``chrome`` defaults to ``STOPHIUM_CHROME``. Match ``timezone`` and ``webrtc_ip`` to your
    proxy's exit. The CLI is ``STOPHIUM_BIN``, or ``stophium`` on ``PATH``.

    ``block`` is what the browser blocks, such as ``["ads", "trackers"]``. Besides ``ads``,
    ``trackers`` and ``annoyances`` (filter lists) and ``fast`` (those plus images, fonts and
    media), it takes resource types such as ``images``, ``fonts``, ``media`` and ``xhr``;
    ``stophium args --help`` lists them all. ``stylesheets`` and ``scripts`` change what pages
    show, and a site can detect that. ``rules`` adds filter lines in Adblock Plus syntax, such
    as ``||ads.example^``, and ``rules_file`` is a file of such lines. Blocking happens inside
    the stophium browser: stock Chromium ignores it.
    """
    command = _command(
        chrome=chrome,
        persona=persona,
        seed=seed,
        timezone=timezone,
        webrtc_ip=webrtc_ip,
        block=block,
        rules=rules,
        rules_file=rules_file,
    )
    result = subprocess.run(  # noqa: S603 the configured stophium CLI, an argument list, no shell
        command, check=False, capture_output=True, encoding="utf-8"
    )
    return _parse_result(result.returncode, result.stdout, result.stderr)


async def _launch_args_async(
    *,
    chrome: str | None,
    persona: str | None,
    seed: int | None,
    timezone: str | None,
    webrtc_ip: str | None,
    block: list[str] | None,
    rules: list[str] | None,
    rules_file: str | None,
) -> LaunchArgs:
    command = _command(
        chrome=chrome,
        persona=persona,
        seed=seed,
        timezone=timezone,
        webrtc_ip=webrtc_ip,
        block=block,
        rules=rules,
        rules_file=rules_file,
    )
    process = await asyncio.create_subprocess_exec(
        *command, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE
    )
    stdout, stderr = await process.communicate()
    return _parse_result(process.returncode, stdout.decode(), stderr.decode())


def _command(
    *,
    chrome: str | None,
    persona: str | None,
    seed: int | None,
    timezone: str | None,
    webrtc_ip: str | None,
    block: list[str] | None,
    rules: list[str] | None,
    rules_file: str | None,
) -> list[str]:
    command = [os.environ.get("STOPHIUM_BIN", "stophium"), "args"]
    for flag, value in (
        ("--chrome", chrome),
        ("--persona", persona),
        ("--seed", None if seed is None else str(seed)),
        ("--timezone", timezone),
        ("--webrtc-ip", webrtc_ip),
    ):
        if value is not None:
            command += [flag, value]
    if block:
        command += ["--block", ",".join(block)]
    command += [f"--rules={rule}" for rule in rules or []]
    if rules_file is not None:
        command.append(f"--rules-file={rules_file}")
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
    block: list[str] | None = None,
    rules: list[str] | None = None,
    rules_file: str | None = None,
    **options: Unpack[LaunchOptions],
) -> Browser:
    """Start stophium with Playwright's own ``chromium.launch()``.

    The identity options, including ``block``, ``rules`` and ``rules_file``, are those of
    ``launch_args``. Other keyword arguments, such as ``headless`` or ``proxy``, go to
    Playwright unchanged.
    """
    stophium = launch_args(
        chrome=chrome,
        persona=persona,
        seed=seed,
        timezone=timezone,
        webrtc_ip=webrtc_ip,
        block=block,
        rules=rules,
        rules_file=rules_file,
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
    block: list[str] | None = None,
    rules: list[str] | None = None,
    rules_file: str | None = None,
    **options: Unpack[LaunchOptions],
) -> AsyncBrowser:
    """``launch`` for ``playwright.async_api``."""
    stophium = await _launch_args_async(
        chrome=chrome,
        persona=persona,
        seed=seed,
        timezone=timezone,
        webrtc_ip=webrtc_ip,
        block=block,
        rules=rules,
        rules_file=rules_file,
    )
    return await playwright.chromium.launch(**merge(stophium, options, dict(os.environ)))
