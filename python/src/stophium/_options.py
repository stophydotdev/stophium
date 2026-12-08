"""The shape of ``stophium args`` output and of Playwright's launch options."""

from __future__ import annotations

import json
from dataclasses import dataclass
from typing import TYPE_CHECKING, TypedDict, cast

if TYPE_CHECKING:
    from playwright.sync_api import ProxySettings


@dataclass(frozen=True)
class LaunchArgs:
    """What Playwright's ``chromium.launch()`` needs to start stophium."""

    executable_path: str
    args: list[str]
    env: dict[str, str]
    ignore_default_args: list[str]


class LaunchOptions(TypedDict, total=False):
    """Playwright launch options that pass through ``launch`` unchanged."""

    headless: bool
    args: list[str]
    env: dict[str, str | float | bool]
    proxy: ProxySettings
    timeout: float
    slow_mo: float
    ignore_default_args: list[str] | bool


class PlaywrightLaunch(LaunchOptions, total=False):
    """Everything ``chromium.launch()`` receives from ``launch``."""

    executable_path: str


def parse(stdout: str) -> LaunchArgs:
    """Read the JSON ``stophium args`` prints."""
    data = cast("object", json.loads(stdout))
    fields = _object(data)
    executable_path = fields.get("executablePath") if fields else None
    args = _strings(fields.get("args")) if fields else None
    env = _string_map(fields.get("env")) if fields else None
    ignored = _strings(fields.get("ignoreDefaultArgs")) if fields else None
    if (
        isinstance(executable_path, str)
        and args is not None
        and env is not None
        and ignored is not None
    ):
        return LaunchArgs(
            executable_path=executable_path, args=args, env=env, ignore_default_args=ignored
        )
    message = f"stophium args printed unexpected output: {stdout[:200]}"
    raise ValueError(message)


def _object(value: object) -> dict[str, object] | None:
    if not isinstance(value, dict):
        return None
    entries = cast("dict[object, object]", value)
    return {key: item for key, item in entries.items() if isinstance(key, str)}


def _strings(value: object) -> list[str] | None:
    if not isinstance(value, list):
        return None
    items = cast("list[object]", value)
    strings = [item for item in items if isinstance(item, str)]
    return strings if len(strings) == len(items) else None


def _string_map(value: object) -> dict[str, str] | None:
    fields = _object(value)
    if fields is None:
        return None
    strings = {key: item for key, item in fields.items() if isinstance(item, str)}
    return strings if len(strings) == len(fields) else None


def merge(
    stophium: LaunchArgs, options: LaunchOptions, environ: dict[str, str]
) -> PlaywrightLaunch:
    """Add stophium's binary, switches and environment to the caller's Playwright options.

    Playwright's default switches that pages can observe are left out, on top of any the
    caller already ignores.
    """
    merged: PlaywrightLaunch = {**options}
    merged["executable_path"] = stophium.executable_path
    merged["args"] = [*stophium.args, *options.get("args", [])]
    env: dict[str, str | float | bool] = {**environ}
    env.update(options.get("env", {}))
    env.update(stophium.env)
    merged["env"] = env
    ignored = options.get("ignore_default_args", [])
    merged["ignore_default_args"] = (
        True if ignored is True else [*stophium.ignore_default_args, *(ignored or [])]
    )
    return merged
