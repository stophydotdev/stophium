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
