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

import json
import os
import shutil
import sys
import tempfile

from harness import Page, serve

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


def probe(chrome, origin, flags, env):
    command = [chrome, '--headless', '--no-sandbox', '--no-first-run', *flags]
    page = Page(command, origin + '/', 'window.probe', env)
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
    server = serve({'/': PAGE})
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
