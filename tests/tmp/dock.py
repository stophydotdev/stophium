import sys
from stophwright.sync_api import sync_playwright
t=sys.argv[1]
with sync_playwright() as p:
    b=p.chromium.connect(f"ws://127.0.0.1:9222/{t}");g=b.new_context(no_viewport=True).new_page();g.goto("https://example.com");r=g.evaluate("[screen.width,navigator.webdriver,document.title]");print(r);assert r==[1920,False,"Example Domain"]
    g.goto("https://bot-detector.rebrowser.net/");g.wait_for_timeout(5000);print([l for l in g.inner_text("body").split("\n") if "🔴" in l]);b.close()
    for bad in ("","wrong"):
        try:p.chromium.connect(f"ws://127.0.0.1:9222/{bad}",timeout=8000)
        except Exception as e:print("refused",str(e).split("\n")[0][-60:].replace(t,"TOKEN"));continue
        sys.exit("accepted a wrong token")
