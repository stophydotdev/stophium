#!/usr/bin/env python3
"""Font surface checks for box.sh --then, run from ~/w/src:

  python3 chromium/checks/fonts_check.py

Loads a page in headless out/dev/chrome without a record, then with a Windows,
a macOS and a Linux record, and probes about 150 Windows, macOS and Linux
families four ways: canvas measureText and DOM span width probing against the
monospace, sans-serif and serif bases, @font-face local(), and
queryLocalFonts(); document.fonts.check() too, though Chrome 158 answers true
for any family that has no @font-face. A dedicated worker repeats the canvas
probe on an OffscreenCanvas. It also reports which present families the
generic families and system-ui render as, and what the CSS system fonts
(font: menu and the like) resolve to. The Linux record lists what the
record-less run found, so the two runs must agree. Prints one JSON line per
run, and the time Chrome took to load the page with a fresh and a cached
fontconfig config.
"""

import http.server
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time

WINDOWS = [
    "Arial", "Arial Black", "Arial Narrow", "Bahnschrift", "Calibri",
    "Calibri Light", "Cambria", "Cambria Math", "Candara", "Comic Sans MS",
    "Consolas", "Constantia", "Corbel", "Courier New", "Ebrima",
    "Franklin Gothic Medium", "Gabriola", "Gadugi", "Georgia", "Impact",
    "Ink Free", "Javanese Text", "Leelawadee UI", "Lucida Console",
    "Lucida Sans Unicode", "Malgun Gothic", "Marlett", "Microsoft Himalaya",
    "Microsoft JhengHei", "Microsoft New Tai Lue", "Microsoft PhagsPa",
    "Microsoft Sans Serif", "Microsoft Tai Le", "Microsoft YaHei",
    "Microsoft Yi Baiti", "MingLiU-ExtB", "Mongolian Baiti", "MS Gothic",
    "MS PGothic", "MV Boli", "Myanmar Text", "Nirmala UI", "Palatino Linotype",
    "Segoe MDL2 Assets", "Segoe Print", "Segoe Script", "Segoe UI",
    "Segoe UI Emoji", "Segoe UI Historic", "Segoe UI Symbol", "SimSun",
    "Sitka Text", "Sylfaen", "Symbol", "Tahoma", "Times New Roman",
    "Trebuchet MS", "Verdana", "Webdings", "Wingdings", "Yu Gothic",
]
MACOS = [
    "American Typewriter", "Andale Mono", "Apple Chancery", "Apple Color Emoji",
    "Apple SD Gothic Neo", "Arial Hebrew", "Avenir", "Avenir Next",
    "Baskerville", "Big Caslon", "Bradley Hand", "Chalkboard", "Chalkboard SE",
    "Charter", "Cochin", "Copperplate", "Courier", "Didot", "Futura", "Geneva",
    "Gill Sans", "Helvetica", "Helvetica Neue", "Herculanum", "Hiragino Sans",
    "Hoefler Text", "Lucida Grande", "Marker Felt", "Menlo", "Monaco",
    "Noteworthy", "Optima", "Palatino", "Papyrus", "PingFang SC", "Rockwell",
    "Skia", "Snell Roundhand", "STIX Two Math", "Times", "Trattatello",
    "Zapfino",
]
LINUX = [
    "Arimo", "Bitstream Vera Sans", "C059", "Caladea", "Cantarell", "Carlito",
    "Cascadia Code", "Cascadia Mono", "Comic Neue", "Cousine", "DejaVu Sans",
    "DejaVu Sans Mono", "DejaVu Serif", "Droid Sans", "Droid Sans Fallback",
    "Droid Sans Mono", "FreeMono", "FreeSans", "FreeSerif", "Hack",
    "Inconsolata", "Lato", "Liberation Mono", "Liberation Sans",
    "Liberation Serif", "Nimbus Mono PS", "Nimbus Roman", "Nimbus Sans",
    "Noto Color Emoji", "Noto Mono", "Noto Sans", "Noto Sans CJK SC",
    "Noto Serif", "Open Sans", "P052", "Roboto", "Selawik", "Source Code Pro",
    "Tinos", "Ubuntu", "Ubuntu Mono", "URW Bookman", "URW Gothic", "Z003",
]
FAMILIES = WINDOWS + MACOS + LINUX + ["Stophium Missing Font", ".fallback"]

