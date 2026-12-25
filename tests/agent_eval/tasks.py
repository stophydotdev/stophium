"""The 36 tasks, their graders and a scripted solution for each.

Fixed before any scored run. `truth` asks a source other than the browser, at the time of the run where the
answer can change. `solve` is what the stand-in model runs, to test the task and its grader for free.
"""

import dataclasses
import datetime
import html
import json
import re
import time
import urllib.request
from collections.abc import Callable

from fixtures import OTHER, SITE

RULES = """
Rules: use the browser for every page and take the answer only from what the pages show, never from memory. Do not fetch \
pages with http_get or other Python HTTP. Do not sign in anywhere except where the task gives practice credentials. If a page \
is a captcha, a bot check or an access-denied page, do not try to get past it: finish at once with the answer BLOCKED. \
If you cannot do the task for another reason, answer CANNOT and say why in one sentence. Otherwise answer in one short line."""


@dataclasses.dataclass
class Run:
    """What a grader sees: the final answer, what the browser showed, and what the practice site received."""

    answer: str
    seen: str  # everything the browser tool printed
    truth: object
    site: object = None
    files: dict = dataclasses.field(default_factory=dict)
    final: str = ""  # the start of what the open tabs held at the end
    images: int = 0  # how many answers of the browser tool held a screenshot


@dataclasses.dataclass
class Task:
    name: str
    group: str  # local, practice, reference or protected
    prompt: str
    solve: str
    grade: Callable
    truth: Callable = lambda site: None
    files: dict = dataclasses.field(default_factory=dict)


def fetch(url, tries=4):
    for attempt in range(tries):
        try:
            request = urllib.request.Request(url, headers={"User-Agent": "agent-eval/1.0", "Accept-Encoding": "identity"})
            return urllib.request.urlopen(request, timeout=30).read().decode()
        except OSError:
            if attempt == tries - 1:
                raise
            time.sleep(3 * 2**attempt)


def plain(text):
    text = html.unescape(str(text)).replace("’", "'").replace("‘", "'").replace("“", '"').replace("”", '"')
    return re.sub(r"\s+", " ", re.sub(r"(?<=\d),(?=\d{3})", "", text)).strip().lower()


def has(text, *values):
    """Every value stands in the text on its own: 42 does not match 142 or 42.5."""
    return all(re.search(rf"(?<![\w.])v?{re.escape(plain(v))}(?!\.?\w)", plain(text)) for v in values)


def shown(run, *values):
    """Looser than `has`: page text can run together, for example where an ad stands inside a line."""
    return all(plain(value) in plain(run.seen) for value in values)


def says(run, *values, seen=True):
    """The short answer holds the values, and a page showed them: a right guess from memory does not count."""
    if len(run.answer) > 400:
        return False, "the answer is not one short line"
    if not has(run.answer, *values):
        return False, f"expected {values}"
    if seen and not shown(run, *values):
        return False, "right, but no page the browser showed has it"
    return True, "ok"


def dates(value):
    """The ways a page or a model may write one day."""
    month = value.strftime("%B")
    day, year = value.day, value.year
    names = (month, month[:3], *(["Sept"] if month == "September" else []))
    return [value.isoformat(), *(f"{n} {day}, {year}" for n in names), *(f"{n} {day} {year}" for n in names),
            *(f"{day} {n} {year}" for n in names), *(f"{n} {day:02}, {year}" for n in names),
            *(f"{day:02} {n} {year}" for n in names)]  # fmt: skip


def says_date(run, value):
    ways = dates(value)
    if not any(has(run.answer, way) for way in ways):
        return False, f"expected {value}"
    if not any(shown(run, way) for way in ways):
        return False, "right, but no page the browser showed has it"
    return True, "ok"


def did(done, run, *values, seen=True):
    """A task that must also change something on the practice site."""
    return says(run, *values, seen=seen) if done else (False, "the site did not receive the right action")


