from stophwright.sync_api import sync_playwright
L="navigator.mediaDevices.enumerateDevices().then(d=>d.map(x=>x.kind+':'+x.label))"
with sync_playwright() as p:
    b=p.chromium.launch(executable_path="/opt/stophium/chrome");c=b.new_context();g=c.new_page()
    g.route("https://site.test/",lambda r:r.fulfill(body="<p>x",content_type="text/html"));g.goto("https://site.test/")
    print("RESULT before permission",g.evaluate(L))
    c.grant_permissions(["camera"],origin="https://site.test")
    print("RESULT stream",g.evaluate("navigator.mediaDevices.getUserMedia({video:true}).then(s=>JSON.stringify(s.getVideoTracks()[0].getSettings()),e=>e.name+' '+e.message)")[:200])
    print("RESULT after permission",g.evaluate(L))
