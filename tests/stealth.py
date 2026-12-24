import json
import socket
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer

PROBE = """(async () => {
  const look = () => {
    const gl = new OffscreenCanvas(1, 1).getContext("webgl");
    const info = gl?.getExtension("WEBGL_debug_renderer_info");
    return [navigator.userAgent, gl?.getParameter(info.UNMASKED_VENDOR_WEBGL),
      gl?.getParameter(info.UNMASKED_RENDERER_WEBGL)].join();
  };
  const page = look();
  const worker = await new Promise((resolve) => {
    new Worker(URL.createObjectURL(new Blob([`postMessage((${look})())`]))).onmessage = (event) => resolve(event.data);
  });
  let trapped = false;
  Error.prepareStackTrace = () => { trapped = true; };
  console.debug(new Error());
  return {
    webdriver: !navigator.webdriver,
    devtools: !trapped,
    agent: !page.includes("Headless"),
    webgl: page.includes("(Intel)") && !page.includes("SwiftShader"),
    worker: page === worker,
    brand: navigator.userAgentData.brands.some(({ brand }) => brand === "Google Chrome"),
    screen: screen.width === 1920 && screen.availHeight === 1032,
    mouse: matchMedia("(hover: hover) and (pointer: fine)").matches,
    notifications: await Notification.requestPermission() !== "denied",
    fence: !("Fence" in window),
    privacy: "globalPrivacyControl" in navigator,
    translate: "hrefTranslate" in HTMLAnchorElement.prototype,
  };
})()"""

chrome = sys.argv[1]
ours, theirs = socket.socketpair()
ours.settimeout(20)
replies = ours.makefile("rb")


def call(id, method, session=None, **params):
    message = {"id": id, "method": method, "params": params} | ({"sessionId": session} if session else {})
    ours.sendall(json.dumps(message).encode() + b"\0")
    reply = {}
    while reply.get("id") != id:
        reply = json.loads(b"".join(iter(lambda: replies.read(1), b"\0")))
    return reply["result"]


with HTTPServer(("127.0.0.1", 0), BaseHTTPRequestHandler) as site, tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as profile:
    threading.Thread(target=site.serve_forever, daemon=True).start()
    pipe = theirs.fileno()
    subprocess.Popen(
        ["sh", "-c", f'exec "$@" 3<&{pipe} 4>&{pipe}', "sh", chrome, "--headless", "--remote-debugging-pipe",
         f"--user-data-dir={profile}"], pass_fds=[pipe])
    theirs.close()
    target = call(1, "Target.createTarget", url="about:blank")["targetId"]
    session = call(2, "Target.attachToTarget", targetId=target, flatten=True)["sessionId"]
    call(3, "Runtime.enable", session)
    call(4, "Page.navigate", session, url=f"http://127.0.0.1:{site.server_port}/")
    seen = call(5, "Runtime.evaluate", session, expression=PROBE, awaitPromise=True, returnByValue=True)
    call(6, "Browser.close")
    site.shutdown()

hidden = seen["result"]["value"]
hidden["version"] = subprocess.check_output([chrome, "--version"]).startswith(b"Stophium ")
if not all(hidden.values()):
    sys.exit(f"A page can tell: {[name for name, ok in hidden.items() if not ok]}")