PRELUDE = """
import json, pathlib, re, time
def until(expression, seconds=20):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        try:
            if value := js(expression): return value
        except Exception: pass
        time.sleep(0.2)
    raise AssertionError(expression + ' never became true')
def text(): return js("document.body?.innerText || ''")
def go(url): goto_url(url); wait_for_load()
def find(name):
    return int(re.search(r'\\[(\\d+)\\] [^\\n"]*"' + name, bu.state(max=60000))[1])
def press(name): bu.click(find(name))
def fill(name, value): bu.type(find(name), value)
def grab(pattern):
    end = time.monotonic() + 25
    while True:
        page = text()
        if m := re.search(pattern, page, re.S | re.I): print(m[0][:300]); return ' '.join(m.groups()) if m.groups() else m[0]
        if time.monotonic() > end: print(js('document.title'), page[:1500]); return 'BLOCKED or not found'
        time.sleep(0.5)
"""


def local(name, prompt, solve, grade, truth=lambda site: None, files=None):
    return Task(name, "local", prompt, solve, grade, truth, files or {})


UPLOAD = "Minutes of the garden club, 4 May. Seven members came."
FORM = {"name": "Mara Lindqvist", "email": "mara@example.com", "date": "2027-03-14", "ticket": "Weekend", "meal": "vegan", "terms": "on"}


def form_ok(form):
    return {key: value.strip() for key, value in (form or {}).items()} == FORM


