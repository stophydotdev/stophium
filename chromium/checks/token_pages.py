"""The pages bench_tokens.py reads: real pages saved once under --pages, a checkout page whose
iframes come from another site, a small form, and the saved pages again with the links of one
flow pointed at each other: sign in, open a search result, read it."""

import os

import harness

CHECKOUT = """<!doctype html><title>Checkout</title><header><a href=/>Shop</a>
<nav><a href=/cart>Cart (2)</a> <a href=/account>Account</a></nav></header>
<main><h1>Checkout</h1><p>2 items, total $48.00</p>
<label>Email <input type=email></label>
<iframe title="Secure card payment" src="{other}/card.html" width=400 height=160></iframe>
<iframe title="Security check" src="{other}/check.html" width=300 height=80></iframe>
<button>Pay $48.00</button>
<iframe title="How checkout works" src="{other}/video.html" width=400 height=220></iframe></main>"""

CARD = """<!doctype html><title>Card</title><label>Card number <input
autocomplete=cc-number placeholder="1234 1234 1234 1234"></label><label>Expiry <input
placeholder="MM / YY"></label><label>CVC <input placeholder=CVC></label><select
aria-label=Country><option>United States<option>Canada<option>United Kingdom</select>"""

CHECK = """<!doctype html><title>Check</title><label><input type=checkbox> I'm not a robot</label>
<a href=/privacy>Privacy</a> <a href=/terms>Terms</a>"""

VIDEO = """<!doctype html><title>Video</title><a href=/watch>How checkout works</a>
<button aria-label=Play>&#9654;</button><button aria-label=Mute>&#128263;</button>
<a href=/watch>Watch on the video site</a>"""

FORM = """<!doctype html><title>Order</title><main><h1>Order</h1><form action=placed.html>
<label>Name <input id=name name=name></label>
<label>Email <input id=email type=email name=email></label>
<label>Plan <select id=plan name=plan><option>Free<option>Pro<option>Team</select></label>
<label><input id=agree type=checkbox name=agree> I agree to the terms</label>
<button id=go>Place order</button></form></main>"""

PLACED = """<!doctype html><title>Order placed</title><main><h1>Thank you</h1>
<p id=out>Order 1042 placed.</p><a href=order.html>Back to the shop</a></main>"""

#: Each real page, and the selector `get text` reads on it.
REAL = {"search": "h1", "article": "h1", "login": "h1", "product": "h1", "docs": "h1",
        "table": "h1", "news": ".titleline", "wiki": "h1", "repo": "[itemprop=name]"}

#: Where the flow's links and form go, on the saved pages: page, text to find, replacement.
FLOW = [("login", 'action="/session" accept-charset="UTF-8" method="post"',
         'action="{here}/flow/search.html" method="get"'),
        ("search", 'href="/crates/pyo3-async-runtimes"', 'href="{here}/flow/repo.html"')]


def serve(saved):
    """Serves the saved pages and the made ones; returns the server, its address on
    127.0.0.1 and the names of the real pages found under ``saved``."""
    pages = {}
    real = [name for name in REAL if os.path.exists(f"{saved}/{name}.html")]
    for name in real:
        with open(f"{saved}/{name}.html", encoding="utf-8") as page:
            pages[f"/{name}.html"] = page.read()
    pages.update({"/order.html": FORM, "/placed.html": PLACED, "/card.html": CARD,
                  "/check.html": CHECK, "/video.html": VIDEO})
    server = harness.serve(pages)
    here = f"http://127.0.0.1:{server.server_port}"
    pages["/checkout.html"] = CHECKOUT.format(other=f"http://localhost:{server.server_port}")
    for name in ("login", "search", "repo"):
        pages[f"/flow/{name}.html"] = pages.get(f"/{name}.html", "")
    for name, text, replacement in FLOW:
        page = pages[f"/flow/{name}.html"]
        pages[f"/flow/{name}.html"] = page.replace(text, replacement.format(here=here), 1)
    return server, here, real
