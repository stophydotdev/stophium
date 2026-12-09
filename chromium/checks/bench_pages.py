"""The pages bench_cli.py drives, served from 127.0.0.1. Each has a Name field, a Go button and
an #out paragraph where Go writes "Hello " and the name."""

import http.server
import re
import threading

CONTROLS = """<label>Name <input id=name></label> <button id=go type=button>Go</button>
<p id=out>waiting</p>
<script>go.onclick = () => out.textContent = 'Hello ' + document.querySelector('#name').value
</script>"""

FORM = f"""<!doctype html><title>Form</title><main><h1>Sign up</h1><form>{CONTROLS}
<label>Email <input type=email></label>
<label>Plan <select><option>Free<option>Pro<option>Team</select></label>
<label><input type=checkbox> I agree to the terms</label>
<label>Notes <textarea></textarea></label></form></main>"""

INNER = """<!doctype html><title>Inner</title><h2>Inside the frame</h2>
<a href=#a>First link</a> <a href=#b>Second link</a>
<label>Search <input></label> <button>Search inside</button>"""


def big():
    nav = "".join(f"<li><a href=#s{i}>Section {i}</a></li>" for i in range(80))
    items = "".join(f"<section id=s{i}><h3>Item {i}</h3><p>Item {i} costs {i * 3} dollars"
                    f" <a href=#d{i}>details</a></p><button>Buy item {i}</button></section>"
                    for i in range(150))
    rows = "".join(f"<tr><td>Row {i}</td><td>{i * 7}</td><td>{i % 5}</td><td>ok</td></tr>"
                   for i in range(200))
    return (f"<!doctype html><title>Catalog</title><nav><ul>{nav}</ul></nav>"
            f"<main><h1>Catalog</h1>{CONTROLS}{items}<table>{rows}</table></main>")


def frame(port):
    """A page whose iframe comes from localhost, another site, so it runs in its own process."""
    return (f"<!doctype html><title>Frame</title><main><h1>Embed</h1>{CONTROLS}"
            f"<iframe title=Inner width=600 height=300 "
            f"src='http://localhost:{port}/inner.html'></iframe></main>")


def serve():
    """Starts the server; returns it, each page's URL and its element count."""
    pages = {"/form.html": FORM, "/big.html": big(), "/inner.html": INNER}

    class Pages(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            body = pages.get(self.path.split("?")[0], "").encode()
            self.send_response(200 if body else 404)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Pages)
    pages["/frame.html"] = frame(server.server_port)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    names = ("form", "big", "frame")
    urls = {name: f"http://127.0.0.1:{server.server_port}/{name}.html" for name in names}
    elements = {name: len(re.findall(r"<[a-z]", pages[f"/{name}.html"])) for name in names}
    return server, urls, elements