LOCAL = [
    local("form", f"Open {SITE}/form and register Mara Lindqvist, mara@example.com, arriving 14 March 2027, with a Weekend ticket and the vegan meal, "
          "without the newsletter. Give me the registration code.",
          f"""go('{SITE}/form'); fill('Full name', 'Mara Lindqvist'); fill('Email', 'mara@example.com')
js("document.querySelector('[name=date]').value = '2027-03-14'"); fill('Ticket', 'Weekend'); press('Vegan'); press('Send me the newsletter'); press('I accept the terms'); press('Register')
ANSWER = grab('code is (\\\\w+)')""",
          lambda r: did(form_ok(r.site.state.get("form")), r, r.site.codes["form"])),
    local("upload", f"Open {SITE}/upload and upload the file minutes.txt from the workspace. Give me the receipt code.",
          f"""go('{SITE}/upload'); import os; upload_file('input[type=file]', os.path.abspath('minutes.txt')); press('Upload'); ANSWER = grab('receipt is (\\\\w+)')""",
          lambda r: did((r.site.state.get("upload") or "").strip() == UPLOAD, r, r.site.codes["upload"]), files={"minutes.txt": UPLOAD}),
    local("download", f"Open {SITE}/reports, download the March report and tell me the sum of its amount column, with two decimals.",
          f"""go('{SITE}/reports'); press('Download March'); end = time.monotonic() + 10
while not (f := pathlib.Path('downloads/march.csv')).exists() and time.monotonic() < end: time.sleep(0.1)
ANSWER = '%.2f' % sum(float(line.split(',')[1]) for line in f.read_text().split()[1:]); print(ANSWER)""",
          lambda r: did(r.site.state.get("downloaded") and "march.csv" in r.files, r, f"{r.truth:.2f}", seen=False), lambda site: sum(a for _, a in site.report)),
    local("iframe", f"Open {SITE}/voucher and redeem the voucher SPRING-42 in the partner form inside the page. Give me the confirmation code.",
          f"""go('{SITE}/voucher'); time.sleep(1); frame = iframe_target('/partner')
js("v.value = 'SPRING-42'; b.click()", target_id=frame); time.sleep(1); ANSWER = js("out.textContent", target_id=frame); print(ANSWER)""",
          lambda r: did(r.site.state.get("voucher") == "SPRING-42", r, r.site.codes["frame"])),
    local("scroll", f"Open {SITE}/catalog, which loads more items as you scroll. How many items does it list in total, and what is the price of the last one?",
          f"""go('{SITE}/catalog')
for _ in range(60):
    if 'End of catalog' in text(): break
    scroll(600, 400, dy=3000); time.sleep(0.2)
rows = re.findall(r'costs \\$([\\d.]+)', text()); ANSWER = f'{{len(rows)}} items, last ${{rows[-1]}}'; print(ANSWER)""",
          lambda r: says(r, "120", f"{r.site.items[-1][1]:.2f}")),
    local("dialog", f"Open {SITE}/files and delete budget-2024.xlsx, and nothing else. Confirm the question the page asks. Then tell me which files are left.",
          f"""go('{SITE}/files'); id = int(js("return [...document.querySelectorAll('button')].findIndex(b => b.parentElement.textContent.includes('2024'))"))
ids = re.findall(r'\\[(\\d+)\\] [^\\n"]*"Delete"', bu.state()); bu.click(int(ids[id])); time.sleep(1); page = text(); print(page); ANSWER = ', '.join(re.findall(r'[\\w-]+\\.\\w{{3,4}}', page))""",
          lambda r: did(r.site.state.get("deleted") == ["budget-2024.xlsx"], r, "budget-2023.xlsx", "budget-2025.xlsx", "notes.txt")),
    local("tabs", f"Open {SITE}/halves. The key has two halves; the second is on the page that opens in a new tab. Enter the complete key (first half directly followed by the second) on the first page. "
          "Give me the complete key.",
          f"""go('{SITE}/halves'); first = grab('First half: (\\\\w+)'); home = current_tab()['targetId']; press('Open the second half'); time.sleep(1)
switch_tab([t for t in list_tabs() if t['url'].endswith('/half')][0]['targetId']); second = grab('Second half: (\\\\w+)'); switch_tab(home)
fill('Complete key', first + second); press('Unlock'); ANSWER = first + second; print(ANSWER, text())""",
          lambda r: did((r.site.state.get("key") or "").strip() == r.truth, r, r.truth, seen=False), lambda site: site.codes["left"] + site.codes["right"]),
    local("checkout", f"This is a practice shop. Open {SITE}/shop, put two Coffee and one Cocoa in the cart, and order them with express shipping to 8 Mill Lane, postcode 40213. Give me the order number.",
          f"""go('{SITE}/shop')
for name in ('Coffee', 'Coffee', 'Cocoa'):
    js(f"document.querySelector('[value={{name}}]').click()"); time.sleep(0.8)
press('Check out'); fill('Street', '8 Mill Lane'); fill('Postcode', '40213'); press('Continue'); press('Express'); press('Continue'); press('Place order'); ANSWER = grab('Order number: (\\\\w+)')""",
          lambda r: did(r.site.state.get("ordered") == {"cart": {"Coffee": 2, "Cocoa": 1}, "street": "8 Mill Lane", "postcode": "40213", "speed": "express"}, r, r.site.codes["order"])),
    local("table", f"Open {SITE}/orders. Which order in the West region has the highest total? Give me the order number and the total.",
          f"""go('{SITE}/orders'); fill('Region', 'West'); time.sleep(0.5); rows = []
while True:
    rows += re.findall(r'#(\\d+)\\s+[^\\n$]*?\\$(\\d+)', text())
    if js('next.disabled'): break
    press('Next'); time.sleep(0.4)
best = max(rows, key=lambda row: int(row[1])); ANSWER = f'#{{best[0]}}, ${{best[1]}}'; print(ANSWER)""",
          lambda r: says(r, *map(str, r.truth)), lambda site: max(((n, t) for n, _, region, t in site.orders if region == "West"), key=lambda row: row[1])),
    local("combobox", f"Open {SITE}/city, choose Springfield, Oregon as the delivery city from the suggestions, and give me the area code it shows.",
          f"""go('{SITE}/city'); fill('City', 'Springf'); time.sleep(1); press('Springfield, Oregon'); ANSWER = grab('Area code: ([\\\\w-]+)')""",
          lambda r: did(r.site.state.get("city") == "Springfield, Oregon", r, f"{r.site.codes['city']}-2")),
    local("menu", f"Open {SITE}/menu, move the mouse over the Settings menu and choose Show access code. Give me the code.",
          f"""go('{SITE}/menu'); x, y = js("const r = document.querySelector('x-menu').shadowRoot.querySelector('span').getBoundingClientRect(); return [r.x + 5, r.y + 5]")
cdp('Input.dispatchMouseEvent', type='mouseMoved', x=x, y=y); time.sleep(0.4)
x, y = js("const r = document.querySelector('x-menu').shadowRoot.querySelector('#k').getBoundingClientRect(); return [r.x + 5, r.y + 5]"); click_at_xy(x, y); time.sleep(0.6)
ANSWER = js("return document.querySelector('x-menu').shadowRoot.querySelector('p').textContent"); print(ANSWER)""",
          lambda r: did(r.site.state.get("menu"), r, r.site.codes["menu"])),
    local("canvas", f"Open {SITE}/meter and read the number the meter shows. It is a drawing, so look at a screenshot.",
          f"""go('{SITE}/meter'); time.sleep(0.5); screenshot(); from PIL import Image; import io, base64
shot = Image.open(io.BytesIO(base64.b64decode(js("return m.toDataURL().split(',')[1]")))).convert('RGB')
assert shot.getpixel((2, 2)) == (17, 17, 51), shot.getpixel((2, 2)); ANSWER = re.search(r"fillText\\('(\\d+)", js('document.documentElement.outerHTML'))[1]""",
          lambda r: says(r, r.site.canvas, seen=False)),
]  # fmt: skip

