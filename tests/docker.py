"""Checks a container started with STOPHIUM_TOKEN: docker.py <token>. Needs stophwright."""

import sys

from stophwright.sync_api import Error, sync_playwright

LOOK = "[screen.width, screen.height, innerWidth, innerHeight, navigator.webdriver]"

with sync_playwright() as playwright:
    server = "ws://127.0.0.1:9222/"
    browser = playwright.chromium.connect(server + sys.argv[1])
    page = browser.new_context(no_viewport=True).new_page()
    assert page.evaluate(LOOK) == [1920, 1080, 1280, 720, False], page.evaluate(LOOK)
    browser.close()
    for wrong in ("", "wrong"):
        try:
            playwright.chromium.connect(server + wrong, timeout=10000)
        except Error:
            continue
        sys.exit("The server let in someone without the token")
