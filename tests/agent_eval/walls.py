"""Free page loads on heavily protected sites: does the real page open, or a wall? No clicks, no captcha solving."""
import asyncio, base64, json, os, pathlib, random, re, shutil, subprocess, sys, tempfile, time
import websockets

HERE = pathlib.Path(__file__).resolve().parent
OUT = HERE / "out"
OUT.mkdir(exist_ok=True)
STOPHIUM = [str(HERE / "stophium/chrome"), "--headless=new", "--enable-features=NetworkServiceSandbox"]
CHROME = str(HERE / "chrome/chrome")
BROWSERS = {"stophium": STOPHIUM, "chrome-headless": [CHROME, "--headless=new"], "chrome-window": [CHROME]}
# name: (protection as publicly known, address, text only the real page has)
SITES = {
    "npm": ("Cloudflare", "https://www.npmjs.com/package/zod", r"weekly downloads"),
    "stackoverflow": ("Cloudflare", "https://stackoverflow.com/questions/11227809", r"branch predict"),
    "worldbank": ("Cloudflare", "https://data.worldbank.org/indicator/SP.POP.TOTL?locations=IS", r"population, total"),
    "indeed": ("Cloudflare", "https://www.indeed.com/jobs?q=nurse&l=Texas", r"jobs in texas|nurse jobs"),
    "g2": ("DataDome", "https://www.g2.com/products/slack/reviews", r"slack reviews"),
    "udemy": ("Cloudflare", "https://www.udemy.com/courses/development/", r"development courses"),
    "glassdoor": ("Cloudflare", "https://www.glassdoor.com/Reviews/index.htm", r"compan(y|ies).{0,40}review|reviews"),
    "tripadvisor": ("DataDome", "https://www.tripadvisor.com/Restaurants-g187147-Paris_Ile_de_France.html", r"restaurants in paris|paris restaurants"),
    "leboncoin": ("DataDome", "https://www.leboncoin.fr/recherche?category=2", r"annonces"),
    "etsy": ("DataDome", "https://www.etsy.com/search?q=mug", r"results|mug"),
    "walmart": ("HUMAN", "https://www.walmart.com/search?q=lego", r"results for|add to cart|options"),
    "zillow": ("HUMAN", "https://www.zillow.com/austin-tx/", r"austin tx|homes for sale|real estate"),
    "homedepot": ("Akamai", "https://www.homedepot.com/p/204279858", r"dewalt"),
    "lowes": ("Akamai", "https://www.lowes.com/search?searchTerm=drill", r"drill"),
    "bestbuy": ("Akamai", "https://www.bestbuy.com/site/searchpage.jsp?st=headphones", r"headphones"),
    "nike": ("Akamai and Kasada", "https://www.nike.com/w/mens-shoes-nik1zy7ok", r"men's shoes"),
    "canadagoose": ("Kasada", "https://www.canadagoose.com/us/en/men/outerwear/", r"outerwear|parka"),
    "realtor": ("Kasada", "https://www.realtor.com/realestateandhomes-search/Austin_TX", r"homes for sale"),
    "ticketmaster": ("own", "https://www.ticketmaster.com/discover/concerts", r"concert"),
    "reddit": ("own", "https://www.reddit.com/r/IAmA/comments/z1c9z/", r"presidentobama|barack obama"),
    "amazon": ("own", "https://www.amazon.com/s?k=usb+cable", r"results for|usb.{0,40}cable"),
    "google": ("own", "https://www.google.com/search?q=axolotl+habitat", r"wikipedia|people also ask"),
    "imdb": ("AWS WAF", "https://www.imdb.com/title/tt0111161/", r"shawshank"),
}
WALL = re.compile(
    r"just a moment|attention required|performing security verification|you have been blocked|error 10[012]\d|access denied|errors\.edgesuite"
    r"|robot or human|press (&|and) hold|access to this page has been denied|captcha-delivery|please enable js and disable|geo\.captcha"
    r"|pardon our interruption|incapsula|verify (that )?you('| a)re (a )?human|verify(ing)? you are human|are you a robot|unusual traffic"
    r"|enter the characters you see|blocked by network security|network policy|enable javascript and cookies|not a robot|prove your humanity"
    r"|403 forbidden|additional verification required|your browsing activity has been paused|continue shopping|let's confirm|help us protect"
    r"|security check|something went wrong|you've been blocked", re.I)
LOOK = """JSON.stringify({url: location.href, title: document.title, text: (document.body?.innerText || '').slice(0, 20000),
 size: (document.body?.innerText || '').length, status: performance.getEntriesByType('navigation')[0]?.responseStatus,
 frames: [...document.querySelectorAll('iframe')].map(f => f.src).join(' ').slice(0, 1500), ready: document.readyState})"""