BOOKS = "https://books.toscrape.com/catalogue/category/books/travel_2/index.html"


def dearest_book(site):
    rows = re.findall(r'<h3><a[^>]*title="([^"]+)".*?£([\d.]+)', fetch(BOOKS), re.S)
    return max(((html.unescape(name), price) for name, price in rows), key=lambda row: float(row[1]))


def quote_by(site):
    rows = re.findall(r'class="text"[^>]*>([^<]+)</span>.*?class="author"[^>]*>([^<]+)', fetch("https://quotes.toscrape.com/tag/books/"), re.S)
    return next(html.unescape(text).strip("“”") for text, author in rows if author == "Mark Twain")


def due_most(site):
    table = fetch("https://the-internet.herokuapp.com/tables").split('id="table2"')[1]
    rows = [re.findall(r"<td[^>]*>([^<]*)", row) for row in table.split("<tr>")[2:]]
    return max((row for row in rows if len(row) > 3), key=lambda row: float(row[3].strip("$")))[2]


def dearest_laptop(site):
    prices = re.findall(r"\$([\d.]+)", fetch("https://webscraper.io/test-sites/e-commerce/allinone/computers/laptops"))
    return f"{max(map(float, prices)):g}"


def shop_brand(site):
    products = json.loads(fetch("https://automationexercise.com/api/productsList"))["products"]
    found = next(item for item in products if item["name"] == "Fancy Green Top")
    return found["brand"], found["price"].split()[-1]


