import assert from "node:assert/strict";
import { statSync } from "node:fs";
import { parseArgs } from "node:util";

import { launch } from "../src/index.ts";
import { start } from "./drivers.ts";
import { pages } from "./live-pages.ts";
import { scrape } from "./live-scrape.ts";

const { positionals: [candidate, stock], values } = parseArgs({
  allowPositionals: true,
  options: {
    camoufox: { type: "boolean", default: false },
    batch: { type: "boolean", default: false },
    "native-text": { type: "boolean", default: false },
    text: { type: "boolean", default: false },
    reverse: { type: "boolean", default: false },
    skip: { type: "string", multiple: true, default: [] },
  },
});
assert(candidate && stock, "usage: node live.ts STOPHIUM_CHROME REFERENCE_BROWSER [--camoufox]");
const native = values["native-text"];
assert(!(native && values.text), "choose --text or --native-text");
const left = statSync(candidate, { bigint: true });
const right = statSync(stock, { bigint: true });
assert(left.dev !== right.dev || left.ino !== right.ino, "supply separate candidate and reference binaries");
assert.equal(new Set(pages.map(([url]) => new URL(url).hostname)).size, 50);

type Browser = Awaited<ReturnType<typeof start>>;

const width = values.batch ? 3 : 1;
const selected = pages.filter(([url]) => !values.skip.includes(new URL(url).hostname));
assert(selected.length, "no pages selected");
const browsers = new Map<string, Browser>();
try {
  for (const [name, path] of [["stophium", candidate], [values.camoufox ? "camoufox" : "patchright", stock]] as const) {
    const browser = native && name === "stophium"
      ? await launch({ chrome: path, block: ["none", "images", "fonts", "media"] })
      : await start(name, path);
    browsers.set(name, browser);
    console.log(JSON.stringify({ name, version: browser.version(), width, sites: selected.length, ...values, text: values.text || native }));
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
        const route = values.text || (native && name !== "stophium");
        const result = await scrape(browser, url, expected, route);
        if ("error" in result) process.exitCode = 1;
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
