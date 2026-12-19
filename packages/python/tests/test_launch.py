import asyncio
import os
from pathlib import Path
from typing import Unpack

import pytest
from playwright.async_api import async_playwright
from playwright.sync_api import sync_playwright

from stophium import Identity, SandboxError, _sandbox, launch, launch_args, launch_async

os.environ.setdefault(
    "STOPHIUM_BIN", str(Path(__file__).resolve().parents[3] / "target" / "debug" / "stophium")
)
needs_browser = pytest.mark.skipif("STOPHIUM_CHROME" not in os.environ, reason="needs a browser")
POPUP_PAGE = "data:text/html,<p style=height:9in><script>opened=open('about:blank')!==null</script>"
SEEN = "({scrollbar: innerWidth - document.documentElement.clientWidth, opened})"
TIMEZONE = "Intl.DateTimeFormat().resolvedOptions().timeZone"


def _browser_that_blocks(folder: Path) -> str:
    """A stand-in browser with ``libstophium_block`` beside it, which ``block`` needs."""
    _ = (folder / "libstophium_block.so").write_text("", encoding="utf-8")
    _ = (folder / "chrome").write_text("", encoding="utf-8")
    return str(folder / "chrome")


def test_launch_args_turns_an_identity_into_stophium_switches() -> None:
    args = launch_args(chrome="/opt/stophium/chrome", seed=7, timezone="Asia/Tokyo")
    assert args.executable_path == "/opt/stophium/chrome"
    assert args.args == ["--stophium-seed=7"]
    assert args.env == {"TZ": "Asia/Tokyo"}
    assert args.chromium_sandbox is True
    assert launch_args(chrome="/opt/stophium/chrome", sandbox=False).chromium_sandbox is False


def test_launch_args_turns_block_and_rules_into_one_blocklist_switch(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STOPHIUM_HOME", str(tmp_path))
    browser = _browser_that_blocks(tmp_path)
    rules_file = tmp_path / "rules.txt"
    _ = rules_file.write_text("||ads.example^", encoding="utf-8")

    def blocklist(**identity: Unpack[Identity]) -> list[str]:
        identity["chrome"] = browser
        args = launch_args(**identity).args
        return [arg for arg in args if arg.startswith("--stophium-block=")]

    assert blocklist(block=[], rules=[]) == []
    [media] = blocklist(block=["images", "fonts"])
    assert media.startswith(f"--stophium-block={tmp_path}/engines/")
    assert blocklist(block=["fonts", "images"]) == [media]
    [by_rule] = blocklist(rules=["||ads.example^"])
    assert by_rule != media
    assert blocklist(rules_file=str(rules_file)) == [by_rule]
    [leading_dash] = blocklist(rules=["-banner-ad."])
    assert leading_dash.startswith("--stophium-block=")


def test_launch_and_launch_async_hand_the_identity_to_the_cli_not_to_playwright(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STOPHIUM_HOME", str(tmp_path))
    browser = _browser_that_blocks(tmp_path)
    launched: list[dict[str, object]] = []

    def record(**options: object) -> None:
        launched.append(options)

    async def record_async(**options: object) -> None:
        launched.append(options)

    with sync_playwright() as playwright:
        monkeypatch.setattr(playwright.chromium, "launch", record)
        _ = launch(playwright, chrome=browser, seed=7, block=["images"], headless=True)

    async def start() -> None:
        async with async_playwright() as playwright:
            monkeypatch.setattr(playwright.chromium, "launch", record_async)
            _ = await launch_async(playwright, chrome=browser, seed=7, rules=["||ads.example^"])

    asyncio.run(start())
    by_type = launch_args(chrome=browser, seed=7, block=["images"]).args
    by_rule = launch_args(chrome=browser, seed=7, rules=["||ads.example^"]).args
    assert [options["args"] for options in launched] == [by_type, by_rule]
    assert launched[0]["headless"] is True
    assert {"chrome", "seed", "block", "rules"}.isdisjoint({*launched[0], *launched[1]})
    assert [options["chromium_sandbox"] for options in launched] == [True, True]


def test_launch_and_launch_async_turn_the_sandbox_off_only_when_asked(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    launched: list[dict[str, object]] = []

    def record(**options: object) -> None:
        launched.append(options)

    async def record_async(**options: object) -> None:
        launched.append(options)

    with sync_playwright() as playwright:
        monkeypatch.setattr(playwright.chromium, "launch", record)
        _ = launch(playwright, chrome="/opt/stophium/chrome", sandbox=False)

    async def start() -> None:
        async with async_playwright() as playwright:
            monkeypatch.setattr(playwright.chromium, "launch", record_async)
            _ = await launch_async(playwright, chrome="/opt/stophium/chrome", sandbox=False)

    asyncio.run(start())
    assert [options["chromium_sandbox"] for options in launched] == [False, False]
    assert all("sandbox" not in options for options in launched)


def test_only_chromiums_sandbox_failure_names_the_cause_and_the_opt_out(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    def fail(**_options: object) -> None:
        message = "Target page, context or browser has been closed\nNo usable sandbox!"
        raise RuntimeError(message)

    def missing(**_options: object) -> None:
        message = "Executable doesn't exist at /opt/stophium/chrome"
        raise RuntimeError(message)

    root = _sandbox.Host(platform="linux", uid=0, read=lambda _path: None)
    monkeypatch.setattr(_sandbox, "real_host", lambda: root)
    with sync_playwright() as playwright:
        monkeypatch.setattr(playwright.chromium, "launch", fail)
        with pytest.raises(SandboxError, match=r"runs as root.*sandbox=False") as raised:
            _ = launch(playwright, chrome="/opt/stophium/chrome")
        assert isinstance(raised.value.__cause__, RuntimeError)
        with pytest.raises(RuntimeError, match="has been closed"):
            _ = launch(playwright, chrome="/opt/stophium/chrome", sandbox=False)
        monkeypatch.setattr(playwright.chromium, "launch", missing)
        with pytest.raises(RuntimeError, match="doesn't exist") as unrelated:
            _ = launch(playwright, chrome="/opt/stophium/chrome")
        assert not isinstance(unrelated.value, SandboxError)


def test_cli_failures_and_unexpected_output_are_errors(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    with pytest.raises(RuntimeError, match="invalid value"):
        _ = launch_args(seed=-1)
    fake = tmp_path / "stophium"
    _ = fake.write_text("#!/bin/sh\necho '{\"executablePath\": 1}'\n", encoding="utf-8")
    fake.chmod(0o755)
    monkeypatch.setenv("STOPHIUM_BIN", str(fake))
    with pytest.raises(ValueError, match="unexpected output"):
        _ = launch_args()


@needs_browser
def test_launch_and_launch_async_start_the_browser_with_the_identity() -> None:
    with sync_playwright() as playwright:
        browser = launch(playwright, timezone="Asia/Tokyo", headless=True)
        try:
            page = browser.new_page()
            assert page.evaluate(TIMEZONE) == "Asia/Tokyo"
            _ = page.goto(POPUP_PAGE)
            assert page.evaluate(SEEN) == {"scrollbar": 15, "opened": False}
        finally:
            browser.close()

    async def check_timezone() -> None:
        async with async_playwright() as playwright:
            browser = await launch_async(playwright, timezone="Asia/Tokyo")
            try:
                page = await browser.new_page()
                assert await page.evaluate(TIMEZONE) == "Asia/Tokyo"
            finally:
                await browser.close()

    asyncio.run(check_timezone())