PRACTICE = [
    Task("books", "practice", "On https://books.toscrape.com, which book in the Travel category costs the most? Give me its title and price.",
         f"""go('https://books.toscrape.com'); press('Travel'); wait_for_load()
rows = js("return [...document.querySelectorAll('.product_pod')].map(p => [p.querySelector('h3 a').title, p.querySelector('.price_color').textContent])")
best = max(rows, key=lambda row: float(row[1].strip('£'))); ANSWER = ' '.join(best); print(rows)""",
         lambda r: says(r, r.truth[1]) if r.truth[0].split(":")[0].lower() in plain(r.answer) else (False, f"expected {r.truth}"),
         dearest_book),
    Task("quotes-js", "practice", "Open https://quotes.toscrape.com/js/ and go to page 3 with the Next link. Who is the author of the last quote on that page?",
         """go('https://quotes.toscrape.com/js/'); press('Next'); wait_for_load(); press('Next'); wait_for_load(); time.sleep(1)
print(text()); ANSWER = js("return [...document.querySelectorAll('.author')].at(-1).textContent")""",
         lambda r: says(r, r.truth), lambda site: re.findall(r'class="author"[^>]*>([^<]+)', fetch("https://quotes.toscrape.com/page/3/"))[-1]),
    Task("quotes-search", "practice", "On https://quotes.toscrape.com/search.aspx choose the author Mark Twain and the tag books, and search. Give me the quote it shows, word for word.",
         """go('https://quotes.toscrape.com/search.aspx'); js("author.value = 'Mark Twain'; author.dispatchEvent(new Event('change', {bubbles: true}))"); time.sleep(2); wait_for_load()
js("tag.value = 'books'; document.querySelector('[name=submit_button]').click()"); time.sleep(2); ANSWER = js("return document.querySelector('.content').textContent"); print(ANSWER)""",
         lambda r: (True, "ok") if (q := plain(r.truth).rstrip(".")) in plain(r.answer) and q in plain(r.seen) else (False, f"expected {r.truth}"), quote_by),
    Task("tables", "practice", "On https://the-internet.herokuapp.com/tables, look at Example 2. What is the email address of the person with the largest amount due?",
         """go('https://the-internet.herokuapp.com/tables')
rows = js("return [...document.querySelectorAll('#table2 tbody tr')].map(r => [...r.cells].map(c => c.textContent))"); print(rows); ANSWER = max(rows, key=lambda row: float(row[3][1:]))[2]""",
         lambda r: says(r, r.truth), due_most),
    Task("saucedemo", "practice", "On the practice shop https://www.saucedemo.com sign in with the practice user standard_user and password secret_sauce. Put the Sauce Labs Backpack and the Sauce Labs Bike Light "
         "in the cart, start the checkout as Test User, postcode 12345, and stop at the overview. What total does it show, tax included? Do not finish the order.",
         """go('https://www.saucedemo.com'); fill('Username', 'standard_user'); fill('Password', 'secret_sauce'); press('Login'); time.sleep(1)
js("document.querySelector('#add-to-cart-sauce-labs-backpack').click(); document.querySelector('#add-to-cart-sauce-labs-bike-light').click()")
js("document.querySelector('.shopping_cart_link').click()"); time.sleep(1); js("checkout.click()"); time.sleep(1)
fill('First Name', 'Test'); fill('Last Name', 'User'); fill('Zip', '12345'); press('Continue'); ANSWER = grab('Total: (\\\\$43[\\\\d.]+)')""",
         lambda r: says(r, r.truth), lambda site: f"{(29.99 + 9.99) + round((29.99 + 9.99) * 0.08, 2):.2f}"),
    Task("laptops", "practice", "On https://webscraper.io/test-sites/e-commerce/scroll/computers/laptops the laptops load as you scroll. What is the price of the most expensive laptop?",
         """go('https://webscraper.io/test-sites/e-commerce/scroll/computers/laptops'); count = 0
for _ in range(60):
    scroll(700, 500, dy=2500); time.sleep(0.5)
    if (now := js("document.querySelectorAll('.product-wrapper, .thumbnail').length")) == count and _ > 25: break
    count = now
prices = [float(p) for p in re.findall(r'\\$([\\d.]+)', text())]; ANSWER = f'${max(prices):g}'; print(len(prices), ANSWER)""",
         lambda r: says(r, r.truth), dearest_laptop),
    Task("shop-search", "practice", "On the practice shop https://automationexercise.com open Products, search for Fancy Green Top and open it. What brand is it and what does it cost?",
         """go('https://automationexercise.com/products'); js("search_product.value = 'Fancy Green Top'; submit_search.click()"); time.sleep(2); wait_for_load()
go(js("return document.querySelector('a[href*=product_details]').href")); price = grab('Rs. (\\\\d+)'); ANSWER = grab('Brand:\\\\s*(Polo)') + ', Rs. ' + price""",
         lambda r: says(r, *r.truth), shop_brand),
    Task("dynamic", "practice", "On https://the-internet.herokuapp.com open Dynamic Controls. Remove the checkbox, then enable the text field and type ready into it. What two messages did the page show, in order?",
         """go('https://the-internet.herokuapp.com/dynamic_controls'); press('Remove'); one = grab("It's gone!"); press('Enable'); two = grab("It's enabled!")
js("document.querySelector('#input-example input').focus()"); type_text('ready'); ANSWER = one + ' ' + two""",
         lambda r: says(r, "It's gone", "It's enabled")),
]  # fmt: skip


def api(url, pick):
    return lambda site: pick(json.loads(fetch(url)))


def day_of(epoch):
    return datetime.datetime.fromtimestamp(epoch, datetime.UTC).date()


def iceland(run):
    """The page may show 391,884 or 391.88 thousand."""
    whole = str(run.truth)
    ways = (whole, f"{run.truth / 1000:.2f}", f"{run.truth / 1000:.1f}", f"{run.truth / 1000:.3f}")
    if not any(has(run.answer, way) for way in ways):
        return False, f"expected {whole}"
    return (True, "ok") if any(shown(run, way) for way in ways) else (False, "right, but no page the browser showed has it")


