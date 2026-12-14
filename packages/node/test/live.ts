import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { statSync } from "node:fs";
import { parseArgs } from "node:util";
import { setTimeout as delay } from "node:timers/promises";

import { start } from "./drivers.ts";
import { pages } from "./live-pages.ts";

const { positionals: [candidate, stock], values } = parseArgs({
  allowPositionals: true,
  options: {
    batch: { type: "boolean", default: false },
    text: { type: "boolean", default: false },
    reverse: { type: "boolean", default: false },
    skip: { type: "string", multiple: true, default: [] },
  },
});
assert(candidate && stock, "usage: node live.ts STOPHIUM_CHROME STOCK_CHROME");
const left = statSync(candidate, { bigint: true });
const right = statSync(stock, { bigint: true });
assert(left.dev !== right.dev || left.ino !== right.ino, "supply separate Stophium and stock Chrome binaries");
assert.equal(new Set(pages.map(([url]) => new URL(url).hostname)).size, 50);

type Browser = Awaited<ReturnType<typeof start>>;

async function scrape(browser: Browser, url: string, expected: string) {
  const context = await browser.newContext({ locale: "en-US" });
  let status = 0;
  try {
    if (values.text) {
      await context.route("**/*", route => ["image", "font", "media"].includes(route.request().resourceType())
        ? route.abort() : route.continue());
    }
    const page = await context.newPage();
    const response = await page.goto(url, { waitUntil: "domcontentloaded", timeout: 15000 });
    status = response?.status() ?? 0;
    if (!response?.ok()) return { status, error: "http" };
    const deadline = performance.now() + 3000;
    const body = page.locator("body");
    do {
      const text = (await body.innerText({ timeout: 3000 })).replace(/\s+/g, " ").trim();
      const index = text.toLowerCase().indexOf(expected.toLowerCase());
      if (index >= 0 && text.length >= 200) {
        const excerpt = text.slice(index, index + 160);
        return { status, title: await page.title(), chars: text.length, excerpt,
          digest: createHash("sha256").update(text).digest("hex") };
      }
      await delay(100);
    } while (performance.now() < deadline);
    return { status, error: "content" };
  } catch (error) {
    if (!(error instanceof Error)) throw error;
    return { status, error: error.message.match(/net::\w+/)?.[0] ?? error.name };
  } finally {
    await context.close();
  }
}

const width = values.batch ? 3 : 1;
const selected = pages.filter(([url]) => !values.skip.includes(new URL(url).hostname));
assert(selected.length, "no pages selected");
const browsers = new Map<string, Browser>();
try {
  for (const [name, path] of [["stophium", candidate], ["patchright", stock]] as const) {
    const browser = await start(name, path);
    browsers.set(name, browser);
    console.log(JSON.stringify({ name, version: browser.version(), width, sites: selected.length, ...values }));
  }
  for (let i = 0; i < selected.length; i += width) {
    const order = Array.from(browsers);
    if (Boolean((i / width) % 2) !== values.reverse) order.reverse();
    const limited = new Set<string>();
    const batch = selected.slice(i, i + width);
    for (const [name, browser] of order) {
      const startBatch = performance.now();
      const results = await Promise.all(batch.filter(([url]) => !limited.has(url)).map(async ([url, expected]) => {
        const started = performance.now();
        const result = await scrape(browser, url, expected);
        if (result.error) process.exitCode = 1;
        if (result.status === 429) limited.add(url);
        return { name, url, ...result, ms: Math.round(performance.now() - started) };
      }));
      const batchMs = Math.round(performance.now() - startBatch);
      for (const result of results) console.log(JSON.stringify({ ...result, batch: i / width, batchMs }));
    }
  }
} finally {
  await Promise.all(Array.from(browsers.values(), browser => browser.close()));
}
