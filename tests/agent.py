"""Checks what a browser-use agent needs from the browser, without a model.

Needs browser-use 1.0.12: agent.py <chrome> [browser options]. The steps run in the same
worker as the code a model writes.
"""

import asyncio
import http.server
import os
import pathlib
import sys
import tempfile
import threading
import time

os.environ["ANONYMIZED_TELEMETRY"] = "false"
from browser_use.browser import local
from browser_use.browser.browser import Browser
from browser_use.repl.session import Repl

SHOP = """<!doctype html><title>Shop</title>
<style>
  @keyframes slide { to { margin-left: 100px } }
  #box { width: 40px; height: 40px; background: rgb(255, 0, 0); animation: slide 1s infinite }
  #menu { opacity: 0; transition: opacity .2s } #menu.open { opacity: 1 }
  #list { height: 100px; overflow: auto }
</style>
<div style="position: absolute; left: 0; top: 0; width: 100px; height: 20px; background: rgb(0, 0, 255)"></div>
<canvas id=canvas width=100 height=20 style="position: absolute; left: 100px; top: 0"></canvas>
<div style="height: 20px"></div><div id=box></div>
<button onclick="count.textContent++; menu.classList.toggle('open')">Add to cart</button> <b id=count>0</b>
<div id=menu>Menu shown</div>
<button onclick="answer.textContent = confirm('Sure?')">Delete</button> <b id=answer></b>
<input id=query aria-label=Search oninput="typed.textContent = this.value"> <b id=typed></b>
<select aria-label=Size onchange="chosen.textContent = this.value"><option>Small<option>Large</select> <b id=chosen></b>
<input type=file id=file onchange="file.files[0].text().then((text) => (sent.textContent = text))"> <b id=sent></b>
<a href="/report" download="report.txt">Report</a> <a href="/next">Next page</a>
<div id=list><div style="height: 2000px">Rows</div></div>
<iframe src="http://localhost:%d/frame"></iframe>
<div style="height: 3000px"></div><p id=lazy>waiting</p>
<iframe src="http://localhost:%d/moved"></iframe>
<script>
  const pen = canvas.getContext("2d");
  pen.fillStyle = "rgb(0, 255, 0)";
  pen.fillRect(0, 0, 100, 20);
  new IntersectionObserver(([{ isIntersecting }]) => {
    if (isIntersecting) lazy.textContent = "loaded";
  }).observe(lazy);
  moves = 0;
  addEventListener("mousemove", () => moves++);
</script>"""

SETUP = """
import io, os, pathlib, re, time
from PIL import Image

def until(expression, seconds=3):
    end = time.monotonic() + seconds
    while not (value := js(expression)):
        assert time.monotonic() < end, f"{expression} never became true"
        time.sleep(0.02)
    return value

def find(name):
    return int(re.search(rf'\\[(\\d+)\\] [^\\n"]*"{name}"', bu.state(max=30000))[1])

def colors():
    shot = Image.open(screenshot()).convert("RGB")
    return [tuple(round(part / 255) for part in shot.getpixel(point)) for point in ((50, 10), (150, 10))]
"""