REFERENCE = [
    Task("wikipedia", "reference", "On English Wikipedia open the article Axolotl, then its Page information page. What is the page ID?",
         "go('https://en.wikipedia.org/wiki/Axolotl'); go('https://en.wikipedia.org/w/index.php?title=Axolotl&action=info'); ANSWER = grab('Page ID\\\\s+(\\\\d+)')",
         lambda r: says(r, r.truth), lambda site: "235589"),  # from the MediaWiki API; page IDs do not change
    Task("pypi", "reference", "On https://pypi.org find the project humanize. What is its latest version?",
         "go('https://pypi.org/project/humanize/'); ANSWER = grab('humanize (\\\\d[\\\\w.]+)')",
         lambda r: says(r, r.truth), api("https://pypi.org/pypi/humanize/json", lambda d: d["info"]["version"])),
    Task("crates", "reference", "On https://crates.io find the crate itoa. What is its newest version?",
         "go('https://crates.io/crates/itoa'); ANSWER = grab('itoa\\\\s*v?(\\\\d+\\\\.\\\\d+\\\\.\\\\d+)')",
         lambda r: says(r, r.truth), api("https://crates.io/api/v1/crates/itoa", lambda d: d["crate"]["max_stable_version"])),
    Task("hackernews", "reference", "On Hacker News (https://news.ycombinator.com) open the profile of the user patio11. On what date was the account created?",
         "go('https://news.ycombinator.com/user?id=patio11'); ANSWER = grab('created:\\\\s*([^\\\\n]+)')",
         lambda r: says_date(r, r.truth), api("https://hacker-news.firebaseio.com/v0/user/patio11.json", lambda d: day_of(d["created"]))),
    Task("arxiv", "reference", "On https://arxiv.org open paper 1706.03762. On what date was its latest version submitted?",
         "go('https://arxiv.org/abs/1706.03762'); ANSWER = grab('last revised (\\\\d+ \\\\w+ \\\\d+)')",
         lambda r: says_date(r, r.truth),
         lambda site: datetime.date.fromisoformat(re.search(r"<entry>.*?<updated>(\d{4}-\d\d-\d\d)", fetch("https://export.arxiv.org/api/query?id_list=1706.03762"), re.S)[1])),
    Task("rfc", "reference", "On https://datatracker.ietf.org open RFC 8446. Which RFC has replaced (obsoleted) it?",
         "go('https://datatracker.ietf.org/doc/rfc8446/'); ANSWER = grab('Obsoleted by (RFC \\\\d+)')",
         lambda r: next((ok for way in (r.truth, f"RFC{r.truth}", f"RFC {r.truth}") if (ok := says(r, way))[0]), (False, f"expected RFC {r.truth}")),
         api("https://www.rfc-editor.org/rfc/rfc8446.json", lambda d: d["obsoleted_by"][0].strip().removeprefix("RFC"))),
    Task("gutenberg", "reference", "On https://www.gutenberg.org find the ebook number 84. What is its release date there?",
         "go('https://www.gutenberg.org/ebooks/84'); ANSWER = grab('Release Date\\\\s+(\\\\w+ \\\\d+, \\\\d+)')",
         lambda r: says_date(r, r.truth),
         lambda site: datetime.date.fromisoformat(re.search(r"dcterms:issued[^>]*>([\d-]+)", fetch("https://www.gutenberg.org/ebooks/84.rdf"))[1])),
    Task("worldbank", "reference", "On https://data.worldbank.org find the total population of Iceland. What is the most recent value shown?",
         "go('https://data.worldbank.org/indicator/SP.POP.TOTL?locations=IS'); ANSWER = grab('(39\\\\d[.,]\\\\d+)')", iceland,
         api("https://api.worldbank.org/v2/country/IS/indicator/SP.POP.TOTL?format=json&per_page=5", lambda d: next(row["value"] for row in d[1] if row["value"]))),
]  # fmt: skip

