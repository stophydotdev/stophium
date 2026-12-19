"""Chromium automation for browser testing and document extraction.

``launch`` starts stophium through Playwright and returns a normal Playwright ``Browser``.
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from os import environ
from typing import TYPE_CHECKING, Literal, TypedDict, TypeGuard, Unpack, cast

from stophium import _cli, _sandbox
from stophium._sandbox import SandboxError

if TYPE_CHECKING:
    from playwright.async_api import Browser as AsyncBrowser
    from playwright.async_api import Playwright as AsyncPlaywright
    from playwright.sync_api import Browser, Playwright, ProxySettings

__all__ = [
    "LaunchArgs",
    "LaunchOptions",
    "SandboxError",
    "install",
    "install_async",
    "launch",
    "launch_args",
    "launch_async",
]

Os = Literal["windows", "macos", "linux"]
"""An OS to look like, taken from a real device captured on it."""

BrowserName = Literal["chrome", "edge", "brave", "helium"]
"""A browser to look like. Only ``chrome`` ships today."""


class Identity(TypedDict, total=False):
    """Who the browser claims to be: the keyword arguments of ``launch_args``."""

    chrome: str | None
    os: Os | None
    browser: BrowserName | None
    device: str | None
    seed: int | None
    timezone: str | None
    webrtc_ip: str | None
    block: list[str] | None
    rules: list[str] | None
    rules_file: str | None


class LaunchOptions(TypedDict, total=False):
    """Playwright launch options that pass through ``launch`` unchanged."""

    headless: bool
    args: list[str]
    env: dict[str, str | float | bool]
    proxy: ProxySettings
    timeout: float
    slow_mo: float
    ignore_default_args: list[str] | bool


class Options(Identity, LaunchOptions, total=False):
    """The keyword arguments of ``launch`` and ``launch_async``.

    ``sandbox`` defaults to ``True``: Playwright turns Chromium's sandbox off unless asked, so
    stophium asks. The sandbox needs a non-root user and, on Linux, unprivileged user
    namespaces. ``sandbox=False`` runs without it, so a compromised page runs with this
    process's rights.
    """

    sandbox: bool


class _PlaywrightLaunch(LaunchOptions, total=False):
    executable_path: str
    chromium_sandbox: bool


@dataclass(frozen=True)
class LaunchArgs:
    """What Playwright's ``chromium.launch()`` needs to start stophium."""

    executable_path: str
    args: list[str]
    env: dict[str, str]
    ignore_default_args: list[str]
    chromium_sandbox: bool = True
    """Playwright's switch for Chromium's sandbox, from ``sandbox``."""


def install() -> str:
    """Download and verify the browser if missing and return its executable path."""
    return _installed_path(_cli.run("install"))


async def install_async() -> str:
    """Install the browser and return its path without blocking the event loop."""
    return _installed_path(await _cli.run_async("install"))


def _installed_path(stdout: str) -> str:
    path = stdout.removesuffix("\n")
    if not path:
        message = "stophium install returned no browser path"
        raise ValueError(message)
    return path


def launch_args(*, sandbox: bool = True, **identity: Unpack[Identity]) -> LaunchArgs:
    """Ask the ``stophium`` CLI for the binary, switches and environment of an identity.

    ``chrome`` defaults to ``STOPHIUM_CHROME``, else the build ``stophium install`` downloaded.
    ``os`` looks like a real device captured on that OS; ``device`` names one captured record
    instead. Match ``timezone`` and ``webrtc_ip`` to your proxy's exit. The CLI is
    ``STOPHIUM_BIN``, else the one the stophium wheel installed, else ``stophium`` on ``PATH``.

    ``block`` is what the browser blocks, such as ``["ads", "trackers"]``. Besides ``ads``,
    ``trackers`` and ``annoyances`` (filter lists) and ``fast`` (those plus images, fonts and
    media), it takes resource types such as ``images``, ``fonts``, ``media`` and ``xhr``;
    ``stophium args --help`` lists them all. ``stylesheets`` and ``scripts`` change what pages
    show, and a site can detect that. ``rules`` adds filter lines in Adblock Plus syntax, such
    as ``||ads.example^``, and ``rules_file`` is a file of such lines. Blocking happens inside
    the stophium browser: stock Chromium ignores it. ``sandbox`` is that of ``launch``.
    """
    return _parse(_cli.run("args", *_flags(identity)), sandbox=sandbox)


