import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { test } from "node:test";

import { launch } from "../src/index.ts";
import { scrape } from "./live-scrape.ts";

process.env["STOPHIUM_BIN"] ??= new URL("../../../target/debug/stophium", import.meta.url).pathname;
const chrome = process.env["STOPHIUM_CHROME"];

test("a successful HTTP response with matching text can still be a challenge", { skip: !chrome }, async t => {
  assert(chrome);
  const server = createServer((request, response) => {
    response.setHeader("Content-Type", "text/html");
    if (request.url === "/marked") response.setHeader("cf-mitigated", "challenge");
    const title = request.url === "/verify" ? "Just a moment..." : "Checkout documentation";
    response.end(`<title>${title}</title><h1>Verify you are human</h1>
      <p>Checkout guide. ${"An example of a verification screen shown during checkout. ".repeat(4)}</p>`);
  });
  server.listen(0, "127.0.0.1");
  t.after(() => { server.close(); });
  await once(server, "listening");
  const address = server.address();
  assert(address && typeof address !== "string");
  const url = `http://127.0.0.1:${address.port}`;
  const browser = await launch({ chrome });
  t.after(() => browser.close());
  for (const path of ["/verify", "/marked"]) {
    assert.deepEqual(await scrape(browser, url + path, "Checkout guide"), { status: 200, error: "challenge" });
  }
  const doc = await scrape(browser, url + "/docs", "Checkout guide");
  assert("excerpt" in doc && doc.excerpt.startsWith("Checkout guide"));
  assert.equal(browser.contexts().length, 0);
});
