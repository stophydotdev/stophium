import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { gunzipSync } from "node:zlib";

import { start } from "./drivers.ts";

const [, , archive, driver, executable] = process.argv;
assert(archive && driver && executable, "usage: node sites.ts ARTICLE_ARCHIVE DRIVER EXECUTABLE");
const records: unknown = JSON.parse(readFileSync(join(archive, "ground-truth.json"), "utf8"));
assert(records && typeof records === "object");

function words(text: string) {
  return text.normalize("NFKC").toLowerCase().match(/[\p{L}\p{N}]+/gu) ?? [];
}

const sites = new Map<string, { key: string; expected: string[] }>();
for (const [key, record] of Object.entries(records).sort(([a], [b]) => a.localeCompare(b))) {
  assert(/^[a-f0-9]{64}$/.test(key));
  const entry: unknown = record;
  assert(entry && typeof entry === "object" && "url" in entry && "articleBody" in entry);
  const { url, articleBody } = entry;
  assert(typeof url === "string" && typeof articleBody === "string");
  const host = new URL(url).hostname.replace(/^www\./, "");
  const expected = words(articleBody);
  if (!sites.has(host) && expected.length >= 50) sites.set(host, { key, expected });
  if (sites.size === 50) break;
}
assert.equal(sites.size, 50, "need 50 distinct hosts with article text");

const browser = await start(driver, executable);
let passed = 0;
try {
  for (const [host, { key, expected }] of sites) {
    const body = gunzipSync(readFileSync(join(archive, "html", key + ".html.gz")));
    const context = await browser.newContext({ javaScriptEnabled: false, serviceWorkers: "block" });
    try {
      const page = await context.newPage();
      const url = "http://127.0.0.1/" + key;
      await context.route("**/*", route => route.request().url() === url
        ? route.fulfill({ contentType: "text/html; charset=utf-8", body })
        : route.abort());
      await page.goto(url, { waitUntil: "domcontentloaded", timeout: 10000 });
      const text = await page.locator("body").innerText({ timeout: 5000 });
      const visible = ` ${words(text).join(" ")} `;
      const digest = createHash("sha256").update(visible).digest("hex");
      let hits = 0;
      for (let i = 0; i <= expected.length - 5; i++) {
        if (visible.includes(` ${expected.slice(i, i + 5).join(" ")} `)) hits++;
      }
      const recall = hits / (expected.length - 4);
      if (recall >= 0.9) passed++;
      console.log(JSON.stringify({ host, recall, digest }));
    } catch (error) {
      console.log(JSON.stringify({ host, error: error instanceof Error ? error.name : "unknown" }));
    } finally {
      await context.close();
    }
  }
  console.log(JSON.stringify({ driver, version: browser.version(), passed, sites: sites.size }));
  if (passed < sites.size) process.exitCode = 1;
} finally {
  await browser.close();
}