def launch(playwright: Playwright, **options: Unpack[Options]) -> Browser:
    """Start stophium with Playwright's own ``chromium.launch()``.

    The identity options, including ``block``, ``rules`` and ``rules_file``, are those of
    ``launch_args``. Chromium's sandbox is on unless ``sandbox=False``; when Chromium reports
    that its sandbox could not start, ``SandboxError`` names the opt-out and what on this host
    stops the sandbox, such as running as root or user namespaces being off. Other keyword
    arguments, such as ``headless`` or ``proxy``, go to Playwright unchanged.
    """
    sandbox = options.pop("sandbox", True)
    stophium = launch_args(sandbox=sandbox, **_identity(options))
    try:
        return playwright.chromium.launch(**_merge(stophium, options))
    except Exception as error:
        _raise_sandbox_error(error, sandbox=sandbox)
        raise


async def launch_async(playwright: AsyncPlaywright, **options: Unpack[Options]) -> AsyncBrowser:
    """``launch`` for ``playwright.async_api``."""
    sandbox = options.pop("sandbox", True)
    stdout = await _cli.run_async("args", *_flags(_identity(options)))
    stophium = _parse(stdout, sandbox=sandbox)
    try:
        return await playwright.chromium.launch(**_merge(stophium, options))
    except Exception as error:
        _raise_sandbox_error(error, sandbox=sandbox)
        raise


def _raise_sandbox_error(error: Exception, *, sandbox: bool) -> None:
    """Raise a ``SandboxError`` from ``error`` when Chromium says its sandbox could not start."""
    explained = _sandbox.sandbox_error(error, _sandbox.real_host()) if sandbox else None
    if explained is not None:
        raise explained from error


def _identity(options: Options) -> Identity:
    """Take the identity out of ``options``, leaving Playwright's own options."""
    return {
        "chrome": options.pop("chrome", None),
        "os": options.pop("os", None),
        "browser": options.pop("browser", None),
        "device": options.pop("device", None),
        "seed": options.pop("seed", None),
        "timezone": options.pop("timezone", None),
        "webrtc_ip": options.pop("webrtc_ip", None),
        "block": options.pop("block", None),
        "rules": options.pop("rules", None),
        "rules_file": options.pop("rules_file", None),
    }


def _flags(identity: Identity) -> list[str]:
    """One ``--flag=value`` per value, so no value passes for a flag."""
    flags: list[str] = []
    for name, value in identity.items():
        values = cast("list[object]", value) if isinstance(value, list) else [value]
        flag = name.replace("_", "-")
        flags += [f"--{flag}={item}" for item in values if item is not None]
    return flags


def _parse(stdout: str, *, sandbox: bool) -> LaunchArgs:
    """Read the JSON ``stophium args`` prints."""
    data = cast("object", json.loads(stdout))
    fields = cast("dict[str, object]", data) if isinstance(data, dict) else {}
    path, args, env = fields.get("executablePath"), fields.get("args"), fields.get("env")
    ignored = fields.get("ignoreDefaultArgs")
    if isinstance(path, str) and _strings(args) and _strings(ignored) and _env(env):
        return LaunchArgs(
            executable_path=path,
            args=args,
            env=env,
            ignore_default_args=ignored,
            chromium_sandbox=sandbox,
        )
    message = f"stophium args printed unexpected output: {stdout[:200]}"
    raise ValueError(message)


def _strings(value: object) -> TypeGuard[list[str]]:
    items = cast("list[object]", value)
    return isinstance(value, list) and all(isinstance(item, str) for item in items)


def _env(value: object) -> TypeGuard[dict[str, str]]:
    fields = cast("dict[object, object]", value)
    return isinstance(value, dict) and _strings([*fields, *fields.values()])


def _merge(stophium: LaunchArgs, options: LaunchOptions) -> _PlaywrightLaunch:
    """Add stophium's binary, switches and environment to the caller's Playwright options.

    Playwright's default switches that pages can observe are left out, on top of any the
    caller already ignores.
    """
    ignored = options.get("ignore_default_args", [])
    return {
        **options,
        "executable_path": stophium.executable_path,
        "args": [*stophium.args, *options.get("args", [])],
        "env": {**environ, **options.get("env", {}), **stophium.env},
        "ignore_default_args": ignored is True or [*stophium.ignore_default_args, *(ignored or [])],
        "chromium_sandbox": stophium.chromium_sandbox,
    }