STEPS = {
    "open": "new_tab(ROOT + '/'); wait_for_load(); assert page_info()['title'] == 'Shop'",
    "visible": "assert js('return document.visibilityState === \"visible\" && document.hasFocus()')",
    "read": """
page = bu.state()
for text in ("Add to cart", "Search", "Size", "Next page", "Rows"):
    assert text in page, f"{text} is missing"
assert "Menu shown" not in page, "hidden text was read"
""",
    "ended requests": """
started, ended = set(), set()
for event in drain_events():
    request = (event.get("session_id"), event["params"].get("requestId"))
    if event["method"] == "Network.requestWillBeSent" and event["params"].get("type") == "Document":
        started.add(request)
    elif event["method"] in ("Network.loadingFinished", "Network.loadingFailed"):
        ended.add(request)
assert len(started) >= 3, "the page and its frames were not requested"
assert started <= ended, f"{len(started - ended)} requests never ended"
""",
    "frames": """
js("frames_seen = 0; tick = () => { frames_seen++; requestAnimationFrame(tick); }; tick()")
until("frames_seen > 10", 1)
""",
    "animation": "left = js('box.offsetLeft'); until(f'box.offsetLeft !== {left}', 1)",
    "click": """
bu.click(find("Add to cart"))
assert js("count.textContent") == "1"
until("getComputedStyle(menu).opacity === '1'", 1)
assert "Menu shown" in bu.state()
""",
    "mouse": """
click_at_xy(1000, 40)
js("moves = 0")
click_at_xy(400, 600)
assert js("moves") > 2, "the mouse jumped"
""",
    "type": "bu.type(find('Search'), 'red shoes'); assert js('typed.textContent') == 'red shoes'",
    "replace": "bu.type(find('Search'), 'hat'); assert js('typed.textContent') == 'hat'",
    "select": "bu.type(find('Size'), 'Large'); assert js('chosen.textContent') == 'Large'",
    "dialog": "bu.click(find('Delete')); assert js('answer.textContent') == 'true'",
    "upload": """
pathlib.Path("cv.txt").write_text("my cv")
upload_file("#file", os.path.abspath("cv.txt"))
until("sent.textContent === 'my cv'")
""",
    "screenshot": "seen = colors(); assert seen == [(0, 0, 1), (0, 1, 0)], seen",
    "fresh screenshot": """
for n in (40, 200):
    js(f"document.querySelector('div').style.background = 'rgb({n}, {n}, {n})'")
    time.sleep(0.2)
    seen = Image.open(screenshot()).convert("RGB").getpixel((50, 10))
    assert all(abs(part - n) < 9 for part in seen), seen
js("document.querySelector('div').style.background = 'rgb(0, 0, 255)'")
""",
    "scroll a list": """
x, y = js("const { x, y } = list.getBoundingClientRect(); return [x + 20, y + 20]")
scroll(x, y, dy=300)
until("list.scrollTop >= 300", 1)
""",
    "embedded page": """
if "Embedded" not in bu.state():
    assert js("document.body.innerText", target_id=iframe_target("/frame")) == "Embedded"
""",
    "lazy content": "scroll(600, 300, dy=5000); until(\"lazy.textContent === 'loaded'\")",
    "download": """
bu.click(find("Report"))
end = time.monotonic() + 5
while not (report := pathlib.Path("downloads/report.txt")).exists() and time.monotonic() < end:
    time.sleep(0.05)
assert report.read_text() == "the report"
""",
    "two tabs": """
shop = current_tab()["targetId"]
new_tab(ROOT + "/next"); wait_for_load()
assert js("document.visibilityState") == "visible"
switch_tab(shop)
until("document.visibilityState === 'visible'")
js("scrollTo(0, 0)")
seen = colors()
assert seen == [(0, 0, 1), (0, 1, 0)], seen
""",
    "scroll after a switch": "scroll(600, 300, dy=200); until('scrollY > 0', 1)",
    "follow a link": "bu.click(find('Next page')); assert js('location.pathname') == '/next'",
    "back": "js('history.back()'); until(\"document.title === 'Shop' && document.readyState === 'complete'\")",
}

# browser-use reads a page at once when its requests have ended, and otherwise waits 800 ms or more.
LIMITS = {"read": 600}


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        port = self.server.server_port
        kind, body = {
            "/": ("text/html", SHOP % (port, port)),
            "/frame": ("text/html", "<button>Embedded</button>"),
            "/outer": ("text/html", f"<iframe src='http://127.0.0.1:{port}/inner'></iframe>"),
            "/next": ("text/html", "<title>Next</title><p>Next page</p>"),
            "/report": ("text/plain", "the report"),
        }.get(self.path, ("text/plain", ""))
        self.send_response(302 if self.path == "/moved" else 200)
        self.send_header("Location", "/outer")
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body.encode())

    def log_message(self, *args):
        pass


async def main(chrome, options):
    arguments = local.chrome_args
    local.chrome_args = lambda *args, **kwargs: [*options, *arguments(*args, **kwargs)]
    failed = []
    with (
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site) as site,
        tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder,
    ):
        threading.Thread(target=site.serve_forever, daemon=True).start()
        folder = pathlib.Path(folder)
        browser = Browser("chromium", executable_path=chrome, headless=True)
        browser._downloads_dir = folder / "downloads"
        repl = None
        try:
            repl = Repl(folder, await browser.start(), mode="ultrafast")
            ready = await repl.call("exec", f"ROOT = 'http://127.0.0.1:{site.server_port}'\n{SETUP}", 20)
            if ready["error"]:
                sys.exit(ready["error"])
            for name, code in STEPS.items():
                started = time.monotonic()
                result = await repl.call("exec", code, 15)
                took = (time.monotonic() - started) * 1000
                print(f"{name:22} {took:6.0f} ms")
                if result["error"]:
                    failed.append(f"{name}: {result['error'].strip().splitlines()[-1]}")
                elif took > LIMITS.get(name, took):
                    failed.append(f"{name}: took {took:.0f} ms, over {LIMITS[name]} ms")
        finally:
            if repl:
                await repl.close()
            await browser.stop()
            site.shutdown()
    if failed:
        sys.exit("An agent cannot:\n" + "\n".join(failed))
    print("agent passed")


if __name__ == "__main__":
    asyncio.run(main(sys.argv[1], sys.argv[2:]))