# Hand-made records: the fonts a Windows 11 and a macOS 14 desktop ship (each
# OS's default font list), plus Helvetica, Times and Courier on Windows, which
# Chrome there renders as Arial, Times New Roman and Courier New.
RECORDS = {
    "windows": {
        "id": "test-fonts-windows",
        "capturedFrom": "hand-made for chromium/checks/fonts_check.py",
        "platform": {"os": "windows", "platformVersion": "15.0.0",
                     "architecture": "x86", "bitness": "64"},
        "fonts": [f for f in WINDOWS if f not in ("Segoe MDL2 Assets",)]
                 + ["Helvetica", "Times", "Courier"],
    },
    "macos": {
        "id": "test-fonts-macos",
        "capturedFrom": "hand-made for chromium/checks/fonts_check.py",
        "platform": {"os": "macos", "platformVersion": "14.5.0",
                     "architecture": "arm", "bitness": "64"},
        "fonts": MACOS + ["Arial", "Arial Black", "Arial Narrow", "Comic Sans MS",
                          "Courier New", "Georgia", "Impact", "Tahoma",
                          "Times New Roman", "Trebuchet MS", "Verdana",
                          "Webdings", "Wingdings"],
    },
}

# What the page sees for a family Blink also tries under another name:
# third_party/blink/renderer/platform/fonts/alternate_font_family.h.
ALTERNATES = {"courier": "Courier New", "courier new": "Courier",
              "times": "Times New Roman", "times new roman": "Times",
              "arial": "Helvetica", "helvetica": "Arial"}

PAGE = """<!doctype html><meta charset=utf-8><body><script>
const TEXT = 'mmmmmmmmmmlli';
const SIG = [TEXT, 'Hamburgefonstiv 0123456789', 'WAVE fi ffl @#&%'];
const BASES = ['monospace', 'sans-serif', 'serif'];
// No probed family holds a quote or a backslash.
const q = (f) => '"' + f + '"';
const WORKER = `onmessage = (e) => {
  const ctx = new OffscreenCanvas(10, 10).getContext('2d');
  const w = (font) => { ctx.font = '72px ' + font; return ctx.measureText('${TEXT}').width; };
  const BASES = ${JSON.stringify(BASES)};
  const bases = BASES.map(w);
  postMessage(e.data.filter((f) => BASES.some((b, i) => w('"' + f + '", ' + b) !== bases[i])));
};`;
window.probe = async (families) => {
  const ctx = document.createElement('canvas').getContext('2d');
  const width = (font, text = TEXT) => { ctx.font = '72px ' + font; return ctx.measureText(text).width; };
  const baseWidths = BASES.map((b) => width(b));
  const canvas = families.filter((f) => BASES.some((b, i) => width(q(f) + ', ' + b) !== baseWidths[i]));
  const span = document.createElement('span');
  span.textContent = TEXT;
  span.style.cssText = 'position:absolute;white-space:nowrap;font-size:72px';
  document.body.append(span);
  const domWidth = (font) => { span.style.fontFamily = font; return span.getBoundingClientRect().width; };
  const domBases = BASES.map(domWidth);
  const css = families.filter((f) => BASES.some((b, i) => domWidth(q(f) + ', ' + b) !== domBases[i]));
  const local = [];
  for (const f of families) {
    try { await new FontFace('probe', 'local(' + q(f) + ')').load(); local.push(f); } catch {}
  }
  const check = families.filter((f) => document.fonts.check('12px ' + q(f)));
  let lfa = null, lfaError = null;
  try {
    lfa = [...new Set((await queryLocalFonts()).map((font) => font.family))].sort();
  } catch (e) { lfaError = String(e); }
  const sig = (font) => SIG.map((t) => width(font, t)).join(',');
  const sigs = Object.fromEntries(canvas.map((f) => [f, sig(q(f))]));
  const defaults = {};
  for (const g of ['serif', 'sans-serif', 'monospace', 'system-ui', 'cursive', 'fantasy']) {
    const s = sig(g);
    defaults[g] = canvas.filter((f) => sigs[f] === s);
  }
  const systemFonts = {};
  for (const k of ['caption', 'icon', 'menu', 'message-box', 'small-caption', 'status-bar']) {
    span.style.font = k;
    const style = getComputedStyle(span);
    systemFonts[k] = style.fontFamily + ' ' + style.fontSize;
  }
  const worker = await new Promise((resolve) => {
    const w = new Worker(URL.createObjectURL(new Blob([WORKER])));
    w.onmessage = (e) => resolve(e.data);
    w.postMessage(families);
  });
  return {canvas, css, local, check, lfa, lfaError, defaults, systemFonts, worker};
};
</script>"""


