import json
import socket
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer

LOOK = """() => {
  const gl = new OffscreenCanvas(1, 1).getContext("webgl");
  const info = gl?.getExtension("WEBGL_debug_renderer_info");
  const gpu = [gl?.getParameter(info.UNMASKED_VENDOR_WEBGL), gl?.getParameter(info.UNMASKED_RENDERER_WEBGL)].join();
  const logged = new Error();
  console.debug(logged);
  let formatted = 0;
  Error.prepareStackTrace = () => { formatted++; };
  console.debug(new Error());
  const early = formatted;
  logged.stack;
  delete Error.prepareStackTrace;
  const cost = (depth) => {
    if (depth) return cost(depth - 1);
    const start = performance.now();
    for (let i = 0; i < 3000; i++) new Error();
    return performance.now() - start;
  };
  cost(10);
  return {
    agent: !navigator.userAgent.includes("Headless"),
    webgl: gpu.includes("(Intel)") && !gpu.includes("SwiftShader"),
    devtools: early === 0 && formatted === 1,
    depth: cost(150) < 3 * cost(10),
  };
}"""

WORKER = f"""new Promise((resolve) => {{
  worker = new Worker(URL.createObjectURL(new Blob([`onmessage = () => postMessage(({LOOK})()); postMessage(0)`])));
  worker.onmessage = resolve;
}})"""

PROBE = f"""(async () => {{
  const page = ({LOOK})();
  const inWorker = await new Promise((resolve) => {{
    worker.onmessage = (event) => resolve(event.data);
    worker.postMessage(0);
  }});
  document.body.style.height = "9999px";
  return {{
    ...page,
    ...Object.fromEntries(Object.entries(inWorker).map(([name, ok]) => ["worker " + name, ok])),
    webdriver: !navigator.webdriver,
    brand: navigator.userAgentData.brands.some(({{ brand }}) => brand === "Google Chrome"),
    screen: screen.width === 1920 && screen.availHeight === 1032,
    scrollbar: innerWidth > document.documentElement.clientWidth,
    mouse: matchMedia("(hover: hover) and (pointer: fine)").matches,
    notifications: await Notification.requestPermission() !== "denied",
    fence: !("Fence" in window),
    privacy: "globalPrivacyControl" in navigator,
    translate: "hrefTranslate" in HTMLAnchorElement.prototype,
  }};
}})()"""

chrome = sys.argv[1]
ours, theirs = socket.socketpair()
ours.settimeout(20)
replies = ours.makefile("rb")
attached = []


def call(id, method, session=None, **params):
    message = {"id": id, "method": method, "params": params} | ({"sessionId": session} if session else {})
    ours.sendall(json.dumps(message).encode() + b"\0")
    reply = {}
    while reply.get("id") != id:
        reply = json.loads(b"".join(iter(lambda: replies.read(1), b"\0")))
        if reply.get("method") == "Target.attachedToTarget":
            attached.append(reply["params"]["sessionId"])
    return reply["result"]


with HTTPServer(("127.0.0.1", 0), BaseHTTPRequestHandler) as site, tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as profile:
    threading.Thread(target=site.serve_forever, daemon=True).start()
    pipe = theirs.fileno()
    subprocess.Popen(
        ["sh", "-c", f'exec "$@" 3<&{pipe} 4>&{pipe}', "sh", chrome, "--headless", "--hide-scrollbars", "--remote-debugging-pipe",
         f"--user-data-dir={profile}"], pass_fds=[pipe])
    theirs.close()
    target = call(1, "Target.createTarget", url="about:blank")["targetId"]
    session = call(2, "Target.attachToTarget", targetId=target, flatten=True)["sessionId"]
    call(3, "Runtime.enable", session)
    call(4, "Page.navigate", session, url=f"http://127.0.0.1:{site.server_port}/")
    call(5, "Runtime.evaluate", session, expression=WORKER, awaitPromise=True)
    call(6, "Target.setAutoAttach", session, autoAttach=True, waitForDebuggerOnStart=False, flatten=True)
    call(7, "Runtime.enable", attached[-1])
    seen = call(8, "Runtime.evaluate", session, expression=PROBE, awaitPromise=True, returnByValue=True)
    thrown = call(9, "Runtime.evaluate", session, expression="throw new Error()")
    call(10, "Runtime.evaluate", session, awaitPromise=True, expression=f"""new Promise((resolve) => {{
      const frame = document.body.appendChild(document.createElement("iframe"));
      frame.onload = resolve;
      frame.src = "http://localhost:{site.server_port}/";
    }})""")
    cookie = call(11, "Runtime.evaluate", attached[-1], expression="document.cookie = 'a=b; SameSite=None; Secure'; document.cookie")
    call(12, "Browser.close")
    site.shutdown()

hidden = seen["result"]["value"]
hidden["embedded cookies"] = cookie["result"]["value"] == "a=b"
hidden["version"] = subprocess.check_output([chrome, "--version"]).startswith(b"Stophium ")
if "\n    at " not in thrown["exceptionDetails"]["exception"]["description"]:
    sys.exit("Errors reach the client without their stack")
if not all(hidden.values()):
    sys.exit(f"A page can tell: {[name for name, ok in hidden.items() if not ok]}")