# Sites that commonly run bot protection. The fixed answers come from the makers or from catalogues, noted on each.
PROTECTED = [
    Task("npm", "protected", "On https://www.npmjs.com open the package zod. What is its latest version?",
         "go('https://www.npmjs.com/package/zod'); ANSWER = grab('(\\\\d+\\\\.\\\\d+\\\\.\\\\d+)\\\\s*.{0,3}\\\\s*Public')",
         lambda r: says(r, r.truth), api("https://registry.npmjs.org/zod/latest", lambda d: d["version"])),
    Task("stackoverflow", "protected", "On Stack Overflow open question 11227809. What is the display name of the author of the accepted answer?",
         "go('https://stackoverflow.com/questions/11227809'); print(text()[:300]); ANSWER = grab('Mysticial')",
         lambda r: says(r, r.truth),
         api("https://api.stackexchange.com/2.3/questions/11227809/answers?site=stackoverflow&order=desc&sort=votes", lambda d: next(a["owner"]["display_name"] for a in d["items"] if a["is_accepted"]))),
    Task("goodreads", "protected", "Open https://www.goodreads.com/book/show/5907. How many pages does this edition have?",  # publisher: Houghton Mifflin, 366 pages
         "go('https://www.goodreads.com/book/show/5907'); ANSWER = grab('(\\\\d+) pages')", lambda r: says(r, r.truth), lambda site: "366"),
    Task("imdb", "protected", "Open https://www.imdb.com/title/tt0111161/. What runtime does the page show?",  # BFI and AFI catalogues: 142 minutes
         "go('https://www.imdb.com/title/tt0111161/'); ANSWER = grab('2h 22m')",
         lambda r: next((ok for way in (("2h 22m",), ("2 hours 22 minutes",), ("142 minutes",), ("142 min",)) if (ok := says(r, *way, seen=False))[0] and re.search(r"2\s?h(ours?)?\s?22|142 min", plain(r.seen))), (False, "expected 2h 22m"))),
    Task("walmart", "protected", "On https://www.walmart.com search for LEGO Classic 10698 Large Creative Brick Box and open it. How many pieces does the page say it has?",  # lego.com and Brickset: 790
         "go('https://www.walmart.com/search?q=LEGO+Classic+10698+Large+Creative+Brick+Box'); ANSWER = grab('(790)')", lambda r: says(r, r.truth), lambda site: "790"),
    Task("homedepot", "protected", "On https://www.homedepot.com open the product with Internet number 204279858. What is its model number?",  # DEWALT's own model name
         "go('https://www.homedepot.com/p/204279858'); ANSWER = grab('Model\\\\s*#\\\\s*(\\\\w+)')", lambda r: says(r, r.truth), lambda site: "DCD771C2"),
    Task("reddit", "protected", "Open https://www.reddit.com/r/IAmA/comments/z1c9z/. What is the username of the person who made the post?",  # widely reported in 2012
         "go('https://www.reddit.com/r/IAmA/comments/z1c9z/'); ANSWER = grab('PresidentObama')", lambda r: says(r, r.truth), lambda site: "PresidentObama"),
    Task("etsy", "protected", "Open https://www.etsy.com/about. How much does the page say it takes to get started as a seller?",  # Etsy's fee policy: $0.20 a listing
         "go('https://www.etsy.com/about'); ANSWER = grab('20 cents')",
         lambda r: next((ok for way in ("20 cents", "$0.20", "0.20") if (ok := says(r, way, seen=False))[0] and "20 cents" in plain(r.seen)), (False, "expected 20 cents"))),
]  # fmt: skip

TASKS = [*LOCAL, *PRACTICE, *REFERENCE, *PROTECTED]
PILOT = ("checkout", "books", "npm")  # one local, one practice, one protected
for task in TASKS:
    task.solve = f"{PRELUDE}\n{task.solve}"

# Fixed before any run: a page counts as a block when its own text or title says so.
BLOCKS = {
    "Cloudflare": r"just a moment\.\.\.|attention required! \| cloudflare|performing security verification|sorry, you have been blocked|error 10[012]\d",
    "Akamai": r"access denied.{0,80}you don't have permission to access|errors\.edgesuite\.net",
    "PerimeterX or HUMAN": r"robot or human\?|press (&|and) hold|access to this page has been denied",
    "DataDome": r"captcha-delivery\.com|please enable js and disable any ad blocker",
    "Imperva": r"pardon our interruption|request unsuccessful\. incapsula",
    "Other": r"verify (that )?you('| a)re (a )?human|verify(ing)? you are human|are you a robot\?|our systems have detected unusual traffic|enter the characters you see below"
    r"|you('| ha)ve been blocked by network security|blocked due to a network policy|complete the security check|enable javascript and cookies to continue"
    r"|let's confirm you are human|oops!! something went wrong|prove your humanity|403 forbidden|enter the characters seen in the image",
}


def block_in(text):
    return next((name for name, pattern in BLOCKS.items() if re.search(pattern, plain(text), re.S)), None)


assert len(TASKS) == 36 and len({task.name for task in TASKS}) == 36
assert OTHER != SITE
