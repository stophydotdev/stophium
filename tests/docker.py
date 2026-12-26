"""Checks a container started with STOPHIUM_TOKEN: docker.py <token>. Needs stophwright."""

import sys
import urllib.error
import urllib.request

from stophwright.sync_api import Error, sync_playwright

LOOK = "[screen.width, screen.height, innerWidth, innerHeight, navigator.webdriver]"

with sync_playwright() as playwright:
    server = "ws://127.0.0.1:9222/"
    browser = playwright.chromium.connect(server + sys.argv[1])
    page = browser.new_context(no_viewport=True).new_page()
    assert page.evaluate(LOOK) == [1920, 1080, 1280, 720, False], page.evaluate(LOOK)
    browser.close()
    for wrong in (server, server + "wrong", "http://127.0.0.1:9222"):
        try:
            playwright.chromium.connect(wrong, timeout=10000)
        except Error:
            continue
        sys.exit("The server let in someone without the token")

for path in ("", "json", "json/version", sys.argv[1]):
    try:
        urllib.request.urlopen(f"http://127.0.0.1:9222/{path}", timeout=10)
    except urllib.error.HTTPError as error:
        assert error.code == 404 and not error.read(), f"/{path} answered"
    else:
        sys.exit(f"The server answered /{path} without the token")
