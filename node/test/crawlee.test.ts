import assert from "node:assert/strict";
import { createServer } from "node:http";
import { test } from "node:test";

import { PlaywrightCrawler } from "crawlee";

import { crawleeOptions } from "../src/crawlee.ts";
import { launch } from "../src/index.ts";

process.env["CRAWLEE_PERSIST_STORAGE"] = "false";
process.env["STOPHIUM_BIN"] ??= new URL("../../target/debug/stophium", import.meta.url).pathname;
const chrome = process.env["STOPHIUM_CHROME"];
const args = ["--no-sandbox"];

const pages: Record<string, string> = {
  "/": `<a href="/a">a</a> <a href="/b">b</a>`,
  "/a": `<a href="/b">b</a>`,
  "/b": `<a href="/">home</a>`,
};

interface Surface {
  userAgent: string;
  platform: string;
  languages: string[];
  webdriver: boolean;
}

function readSurface(): Surface {
  return {
    userAgent: navigator.userAgent,
    platform: navigator.platform,
    languages: [...navigator.languages],
    webdriver: navigator.webdriver,
  };
}

test("crawleeOptions builds a pool for the identity with Crawlee's fingerprints off", async () => {
  const { browserPool } = await crawleeOptions({ chrome: "/opt/stophium/chrome", seed: 7, args: ["--lang=ja"] });
  try {
    const [plugin] = browserPool.browserPlugins;
    assert.equal(plugin?.launchOptions?.executablePath, "/opt/stophium/chrome");
    assert.deepEqual(plugin?.launchOptions?.args, ["--stophium-seed=7", "--lang=ja"]);
    assert.equal(browserPool.fingerprintInjector, undefined);
  } finally {
    await browserPool.destroy();
  }
});

test("a Crawlee crawl sees the same browser as a direct launch", { skip: chrome === undefined }, async () => {
  const userAgents: string[] = [];
  const server = createServer((request, response) => {
    userAgents.push(request.headers["user-agent"] ?? "");
    const html = pages[request.url ?? ""];
    response.writeHead(html === undefined ? 404 : 200, { "content-type": "text/html" });
    response.end(html ?? "not found");
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address !== null && typeof address === "object");
  const origin = `http://127.0.0.1:${address.port}`;

  const browser = await launch({ args });
  const direct = await browser
    .newPage()
    .then(async (page) => {
      await page.goto(origin);
      return page.evaluate(readSurface);
    })
    .finally(() => browser.close());

  const [directUserAgent] = userAgents;
  assert.equal(directUserAgent, direct.userAgent);
  userAgents.length = 0;

  const crawled = new Map<string, Surface>();
  const { browserPool } = await crawleeOptions({ args });
  try {
    const crawler = new PlaywrightCrawler({
      browserPool,
      maxConcurrency: 1,
      requestHandler: async ({ request, page, enqueueLinks }) => {
        crawled.set(new URL(request.url).pathname, await page.evaluate(readSurface));
        await enqueueLinks();
      },
    });
    await crawler.run([origin]);
  } finally {
    await browserPool.destroy();
    server.close();
  }

  assert.deepEqual([...crawled.keys()].sort(), ["/", "/a", "/b"]);
  for (const surface of crawled.values()) assert.deepEqual(surface, direct);
  assert.deepEqual(new Set(userAgents), new Set([directUserAgent]));
});
