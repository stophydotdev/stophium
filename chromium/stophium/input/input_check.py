#!/usr/bin/env python3
import http.server
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time

PAGE = br"""<!doctype html><meta charset=utf-8><title>input</title>
<style>html,body{margin:0;height:100%;font:16px sans-serif}
#t{position:absolute;left:200px;top:200px;width:300px;height:40px}
#b{position:absolute;left:600px;top:300px;width:200px;height:120px;background:#ddd}
#pad{height:3000px}</style>
<input id=t><div id=b>target</div><div id=pad></div>
<script>
const log = [];
window.__log = log;
window.__hoverAtLoad = document.querySelectorAll(':hover').length;
const P = ['type', 'isTrusted', 'timeStamp', 'clientX', 'clientY', 'screenX', 'screenY', 'pageX',
  'pageY', 'offsetX', 'offsetY', 'movementX', 'movementY', 'button', 'buttons', 'detail', 'which',
  'pressure', 'width', 'height', 'tiltX', 'tiltY', 'twist', 'tangentialPressure', 'altitudeAngle',
  'azimuthAngle', 'pointerType', 'pointerId', 'isPrimary', 'persistentDeviceId', 'key', 'code',
  'keyCode', 'charCode', 'location', 'repeat', 'isComposing', 'ctrlKey', 'shiftKey', 'altKey',
  'metaKey', 'inputType', 'data', 'deltaX', 'deltaY', 'deltaZ', 'deltaMode', 'wheelDelta',
  'wheelDeltaX', 'wheelDeltaY', 'cancelable', 'composed'];
function rec(e) {
  const o = {};
  for (const k of P) if (k in e && typeof e[k] !== 'function') o[k] = e[k];
  o.now = performance.now();
  const sc = e.sourceCapabilities;
  o.sc = sc === undefined ? 'none' : sc === null ? null : sc.firesTouchEvents;
  if (e.getCoalescedEvents) o.coalesced = e.getCoalescedEvents().length;
  if (e.getPredictedEvents) o.predicted = e.getPredictedEvents().length;
  if (e.getModifierState) o.numLock = e.getModifierState('NumLock');
  const u = navigator.userActivation;
  o.ua = [u.hasBeenActive, u.isActive];
  o.focus = document.hasFocus();
  o.scrollY = scrollY;
  o.target = e.target.id || e.target.nodeName || 'window';
  log.push(o);
}
for (const t of ['pointerover', 'pointerenter', 'pointerdown', 'pointermove', 'pointerrawupdate',
  'pointerup', 'pointerout', 'pointerleave', 'pointercancel', 'gotpointercapture',
  'lostpointercapture', 'mouseover', 'mouseenter', 'mousemove', 'mousedown', 'mouseup', 'click',
  'dblclick', 'auxclick', 'contextmenu', 'wheel', 'keydown', 'keypress', 'keyup', 'beforeinput',
  'input', 'compositionstart', 'compositionupdate', 'compositionend', 'focus', 'blur', 'scroll'])
  window.addEventListener(t, rec, {capture: true, passive: true});
// An element-level listener that may cancel makes Chrome send wheel events blocking.
document.getElementById('b').addEventListener('wheel', () => {}, {passive: false});
</script>"""

WINDOW = ['--window-position=0,0', '--window-size=1280,900']
PARK = (1900, 1070)
NOW = time.monotonic


