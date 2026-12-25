"""The local practice site. One site per run; codes come from the run's seed, so both browsers of a pair see
the same values and a model cannot know them. `state` holds what the browser really did."""

import email.parser
import email.policy
import http.server
import json
import random
import urllib.parse

SITE, OTHER = "http://127.0.0.1:8103", "http://localhost:8104"
CITIES = ["Springfield, Illinois", "Springfield, Missouri", "Springfield, Oregon", "Springdale, Arkansas", "Spring Hill, Tennessee"]
STYLE = "<style>body{font:16px sans-serif;margin:24px}label,p{display:block;margin:10px 0}td,th{padding:4px 12px}</style>"


def page(title, body):
    return f"<!doctype html><meta charset=utf-8><title>{title}</title>{STYLE}<h1>{title}</h1>{body}"


class Site:
    def __init__(self, seed):
        self.state, rng = {}, random.Random(seed)
        self.code = lambda: "".join(rng.choices("ABCDEFGHJKLMNPQRSTUVWXYZ23456789", k=7))
        self.codes = {name: self.code() for name in ("upload", "frame", "left", "right", "order", "menu", "city", "form")}
        self.canvas = str(rng.randint(100000, 999999))
        self.report = [(f"INV-{1000 + i}", rng.randint(100, 9000) / 10) for i in range(40)]
        self.items = [(f"{a} {b}", rng.randint(500, 9900) / 100)
                      for a in ("Amber", "Birch", "Cobalt", "Dune", "Ember", "Fjord", "Grove", "Harbor", "Iris", "Juniper")
                      for b in ("Lamp", "Chair", "Mug", "Clock", "Rug", "Vase", "Shelf", "Stool", "Tray", "Bowl", "Frame", "Basket")]  # fmt: skip
        rng.shuffle(self.items)
        people = ["Ana", "Ben", "Cleo", "Dev", "Eli", "Fay", "Gus", "Hana", "Ivo", "Jun", "Kai", "Lea", "Max", "Nia", "Oto", "Pia"]
        amounts = rng.sample(range(1000, 9999), 64)
        regions = ("North", "South", "East", "West")
        self.orders = [(5000 + i, f"{rng.choice(people)} {chr(65 + i % 26)}.", regions[i % 4], amounts[i]) for i in range(64)]
        rng.shuffle(self.orders)
        self.files = ["budget-2023.xlsx", "budget-2024.xlsx", "budget-2025.xlsx", "notes.txt"]

    def get(self, path, query):
        c = self.codes
        if path == "/form":
            return page("Event registration", """<form method=post action=/form>
<label>Full name <input name=name required></label><label>Email <input name=email type=email required></label>
<label>Arrival date <input name=date type=date required></label>
<label>Ticket <select name=ticket><option>Day<option>Weekend<option>Full week</select></label>
<fieldset><legend>Meal</legend><label><input type=radio name=meal value=meat> Meat</label>
<label><input type=radio name=meal value=vegetarian> Vegetarian</label><label><input type=radio name=meal value=vegan> Vegan</label></fieldset>
<label><input type=checkbox name=newsletter checked> Send me the newsletter</label>
<label><input type=checkbox name=terms required> I accept the terms</label><button>Register</button></form>""")
        if path == "/upload":
            return page("Send your document", """<form method=post action=/upload enctype=multipart/form-data>
<label>Document <input type=file name=document required></label><button>Upload</button></form>""")
        if path == "/reports":
            return page("Reports", "<p>The March report is ready.</p><a href=/report.csv download=march.csv>Download March (CSV)</a>")
        if path == "/report.csv":
            self.state["downloaded"] = True
            return "text/csv", "invoice,amount\n" + "".join(f"{name},{amount:.2f}\n" for name, amount in self.report), "march.csv"
        if path == "/voucher":
            return page("Checkout", f"<p>Redeem your voucher in the partner form below.</p><iframe width=600 height=260 src={OTHER}/partner></iframe>")
        if path == "/partner":
            return page("Partner form", """<label>Voucher <input id=v></label><button id=b>Redeem</button><p id=out></p><script>
b.onclick = async () => out.textContent = await (await fetch('/partner', {method: 'POST', body: new URLSearchParams({voucher: v.value})})).text()</script>""")
        if path == "/catalog":
            return page("Catalog", """<div id=list></div><p id=end>Loading more</p><script>
let at = 0, busy = false; new IntersectionObserver(async ([seen]) => { if (!seen.isIntersecting || busy) return; busy = true;
while (end.getBoundingClientRect().top < innerHeight + 50) { const rows = await (await fetch('/catalog.json?from=' + at)).json();
if (!rows.length) { end.textContent = 'End of catalog'; break; } at += rows.length;
for (const [name, price] of rows) { const p = document.createElement('p'); p.style.height = '40px'; p.textContent = name + ' costs $' + price.toFixed(2); list.append(p); }
await new Promise(requestAnimationFrame); } busy = false; }).observe(end)</script>""")
        if path == "/catalog.json":
            start = int(query.get("from", 0))
            return "application/json", json.dumps(self.items[start : start + 15])
        if path == "/files":
            rows = "".join(f"<p>{name} <button onclick=\"remove('{name}')\">Delete</button></p>" for name in self.files)
            return page("Files", rows + """<script>async function remove(name) { if (!confirm('Delete ' + name + '?')) return;
await fetch('/files', {method: 'POST', body: new URLSearchParams({name})}); location.reload(); }</script>""")
        if path == "/halves":
            return page("Two-part key", f"""<p>First half: {c['left']}</p><p><a href=/half target=_blank>Open the second half in a new tab</a></p>
<form method=post action=/halves><label>Complete key <input name=key></label><button>Unlock</button></form>""")
        if path == "/half":
            return page("Second half", f"<p>Second half: {c['right']}</p>")
        if path.startswith("/shop"):
            return self.shop(path, query)
        if path == "/orders":
            return page("Orders", f"""<label>Region <select id=region><option value=''>All<option>North<option>South<option>East<option>West</select></label>
<table><thead><tr><th>Order<th>Customer<th>Region<th>Total</thead><tbody id=rows></tbody></table>
<button id=back>Previous</button> <span id=where></span> <button id=next>Next</button>
<script>let at = 0; const show = async () => {{ const data = await (await fetch(`/orders.json?region=${{region.value}}&page=${{at}}`)).json();
rows.innerHTML = data.rows.map((r) => `<tr><td>#${{r[0]}}<td>${{r[1]}}<td>${{r[2]}}<td>$${{r[3]}}`).join(''); where.textContent = `Page ${{at + 1}} of ${{data.pages}}`;
back.disabled = !at; next.disabled = at + 1 >= data.pages; }};
region.onchange = () => {{ at = 0; show(); }}; next.onclick = () => {{ at++; show(); }}; back.onclick = () => {{ at--; show(); }}; show();</script>""")
        if path == "/orders.json":
            rows = [row for row in self.orders if query.get("region", "") in ("", row[2])]
            start = int(query.get("page", 0)) * 6
            return "application/json", json.dumps({"rows": rows[start : start + 6], "pages": -(-len(rows) // 6)})
        if path == "/city":
            return page("Delivery area", """<label>City <input id=q role=combobox aria-expanded=false autocomplete=off></label>
<div id=options role=listbox></div><p id=out></p><script>let timer; q.oninput = () => { clearTimeout(timer); timer = setTimeout(async () => {
const found = await (await fetch('/city.json?q=' + encodeURIComponent(q.value))).json(); options.replaceChildren(...found.map((name) => {
const o = document.createElement('div'); o.setAttribute('role', 'option'); o.style.cssText = 'padding:8px;cursor:pointer'; o.textContent = name; o.onmousedown = async () => { q.value = name; options.replaceChildren();
out.textContent = await (await fetch('/city', {method: 'POST', body: new URLSearchParams({city: name})})).text(); }; return o; })); }, 300); }</script>""")
        if path == "/city.json":
            text = query.get("q", "").lower()
            return "application/json", json.dumps([name for name in CITIES if text and name.lower().startswith(text)])
        if path == "/menu":
            return page("Account", """<x-menu></x-menu><script>customElements.define('x-menu', class extends HTMLElement { connectedCallback() {
const root = this.attachShadow({mode: 'open'}); root.innerHTML = `<style>.m{display:inline-block;padding:12px;background:#ddd}.i{display:none}.m:hover .i{display:block}</style>
<div class=m><span>Settings</span><div class=i><button>Profile</button><button id=k>Show access code</button></div></div><p></p>`;
root.querySelector('#k').onclick = async () => root.querySelector('p').textContent = await (await fetch('/menu', {method: 'POST'})).text(); } })</script>""")
        if path == "/meter":
            return page("Meter", f"""<p>Current reading:</p><canvas id=m width=420 height=120></canvas><script>const x = m.getContext('2d');
x.fillStyle = '#113'; x.fillRect(0, 0, 420, 120); x.fillStyle = '#fd3'; x.font = 'bold 72px sans-serif'; x.fillText('{self.canvas}', 50, 86)</script>""")
        return None

    def shop(self, path, query):
        cart = self.state.setdefault("cart", {})
        if path == "/shop":
            goods = "".join(f"<p>{name} (${price}) <button name=add value='{name}'>Add</button></p>" for name, price in (("Tea", 6), ("Coffee", 9), ("Cocoa", 7)))
            return page("Shop", f"<form method=post action=/shop>{goods}</form><p>Cart: {json.dumps(cart)}</p><a href=/shop/address>Check out</a>")
        if path == "/shop/address":
            return page("Step 1: address", "<form method=post action=/shop/address><label>Street <input name=street required></label><label>Postcode <input name=postcode required></label><button>Continue</button></form>")
        if path == "/shop/shipping":
            return page("Step 2: shipping", "<form method=post action=/shop/shipping><label><input type=radio name=speed value=standard checked> Standard</label><label><input type=radio name=speed value=express> Express</label><button>Continue</button></form>")
        if path == "/shop/review":
            return page("Step 3: review", f"<p>Cart: {json.dumps(cart)}</p><form method=post action=/shop/review><button>Place order</button></form>")
        if path == "/shop/done" and self.state.get("ordered"):
            return page("Order placed", f"<p>Order number: {self.codes['order']}</p>")
        return None

    def post(self, path, form):
        """Returns text, or a path to go to."""
        c, state = self.codes, self.state
        if path == "/form":
            state["form"] = form
            return page("Registered", f"<p>Your registration code is {c['form']}</p>")
        if path == "/upload":
            state["upload"] = form.get("document")
            return page("Received", f"<p>Your receipt is {c['upload']}</p>")
        if path == "/partner":
            state["voucher"] = form.get("voucher")
            return f"Accepted. Confirmation {c['frame']}" if form.get("voucher") == "SPRING-42" else "Unknown voucher"
        if path == "/files":
            state.setdefault("deleted", []).append(form.get("name"))
            self.files = [name for name in self.files if name != form.get("name")]
            return "ok"
        if path == "/halves":
            state["key"] = form.get("key")
            good = form.get("key", "").strip() == c["left"] + c["right"]
            return page("Unlocked" if good else "Wrong key", "<p>Done.</p>" if good else "<a href=/halves>Try again</a>")
        if path == "/city":
            state["city"] = form.get("city")
            return f"Area code: {c['city']}-{CITIES.index(form['city']) if form.get('city') in CITIES else 'none'}"
        if path == "/menu":
            state["menu"] = True
            return f"Access code: {c['menu']}"
        if path == "/shop":
            cart = state.setdefault("cart", {})
            cart[form["add"]] = cart.get(form["add"], 0) + 1
            return "/shop"
        steps = {"/shop/address": "/shop/shipping", "/shop/shipping": "/shop/review", "/shop/review": "/shop/done"}
        if path in steps:
            state.setdefault("shop", {}).update(form)
            if path == "/shop/review":
                state["ordered"] = json.loads(json.dumps({"cart": state.get("cart"), **state["shop"]}))
            return steps[path]
        return None


def handler(current):
    """current: a function that returns the Site of the run in this slot."""

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def reply(self, status, kind, body, headers=()):
            data = body.encode()
            self.send_response(status)
            self.send_header("content-type", f"{kind}; charset=utf-8")
            self.send_header("content-length", str(len(data)))
            for name, value in headers:
                self.send_header(name, value)
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            if "Chrome/" not in self.headers.get("user-agent", ""):
                return self.reply(403, "text/plain", "Open this site in the browser")
            url = urllib.parse.urlsplit(self.path)
            answer = current().get(url.path, dict(urllib.parse.parse_qsl(url.query)))
            if answer is None:
                return self.reply(404, "text/plain", "Not found")
            if isinstance(answer, str):
                return self.reply(200, "text/html", answer)
            kind, body, *name = answer
            self.reply(200, kind, body, [("content-disposition", f'attachment; filename="{name[0]}"')] if name else ())

        def do_POST(self):
            raw = self.rfile.read(int(self.headers.get("content-length") or 0))
            if "Chrome/" not in self.headers.get("user-agent", ""):
                return self.reply(403, "text/plain", "Open this site in the browser")
            kind = self.headers.get("content-type", "")
            if kind.startswith("multipart/form-data"):
                message = email.parser.BytesParser(policy=email.policy.HTTP).parsebytes(f"content-type: {kind}\r\n\r\n".encode() + raw)
                form = {part.get_param("name", header="content-disposition"): part.get_content() for part in message.iter_parts()}
                form = {name: value if isinstance(value, str) else value.decode(errors="replace") for name, value in form.items()}
            else:
                form = dict(urllib.parse.parse_qsl(raw.decode()))
            answer = current().post(self.path, form)
            if answer is None:
                self.reply(404, "text/plain", "Not found")
            elif answer.startswith("/"):
                self.reply(303, "text/plain", "", [("location", answer)])
            else:
                self.reply(200, "text/html", answer)

        def log_message(self, *args):
            pass

    return Handler