def verdict(site, page):
    text = f"{page.get('title', '')} {page.get('text', '')}".replace("\u2019", "'")
    real = bool(re.search(SITES[site][2], text, re.I)) and page.get("size", 0) > 1200
    wall = WALL.search(f"{text[:3000]} {page.get('frames', '') if page.get('size', 0) < 1200 else ''}")
    if real and (page.get("status") or 200) < 400:
        return "opened", ""
    return ("wall", wall[0]) if wall else ("unclear", f"status {page.get('status')}, {page.get('size')} characters")


async def load(site, name, number):
    profile = tempfile.mkdtemp(prefix="wall-")
    flags = ["--remote-debugging-port=0", f"--user-data-dir={profile}", "--no-first-run", "--no-default-browser-check", "--window-size=1440,900", "about:blank"]
    env = {"PATH": "/usr/bin:/bin", "HOME": profile, "LANG": "en_US.UTF-8", "DISPLAY": ":77"}
    process = subprocess.Popen([*BROWSERS[name], *flags], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    row = {"site": site, "kind": SITES[site][0], "browser": name, "round": number, "at": round(time.time())}
    start = time.monotonic()
    try:
        port = pathlib.Path(profile, "DevToolsActivePort")
        while not (port.exists() and port.read_text().count("\n")):
            if time.monotonic() - start > 20 or process.poll() is not None:
                raise RuntimeError("the browser did not start")
            await asyncio.sleep(0.1)
        number_, path = port.read_text().split("\n")[:2]
        async with websockets.connect(f"ws://127.0.0.1:{number_}{path}", max_size=None) as socket:
            count = 0

            async def call(method, session=None, **params):
                nonlocal count
                count += 1
                mine = count
                await socket.send(json.dumps({"id": mine, "method": method, "params": params, **({"sessionId": session} if session else {})}))
                while True:
                    answer = json.loads(await asyncio.wait_for(socket.recv(), 40))
                    if answer.get("id") == mine:
                        if "error" in answer:
                            raise RuntimeError(answer["error"]["message"])
                        return answer["result"]

            target = next(t for t in (await call("Target.getTargets"))["targetInfos"] if t["type"] == "page")
            session = (await call("Target.attachToTarget", targetId=target["targetId"], flatten=True))["sessionId"]
            start = time.monotonic()
            result = await call("Page.navigate", session, url=SITES[site][1])
            page, state = {}, ("error", result.get("errorText", ""))
            opened = 0
            while not result.get("errorText") and time.monotonic() - start < 30:
                await asyncio.sleep(1)
                try:
                    page = json.loads((await call("Runtime.evaluate", session, expression=LOOK))["result"]["value"])
                except (RuntimeError, KeyError):
                    continue  # the page is changing
                state = verdict(site, page)
                if state[0] == "wall":
                    row["met_wall"] = state[1]
                opened = opened + 1 if state[0] == "opened" else 0
                if opened == 3:  # it stays open
                    break
            row |= {"outcome": state[0], "why": state[1], "seconds": round(time.monotonic() - start, 1), "status": page.get("status"),
                    "size": page.get("size"), "title": page.get("title", "")[:100], "url": page.get("url", "")[:150]}
            try:
                shot = await call("Page.captureScreenshot", session, format="jpeg", quality=45)
                (OUT / f"{number}-{site}-{name}.jpg").write_bytes(base64.b64decode(shot["data"]))
            except Exception:
                pass
    except Exception as error:
        row |= {"outcome": "error", "why": f"{type(error).__name__}: {error}"[:200]}
    finally:
        try:
            os.killpg(process.pid, 9)
        except ProcessLookupError:
            pass
        process.wait()
        shutil.rmtree(profile, ignore_errors=True)
    with open(OUT / "rows.jsonl", "a") as file:
        file.write(json.dumps(row) + "\n")
    print(number, site, name, row["outcome"], row.get("why"), row.get("seconds"), flush=True)


async def main(rounds, sites):
    rng, gate = random.Random(20261225), asyncio.Semaphore(4)
    display = subprocess.Popen(["Xvfb", ":77", "-screen", "0", "1920x1080x24", "-nolisten", "tcp"], stderr=subprocess.DEVNULL)
    for number in rounds:
        async def one(site):
            order = rng.sample(list(BROWSERS), 3)
            async with gate:
                for name in order:
                    await load(site, name, number)
                    await asyncio.sleep(6)
        await asyncio.gather(*(one(site) for site in rng.sample(sites, len(sites))))
    display.terminate()
    print("DONE", flush=True)


if __name__ == "__main__":
    asyncio.run(main([int(n) for n in sys.argv[1].split(",")], sys.argv[2].split(",") if len(sys.argv) > 2 else list(SITES)))