class Page:

    def __init__(self, chrome, display, url, *flags):
        self.profile = tempfile.mkdtemp(prefix='input-check-')
        to_chrome, self.out = os.pipe()
        self.inp, from_chrome = os.pipe()

        def fds():
            os.dup2(to_chrome, 100)
            os.dup2(from_chrome, 101)
            os.dup2(100, 3)
            os.dup2(101, 4)
            os.set_inheritable(3, True)
            os.set_inheritable(4, True)

        self.proc = subprocess.Popen(
            [chrome, '--remote-debugging-pipe', '--no-sandbox', '--no-first-run',
             '--no-default-browser-check', '--password-store=basic',
             f'--user-data-dir={self.profile}', *WINDOW, *flags, url],
            env=dict(os.environ, DISPLAY=display), preexec_fn=fds, close_fds=False,
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        os.close(to_chrome)
        os.close(from_chrome)
        self.next_id = 0
        self.replies = {}
        self.ready = threading.Condition()
        threading.Thread(target=self.read, daemon=True).start()
        deadline = NOW() + 20
        while True:
            pages = [t for t in self.call('Target.getTargets')['targetInfos']
                     if t['type'] == 'page' and t['url'].startswith(url)]
            if pages:
                break
            if NOW() > deadline:
                raise RuntimeError('no page target')
            time.sleep(0.1)
        self.session = self.call('Target.attachToTarget',
                                 {'targetId': pages[0]['targetId'], 'flatten': True})['sessionId']
        while not self.eval("document.readyState === 'complete' && !!window.__log"):
            if NOW() > deadline:
                raise RuntimeError('page did not load')
            time.sleep(0.1)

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

    def call(self, method, params=None, session=None):
        self.next_id += 1
        ident = self.next_id
        msg = {'id': ident, 'method': method, 'params': params or {}}
        if session:
            msg['sessionId'] = session
        os.write(self.out, json.dumps(msg).encode() + b'\0')
        with self.ready:
            if not self.ready.wait_for(lambda: ident in self.replies, 15):
                raise RuntimeError(f'{method} timed out')
            reply = self.replies.pop(ident)
        if 'error' in reply:
            raise RuntimeError(f"{method}: {reply['error']}")
        return reply['result']

    def send(self, method, params=None):
        return self.call(method, params, self.session)

    def eval(self, expression):
        return self.send('Runtime.evaluate', {'expression': expression,
                                              'returnByValue': True})['result'].get('value')

    def close(self):
        self.proc.terminate()
        try:
            self.proc.wait(5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        os.close(self.out)
        shutil.rmtree(self.profile, ignore_errors=True)


def xdo(display, *args):
    subprocess.run(['xdotool', *map(str, args)], env=dict(os.environ, DISPLAY=display),
                   check=True)


class Real:
    keysyms = {'a': 'a', 'A': 'a', '.': 'period', '1': '1', ' ': 'space',
               'Backspace': 'BackSpace', 'Enter': 'Return'}

    def __init__(self, display, offset):
        self.display, self.offset = display, offset

    def move(self, x, y, buttons=0):
        xdo(self.display, 'mousemove', round(x) + self.offset[0], round(y) + self.offset[1])

    def press(self, x, y, style):
        xdo(self.display, 'mousedown', 1)

    def release(self, x, y, style):
        xdo(self.display, 'mouseup', 1)

    def wheel(self, x, y):
        xdo(self.display, 'click', 5)

    def key(self, name, hold):
        if name == 'A':
            xdo(self.display, 'keydown', 'shift')
            time.sleep(0.03)
        xdo(self.display, 'keydown', self.keysyms[name])
        time.sleep(hold)
        xdo(self.display, 'keyup', self.keysyms[name])
        if name == 'A':
            time.sleep(0.03)
            xdo(self.display, 'keyup', 'shift')

    def insert(self, text):
        xdo(self.display, 'type', text)


def rust_key(name):
    key, code, vk, text = {
        'a': ('a', 'KeyA', 65, 'a'), 'A': ('A', 'KeyA', 65, 'A'), '.': ('.', '', 190, '.'),
        '1': ('1', 'Digit1', 49, '1'), ' ': (' ', 'Space', 32, ' '),
        'Backspace': ('Backspace', 'Backspace', 8, ''), 'Enter': ('Enter', 'Enter', 13, '\r'),
    }[name]
    return {'key': key, 'code': code, 'windowsVirtualKeyCode': vk, 'text': text}


class Cdp:

    def __init__(self, page):
        self.page = page

    def mouse(self, params):
        self.page.send('Input.dispatchMouseEvent', params)

    def move(self, x, y, buttons=0):
        self.mouse({'type': 'mouseMoved', 'x': x, 'y': y,
                    'button': 'left' if buttons else 'none', 'buttons': buttons})

    def press(self, x, y, style):
        params = {'type': 'mousePressed', 'x': x, 'y': y, 'button': 'left', 'buttons': 1,
                  'clickCount': 1}
        if style == 'rust':
            params['force'] = 0.5
        self.mouse(params)

    def release(self, x, y, style):
        params = {'type': 'mouseReleased', 'x': x, 'y': y, 'button': 'left', 'buttons': 0,
                  'clickCount': 1}
        if style == 'rust':
            params['force'] = 0.0
        self.mouse(params)

    def wheel(self, x, y):
        self.mouse({'type': 'mouseWheel', 'x': x, 'y': y, 'deltaX': 0, 'deltaY': 100})

    def key(self, name, hold):
        shift = {'key': 'Shift', 'code': 'ShiftLeft', 'windowsVirtualKeyCode': 16, 'text': ''}
        held = 8 if name == 'A' else 0
        if held:
            self.page.send('Input.dispatchKeyEvent', {'type': 'keyDown', 'modifiers': 8, **shift})
            time.sleep(0.03)
        params = rust_key(name)
        self.page.send('Input.dispatchKeyEvent', {'type': 'keyDown', 'modifiers': held, **params})
        time.sleep(hold)
        self.page.send('Input.dispatchKeyEvent',
                       {'type': 'keyUp', 'modifiers': held, **params, 'text': ''})
        if held:
            time.sleep(0.03)
            self.page.send('Input.dispatchKeyEvent', {'type': 'keyUp', 'modifiers': 0, **shift})

    def insert(self, text):
        self.page.send('Input.insertText', {'text': text})


def glide(start, end, steps=30):
    (x0, y0), (x1, y1) = start, end
    return [(x0 + (x1 - x0) * t + 23.7 * math.sin(math.pi * t),
             y0 + (y1 - y0) * t + 11.3 * math.sin(math.pi * t))
            for t in (i / steps for i in range(1, steps + 1))]


def scenario(page, hand):
    def phase(name):
        page.eval(f'__log.push({{type: "phase", name: {json.dumps(name)}}})')

    def path(start, end):
        for x, y in glide(start, end):
            hand.move(x, y)
            time.sleep(0.016)

    target, field, drop = (650.5, 350.25), (300.5, 220.5), (700.25, 380.75)
    phase('move')
    path((100, 500), target)
    time.sleep(0.1)
    phase('click')
    hand.press(*target, 'rust')
    time.sleep(0.08)
    hand.release(*target, 'rust')
    time.sleep(0.1)
    phase('wheel')
    for _ in range(3):
        hand.wheel(*target)
        time.sleep(0.03)
    time.sleep(0.6)
    phase('scrolled')
    page.eval('scrollTo(0, 0)')
    time.sleep(0.2)
    phase('focus')
    path(target, field)
    hand.press(*field, 'rust')
    time.sleep(0.08)
    hand.release(*field, 'rust')
    time.sleep(0.1)
    for name in ['a', 'A', '.', '1', ' ', 'Backspace', 'Enter']:
        phase(f'key {name!r}')
        hand.key(name, 0.05)
        time.sleep(0.1)
    phase('insert')
    hand.insert('é')
    time.sleep(0.2)
    phase('drag')
    path(field, target)
    hand.press(*target, 'puppeteer')
    for i in range(1, 6):
        hand.move(target[0] + (drop[0] - target[0]) * i / 5,
                  target[1] + (drop[1] - target[1]) * i / 5, buttons=1)
        time.sleep(0.016)
    hand.release(*drop, 'puppeteer')
    time.sleep(0.2)
    phase('end')
    return json.loads(page.eval(
        'JSON.stringify({log: __log, value: document.getElementById("t").value, window: '
        '[screenX, screenY, outerWidth - innerWidth, outerHeight - innerHeight]})'))


def serve():
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header('Content-Type', 'text/html')
            self.end_headers()
            self.wfile.write(PAGE)

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f'http://127.0.0.1:{server.server_address[1]}/'


def xvfb():
    for n in range(91, 140):
        if os.path.exists(f'/tmp/.X11-unix/X{n}') or os.path.exists(f'/tmp/.X{n}-lock'):
            continue
        proc = subprocess.Popen(['Xvfb', f':{n}', '-screen', '0', '1920x1080x24', '-noreset',
                                 '-nolisten', 'tcp'],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for _ in range(100):
            if os.path.exists(f'/tmp/.X11-unix/X{n}'):
                return proc, f':{n}'
            time.sleep(0.05)
        proc.kill()
    raise RuntimeError('no free X display')


POSITIONS = {'timeStamp', 'now', 'clientX', 'clientY', 'screenX', 'screenY', 'pageX', 'pageY',
             'offsetX', 'offsetY', 'movementX', 'movementY', 'coalesced', 'predicted', 'scrollY'}


def phases(log):
    out, name = {}, None
    for event in log:
        if event['type'] == 'phase':
            name = event['name']
            out[name] = []
        elif name:
            out[name].append(event)
    return out


def facts(events):
    by_type, last = {}, {}
    for e in events:
        f = {k: v for k, v in e.items() if k not in POSITIONS}
        if 'clientX' in e:
            coords = [e[k] for k in ('clientX', 'clientY', 'screenX', 'screenY')]
            f['integerCoords'] = all(float(v).is_integer() for v in coords)
            f['screenMinusClient'] = [round(e['screenX'] - e['clientX'], 2),
                                      round(e['screenY'] - e['clientY'], 2)]
            prev = last.get(e['type'])
            if prev and e['type'] in ('pointermove', 'mousemove', 'pointerrawupdate'):
                f['movementIsScreenDelta'] = (
                    e['movementX'] == math.trunc(e['screenX']) - math.trunc(prev['screenX']) and
                    e['movementY'] == math.trunc(e['screenY']) - math.trunc(prev['screenY']))
            last[e['type']] = e
        if 'coalesced' in e:
            f['coalescedNonEmpty'] = e['coalesced'] > 0
        slot = by_type.setdefault(e['type'], {})
        for k, v in f.items():
            vals = slot.setdefault(k, [])
            if v not in vals:
                vals.append(v)
    return by_type


def sequence(events):
    seq = []
    for e in events:
        if not seq or seq[-1] != e['type']:
            seq.append(e['type'])
    return ' '.join(seq)


def timing(events):
    lag = sorted(e['now'] - e['timeStamp'] for e in events)
    stamps = [e['timeStamp'] for e in events if e['type'] in ('pointermove', 'pointerrawupdate')]
    gaps = [b - a for a, b in zip(stamps, stamps[1:]) if b != a]
    whole = sum(abs(g - round(g)) < 0.06 for g in gaps)
    return {'medianLagMs': round(lag[len(lag) // 2], 2) if lag else None,
            'wholeMsGaps': f'{whole}/{len(gaps)}',
            'maxCoalesced': max((e.get('coalesced', 0) for e in events), default=0),
            'predictedEvents': sum(e.get('predicted', 0) > 0 for e in events)}


def diff(real, cdp):
    out = []
    for name in sorted(real.keys() | cdp.keys()):
        r, c = real.get(name, []), cdp.get(name, [])
        if sequence(r) != sequence(c):
            out.append(f'{name} | sequence | real={sequence(r)!r} cdp={sequence(c)!r}')
        fr, fc = facts(r), facts(c)
        for t in sorted(fr.keys() & fc.keys()):
            for k in sorted(fr[t].keys() | fc[t].keys()):
                vr, vc = fr[t].get(k), fc[t].get(k)
                if vr != vc:
                    out.append(f'{name} | {t}.{k} | real={json.dumps(vr)} cdp={json.dumps(vc)}')
    return out


def main():
    chrome = os.path.abspath(sys.argv[1])
    x, display = xvfb()
    url = serve()
    try:
        xdo(display, 'mousemove', *PARK)
        page = Page(chrome, display, url)
        xdo(display, 'mousemove', 400, 500)
        time.sleep(0.3)
        probe = page.eval('__log.filter(e => e.type === "mousemove").pop()')
        page.close()
        offset = (round(probe['screenX'] - probe['clientX']),
                  round(probe['screenY'] - probe['clientY']))

        xdo(display, 'mousemove', offset[0] + 400, offset[1] + 300)
        page = Page(chrome, display, url)
        time.sleep(1)
        idle_real = page.eval('[__hoverAtLoad, [...new Set(__log.map(e => e.type))]]')
        page.close()
        xdo(display, 'mousemove', *PARK)
        page = Page(chrome, display, url)
        time.sleep(1)
        idle_cdp = page.eval('[__hoverAtLoad, [...new Set(__log.map(e => e.type))]]')
        page.close()

        runs = {}
        for mode, flags in (('real', ()), ('cdp', ()), ('headless', ('--headless',))):
            xdo(display, 'mousemove', *PARK)
            page = Page(chrome, display, url, *flags)
            hand = Real(display, offset) if mode == 'real' else Cdp(page)
            runs[mode] = scenario(page, hand)
            page.close()
    finally:
        x.terminate()
        x.wait()

    logs = {mode: phases(run['log']) for mode, run in runs.items()}
    if '--raw' in sys.argv:
        print(json.dumps(logs))
        return
    keep = ('type', 'target', 'button', 'buttons', 'pressure', 'detail', 'key', 'code', 'location',
            'inputType', 'data', 'deltaY', 'deltaMode', 'wheelDeltaY', 'cancelable', 'scrollY', 'ua')
    report = {
        'screenOffset': offset,
        'beforeInput': {'real (pointer resting on window)': idle_real, 'cdp': idle_cdp},
        'fieldValue': {m: run['value'] for m, run in runs.items()},
        'window [screenX, screenY, outer-inner W, outer-inner H]':
            {m: run['window'] for m, run in runs.items()},
        'timing': {m: timing([e for p in logs[m].values() for e in p]) for m in logs},
        'events': {m: {p: [' '.join(f'{k}={json.dumps(e[k])}' for k in keep if k in e)
                           for e in logs[m][p]
                           if e['type'] not in ('pointerrawupdate', 'pointermove', 'mousemove')]
                       for p in ('click', 'wheel', "key 'A'", 'insert', 'drag')}
                   for m in logs},
        'diff': diff(logs['real'], logs['cdp']),
        'diffHeadless': diff(logs['real'], logs['headless']),
    }
    print(json.dumps(report, indent=1, sort_keys=True))


if __name__ == '__main__':
    main()
