import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { test } from "node:test";

import { chromium as patchright } from "patchright-core";
import { chromium } from "playwright-core";

import { readDocument } from "../src/index.ts";

const chrome = process.env["STOPHIUM_CHROME"];
for (const driver of [chromium, patchright]) {
  const name = driver === chromium ? "Playwright" : "Patchright";
  test(`${name} reads only the document, preserves its charset and closes every context`, { skip: !chrome }, async t => {
    assert(chrome);
    const hits: string[] = [];
    const agent = "TestReader/1.0";
    const server = createServer((request, response) => {
      hits.push(`${request.method} ${request.url} ${request.headers["user-agent"]}`);
      switch (request.url) {
        case "/redirect": return response.writeHead(302, { location: "/extra" }).end();
        case "/refresh": return response.writeHead(200, { "content-type": "text/html" })
          .end('<meta http-equiv="refresh" content="0;url=/extra"><p>Moving</p>');
        case "/pause": return response.writeHead(429, { "retry-after": "5" }).end();
        case "/json": return response.writeHead(200, { "content-type": "application/json" }).end("{}");
        case "/fail": return request.socket.destroy();
        default: return response.writeHead(200, { "content-type": "text/html;charset=windows-1252" })
          .end(Buffer.from(`<title>Guide</title><style>i{display:none}</style><p>Café<i>skip</i></p>
            <script>document.body.innerText="wrong"</script><img src="/extra"><iframe src="/extra"></iframe>
            <link rel="stylesheet" href="/extra">`, "latin1"));
      }
    });
    server.listen(0, "127.0.0.1");
    t.after(() => { server.close(); });
    await once(server, "listening");
    const address = server.address();
    assert(address && typeof address !== "string");
    const browser = await driver.launch({ executablePath: chrome });
    t.after(() => browser.close());
    const visit = (path: string) => readDocument(browser, `http://127.0.0.1:${address.port}/${path}`, agent);
    const good = await visit("document#section");
    assert("text" in good);
    assert.equal(good.title, "Guide");
    assert.equal(good.text.trim(), "Café");
    assert.deepEqual(await visit("redirect"), { status: 302, error: "redirect" });
    assert.deepEqual(await visit("refresh"), { status: 200, error: "redirect" });
    assert.deepEqual(await visit("pause"), { status: 429, error: "retry-after" });
    assert.deepEqual(await visit("json"), { status: 200, error: "content-type" });
    await assert.rejects(visit("fail"));
    assert.deepEqual(hits, ["document", "redirect", "refresh", "pause", "json", "fail"].map(path => `GET /${path} ${agent}`));
    assert.equal(browser.contexts().length, 0);
  });
}
