#!/usr/bin/env python3
"""Measures how long the diff an action prints is next to a fresh snapshot of the page after it,
on public pages, to pick the share past which stophium prints the snapshot instead.

Build stophium with FRESH_PERCENT set past any diff, then:

  STOPHIUM_CHROME=... python3 chromium/checks/diff_share.py --stophium /path/to/stophium
"""

import argparse
import json
import subprocess

FLOWS = [
    ("form: fill a field", "https://httpbin.org/forms/post",
     [["fill", "input[name=custname]", "Ada"]]),
    ("form: tick a box", "https://httpbin.org/forms/post",
     [["check", "input[value=bacon]"]]),
    ("todo: add one", "https://demo.playwright.dev/todomvc/",
     [["fill", ".new-todo", "milk"], ["press", "Enter"]]),
    ("todo: filter", "https://demo.playwright.dev/todomvc/",
     [["fill", ".new-todo", "milk"], ["press", "Enter"], ["click", "a[href='#/completed']"]]),
    ("wikipedia: suggestions", "https://en.wikipedia.org/wiki/Main_Page",
     [["fill", "input[name=search]", "rust lang"]]),
    ("shop: sign in", "https://www.saucedemo.com/",
     [["fill", "#user-name", "standard_user"], ["fill", "#password", "secret_sauce"],
      ["click", "#login-button"]]),
    ("shop: add to cart", "https://www.saucedemo.com/inventory.html",
     [["click", "#add-to-cart-sauce-labs-backpack"]]),
    ("shop: open cart", "https://www.saucedemo.com/inventory.html",
     [["click", ".shopping_cart_link"]]),
    ("react docs: next page", "https://react.dev/learn",
     [["click", "a[href='/learn/describing-the-ui']"]]),
    ("quotes: next page", "https://quotes.toscrape.com/js/",
     [["click", "li.next a"]]),
]


def run(stophium, *argv):
    done = subprocess.run([stophium, "--json", *argv], capture_output=True, text=True)
    return json.loads(done.stdout or "{}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--stophium", required=True)
    args = parser.parse_args()
    print(f"{'flow':28} {'diff':>7} {'fresh':>7} {'share':>6}")
    for name, url, steps in FLOWS:
        run(args.stophium, "open", url)
        run(args.stophium, "snapshot")
        page = {}
        for step in steps:
            page = run(args.stophium, *step).get("page") or {}
        if page.get("kind") != "diff":
            print(f"{name:28} {page.get('kind', 'failed'):>7}")
            continue
        diff = len(page["diff"])
        fresh = len(run(args.stophium, "snapshot")["snapshot"])
        print(f"{name:28} {diff:7} {fresh:7} {diff / fresh:6.0%}")
    run(args.stophium, "close")


if __name__ == "__main__":
    main()
