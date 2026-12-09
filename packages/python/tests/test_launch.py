import asyncio
import os
from pathlib import Path
from typing import cast

import pytest
from playwright.async_api import async_playwright
from playwright.sync_api import sync_playwright

from stophium import launch, launch_args, launch_async
from stophium._options import parse

os.environ.setdefault(
    "STOPHIUM_BIN", str(Path(__file__).resolve().parents[3] / "target" / "debug" / "stophium")
)


def test_launch_args_turns_an_identity_into_stophium_switches() -> None:
    args = launch_args(chrome="/opt/stophium/chrome", seed=7, timezone="Asia/Tokyo")
    assert args.executable_path == "/opt/stophium/chrome"
    assert args.args == ["--stophium-seed=7"]
    assert args.env == {"TZ": "Asia/Tokyo"}


def _browser_that_blocks(folder: Path) -> str:
    """A stand-in browser with ``libstophium_block`` beside it, which ``--block`` needs."""
    browser = folder / "chrome"
    _ = browser.write_text("", encoding="utf-8")
    _ = (folder / "libstophium_block.so").write_text("", encoding="utf-8")
    return str(browser)


def test_launch_args_turns_block_and_rules_into_one_blocklist_switch(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STOPHIUM_HOME", str(tmp_path))
    browser = _browser_that_blocks(tmp_path)

    def blocklist(
        *,
        block: list[str] | None = None,
        rules: list[str] | None = None,
        rules_file: str | None = None,
    ) -> list[str]:
        args = launch_args(
            chrome=browser,
            seed=7,
            block=block,
            rules=rules,
            rules_file=rules_file,
        ).args
        return [arg for arg in args if arg != "--stophium-seed=7"]

    assert blocklist(block=[], rules=[]) == []

    [media] = blocklist(block=["images", "fonts"])
    assert media.startswith(f"--stophium-block={tmp_path}/engines/")
    assert blocklist(block=["fonts", "images"]) == [media]

    rules_file = tmp_path / "rules.txt"
    _ = rules_file.write_text("||ads.example^", encoding="utf-8")
    [by_rule] = blocklist(rules=["||ads.example^"])
    assert by_rule != media
    assert blocklist(rules_file=str(rules_file)) == [by_rule]

    [leading_dash] = blocklist(rules=["-banner-ad."])
    assert leading_dash.startswith("--stophium-block=")


def test_launch_hands_block_and_rules_to_the_cli_not_to_playwright(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STOPHIUM_HOME", str(tmp_path))
    browser = _browser_that_blocks(tmp_path)
    launched: dict[str, object] = {}

    def record(**options: object) -> None:
        launched.update(options)

    with sync_playwright() as playwright:
        monkeypatch.setattr(playwright.chromium, "launch", record)
        _ = launch(
            playwright,
            chrome=browser,
            seed=7,
            block=["images"],
            rules=["||ads.example^"],
            headless=True,
        )
    expected = launch_args(chrome=browser, seed=7, block=["images"], rules=["||ads.example^"])
    assert launched["args"] == expected.args
    assert launched["headless"] is True
    assert "block" not in launched
    assert "rules" not in launched


def test_launch_async_hands_block_and_rules_to_the_cli_not_to_playwright(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STOPHIUM_HOME", str(tmp_path))
    browser = _browser_that_blocks(tmp_path)
    rules_file = tmp_path / "rules.txt"
    _ = rules_file.write_text("||ads.example^", encoding="utf-8")
    launched: dict[str, object] = {}

    async def record(**options: object) -> None:
        launched.update(options)

    async def start() -> None:
        async with async_playwright() as playwright:
            monkeypatch.setattr(playwright.chromium, "launch", record)
            _ = await launch_async(
                playwright,
                chrome=browser,
                seed=7,
                block=["images"],
                rules_file=str(rules_file),
            )

    asyncio.run(start())
    expected = launch_args(chrome=browser, seed=7, block=["images"], rules_file=str(rules_file))
    assert launched["args"] == expected.args
    assert "rules_file" not in launched


def test_unexpected_cli_output_is_an_error() -> None:
    with pytest.raises(ValueError, match="unexpected output"):
        parse('{"executablePath": 1, "args": [], "env": {}}')


@pytest.mark.skipif("STOPHIUM_CHROME" not in os.environ, reason="needs a browser binary")
def test_launch_starts_the_browser_through_playwright_with_the_identity() -> None:
    with sync_playwright() as playwright:
        browser = launch(playwright, timezone="Asia/Tokyo")
        try:
            page = browser.new_page()
            assert page.evaluate("Intl.DateTimeFormat().resolvedOptions().timeZone") == "Asia/Tokyo"
        finally:
            browser.close()


def test_cli_failure_reports_its_stderr() -> None:
    with pytest.raises(RuntimeError, match="unexpected argument"):
        launch_args(chrome="--bogus")


@pytest.mark.skipif("STOPHIUM_CHROME" not in os.environ, reason="needs a browser binary")
def test_launch_async_starts_the_browser_with_the_identity() -> None:
    async def check_timezone() -> None:
        async with async_playwright() as playwright:
            browser = await launch_async(playwright, timezone="Asia/Tokyo")
            try:
                page = await browser.new_page()
                timezone = "Intl.DateTimeFormat().resolvedOptions().timeZone"
                assert await page.evaluate(timezone) == "Asia/Tokyo"
            finally:
                await browser.close()

    asyncio.run(check_timezone())


POPUP_PAGE = "data:text/html,<p style=height:9in><script>opened=open('about:blank')!==null</script>"
SEEN = "({scrollbar: innerWidth - document.documentElement.clientWidth, opened})"


@pytest.mark.skipif("STOPHIUM_CHROME" not in os.environ, reason="needs a browser binary")
def test_pages_see_scrollbars_and_a_working_popup_blocker() -> None:
    with sync_playwright() as playwright:
        browser = launch(playwright, headless=True)
        try:
            page = browser.new_page()
            _ = page.goto(POPUP_PAGE)
            seen = cast("object", page.evaluate(SEEN))
            assert seen == {"scrollbar": 15, "opened": False}
        finally:
            browser.close()
