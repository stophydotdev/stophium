import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { test } from "node:test";

import { replay } from "./replay.ts";

test("replay reads the original once and serves the same bytes across rounds", async t => {
  const hits: string[] = [];
  const original = Buffer.from("<body>Café</body>", "latin1");
  const server = createServer((request, response) => {
    hits.push(request.url ?? "");
    if (request.url === "/robots.txt") return response.end("User-agent: *\nDisallow: /private");
    return response.writeHead(200, { "content-type": "text/html;charset=windows-1252" }).end(original);
  });
  server.listen(0, "127.0.0.1");
  t.after(() => { server.close(); });
  await once(server, "listening");
  const address = server.address();
  assert(address && typeof address !== "string");
  const base = `http://127.0.0.1:${address.port}`;
  const mirror = await replay([base + "/guide", base + "/private"]);
  t.after(() => mirror.close());
  assert.deepEqual(mirror.target(1), { skip: "robots-disallow" });
  const doc = mirror.target(0);
  assert("url" in doc);
  for (let i = 0; i < 3; i++) {
    const response: Response = await fetch(doc.url);
    assert.equal(response.headers.get("content-type"), "text/html;charset=windows-1252");
    assert.deepEqual(Buffer.from(await response.arrayBuffer()), original);
  }
  assert.deepEqual(hits, ["/robots.txt", "/robots.txt", "/guide"]);
});
