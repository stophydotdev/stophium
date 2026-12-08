import assert from "node:assert/strict";
import { test } from "node:test";

import { launch, launchArgs } from "../src/index.ts";

process.env["STOPHIUM_BIN"] ??= new URL("../../../target/debug/stophium", import.meta.url).pathname;
const chrome = process.env["STOPHIUM_CHROME"];

test("launchArgs turns an identity into stophium switches", async () => {
  const args = await launchArgs({ chrome: "/opt/stophium/chrome", seed: 7, timezone: "Asia/Tokyo" });
  assert.equal(args.executablePath, "/opt/stophium/chrome");
  assert.deepEqual(args.args, ["--stophium-seed=7"]);
  assert.deepEqual(args.env, { TZ: "Asia/Tokyo" });
});

test("launch starts the browser through Playwright with the identity", { skip: chrome === undefined }, async () => {
  const browser = await launch({ timezone: "Asia/Tokyo" });
  try {
    const page = await browser.newPage();
    const timezone: unknown = await page.evaluate(() => Intl.DateTimeFormat().resolvedOptions().timeZone);
    assert.equal(timezone, "Asia/Tokyo");
  } finally {
    await browser.close();
  }
});

test("pages see scrollbars and a working popup blocker", { skip: chrome === undefined }, async () => {
  const browser = await launch({ headless: true });
  try {
    const page = await browser.newPage();
    await page.goto(
      "data:text/html,<div style='height:3000px'></div><script>window.opened = window.open('about:blank') !== null</script>",
    );
    const seen: unknown = await page.evaluate(() => ({
      scrollbar: innerWidth - document.documentElement.clientWidth,
      opened: Reflect.get(window, "opened"),
    }));
    assert.deepEqual(seen, { scrollbar: 15, opened: false });
  } finally {
    await browser.close();
  }
});