class Page:
    """Headless Chrome on `url`, attached over --remote-debugging-pipe."""

    def __init__(self, chrome, url, flags, env):
        self.profile = tempfile.mkdtemp(prefix='fonts-check-')
        to_chrome, self.out = os.pipe()
        self.inp, from_chrome = os.pipe()

        def fds():
            os.dup2(to_chrome, 100)
            os.dup2(from_chrome, 101)
            os.dup2(100, 3)
            os.dup2(101, 4)
            os.set_inheritable(3, True)
            os.set_inheritable(4, True)

        started = time.monotonic()
        self.log = open(os.path.join(self.profile, 'stderr'), 'w+b')
        self.proc = subprocess.Popen(
            [chrome, '--headless', '--no-sandbox', '--remote-debugging-pipe',
             '--no-first-run', f'--user-data-dir={self.profile}', *flags, url],
            env=env, preexec_fn=fds, close_fds=False, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=self.log)
        os.close(to_chrome)
        os.close(from_chrome)
        self.next_id = 0
        self.replies = {}
        self.ready = threading.Condition()
        threading.Thread(target=self.read, daemon=True).start()
        deadline = time.monotonic() + 60
        while True:
            if self.proc.poll() is not None:
                self.log.seek(0)
                raise RuntimeError('chrome exited: ' + self.log.read().decode()[-600:])
            pages = [t for t in self.call('Target.getTargets')['targetInfos']
                     if t['type'] == 'page' and t['url'].startswith(url)]
            if pages:
                break
            if time.monotonic() > deadline:
                raise RuntimeError('no page target')
            time.sleep(0.05)
        self.session = self.call('Target.attachToTarget',
                                 {'targetId': pages[0]['targetId'], 'flatten': True})['sessionId']
        while not self.eval("document.readyState === 'complete' && !!window.probe"):
            if time.monotonic() > deadline:
                raise RuntimeError('page did not load')
            time.sleep(0.05)
        self.ready_ms = round((time.monotonic() - started) * 1000)

    def read(self):
        buf = b''
        while True:
            chunk = os.read(self.inp, 1 << 16)
            if not chunk:
                return
            buf += chunk
            *msgs, buf = buf.split(b'\0')
            for raw in msgs:
                msg = json.loads(raw)
                if 'id' in msg:
                    with self.ready:
                        self.replies[msg['id']] = msg
                        self.ready.notify_all()

    def call(self, method, params=None, session=None, timeout=60):
        self.next_id += 1
        ident = self.next_id
        msg = {'id': ident, 'method': method, 'params': params or {}}
        if session:
            msg['sessionId'] = session
        os.write(self.out, json.dumps(msg).encode() + b'\0')
        with self.ready:
            if not self.ready.wait_for(lambda: ident in self.replies, timeout):
                raise RuntimeError(f'{method} timed out')
            reply = self.replies.pop(ident)
        if 'error' in reply:
            raise RuntimeError(f"{method}: {reply['error']}")
        return reply['result']

    def eval(self, expression, gesture=False):
        result = self.call('Runtime.evaluate', {
            'expression': expression, 'returnByValue': True, 'awaitPromise': True,
            'userGesture': gesture}, self.session)
        if 'exceptionDetails' in result:
            raise RuntimeError(json.dumps(result['exceptionDetails'])[:600])
        return result['result'].get('value')

    def close(self):
        self.proc.terminate()
        try:
            self.proc.wait(5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        os.close(self.out)
        self.log.close()
        shutil.rmtree(self.profile, ignore_errors=True)


def serve():
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            body = PAGE.encode()
            self.send_response(200)
            self.send_header('content-type', 'text/html')
            self.send_header('content-length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def probe(chrome, origin, flags, env):
    page = Page(chrome, origin + '/', flags, env)
    try:
        page.call('Browser.grantPermissions', {'origin': origin, 'permissions': ['localFonts']})
        result = page.eval(f'probe({json.dumps(FAMILIES)})', gesture=True)
        result['ready_ms'] = page.ready_ms
        return result
    finally:
        page.close()


def expected(fonts):
    listed = {f.lower() for f in fonts}
    present = set(fonts)
    for f in fonts:
        alternate = ALTERNATES.get(f.lower())
        if alternate and alternate.lower() not in listed:
            present.add(alternate)
    return present


def shown(name, fonts):
    """The families that get fonts of their own (chromium/src/fonts/config.cc)."""
    if name == 'macos':
        return set(fonts)
    listed = {f.lower() for f in fonts}
    return {f for f in fonts if f.lower() not in ('times', 'helvetica', 'courier')
            or ALTERNATES[f.lower()].lower() not in listed}


def verdict(name, record_fonts, result):
    probed = set(FAMILIES)
    want = expected(record_fonts) & probed
    exact = shown(name, record_fonts) & probed
    out = {'run': name, 'ready_ms': result['ready_ms']}
    for surface in ('canvas', 'css', 'worker'):
        got = set(result[surface])
        out[surface] = {'ok': got == want, 'present': len(got),
                        'extra': sorted(got - want), 'missing': sorted(want - got)}
    got = set(result['local'])
    out['local'] = {'ok': got == exact, 'present': len(got),
                    'extra': sorted(got - exact), 'missing': sorted(exact - got)}
    lfa = set(result['lfa'] or [])
    families = shown(name, record_fonts)
    out['queryLocalFonts'] = {'ok': lfa == families, 'families': len(lfa),
                              'extra': sorted(lfa - families),
                              'missing': sorted(families - lfa),
                              'error': result['lfaError']}
    out['fonts.check'] = {'true': len(result['check']), 'of': len(FAMILIES)}
    out['defaults'] = result['defaults']
    out['systemFonts'] = result['systemFonts']
    return out


def main():
    chrome = os.path.abspath('out/dev/chrome')
    server = serve()
    origin = f'http://127.0.0.1:{server.server_address[1]}'
    work = tempfile.mkdtemp(prefix='fonts-check-')
    env = dict(os.environ, TMPDIR=work)
    try:
        stock = probe(chrome, origin, [], env)
        print(json.dumps({'run': 'stock', 'ready_ms': stock['ready_ms'],
                          'canvas': sorted(stock['canvas']),
                          'css_matches_canvas': stock['css'] == stock['canvas'],
                          'worker_matches_canvas': stock['worker'] == stock['canvas'],
                          'local': sorted(stock['local']),
                          'queryLocalFonts': len(stock['lfa'] or []),
                          'lfaError': stock['lfaError'],
                          'fonts.check': len(stock['check']),
                          'defaults': stock['defaults'],
                          'systemFonts': stock['systemFonts']}))
        records = dict(RECORDS)
        records['linux'] = {
            "id": "test-fonts-linux",
            "capturedFrom": "the record-less run of chromium/checks/fonts_check.py",
            "platform": {"os": "linux", "platformVersion": "",
                         "architecture": "x86", "bitness": "64"},
            "fonts": [f for f in stock['canvas'] if f != "Stophium Missing Font"],
        }
        for name, record in records.items():
            path = os.path.join(work, name + '.json')
            with open(path, 'w') as f:
                json.dump(record, f)
            flags = [f'--stophium-persona={path}']
            result = probe(chrome, origin, flags, env)
            out = verdict(name, record['fonts'], result)
            out['cached_ready_ms'] = probe(chrome, origin, flags, env)['ready_ms']
            if name == 'linux':
                out['defaults_match_stock'] = result['defaults'] == stock['defaults']
            print(json.dumps(out))
    finally:
        server.shutdown()
        shutil.rmtree(work, ignore_errors=True)


if __name__ == '__main__':
    sys.exit(main())
