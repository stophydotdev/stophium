import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { chromium } from "playwright-core";

import { launch, launchArgs, type Identity } from "../src/index.ts";

process.env["STOPHIUM_BIN"] ??= new URL("../../../target/debug/stophium", import.meta.url).pathname;

test("launchArgs turns an identity into stophium switches", async () => {
  const args = await launchArgs({ chrome: "/opt/stophium/chrome", seed: 7, timezone: "Asia/Tokyo" });
  assert.equal(args.executablePath, "/opt/stophium/chrome");
  assert.deepEqual(args.args, ["--stophium-seed=7"]);
  assert.deepEqual(args.env, { TZ: "Asia/Tokyo" });
  assert.equal(args.chromiumSandbox, true);
  assert.equal((await launchArgs({ chrome: "/opt/stophium/chrome", sandbox: false })).chromiumSandbox, false);
});

test("launch keeps Chromium's sandbox on unless sandbox is false", async (t) => {
  const launched = t.mock.method(chromium, "launch", async () => Promise.reject(new Error("stub")));
  await assert.rejects(launch({ chrome: "/opt/stophium/chrome", chromiumSandbox: false } as never));
  await assert.rejects(launch({ chrome: "/opt/stophium/chrome", sandbox: false }), /^Error: stub$/);
  const options = launched.mock.calls.map((call) => Object(call.arguments[0]));
  assert.deepEqual(
    options.map((option) => [option.chromiumSandbox, "sandbox" in option]),
    [
      [true, false],
      [false, false],
    ],
  );
});

test("launchArgs turns block and rules into one blocklist switch", async (t) => {
  const home = await mkdtemp(join(tmpdir(), "stophium-"));
  const previousHome = process.env["STOPHIUM_HOME"];
  process.env["STOPHIUM_HOME"] = home;
  t.after(async () => {
    if (previousHome === undefined) delete process.env["STOPHIUM_HOME"];
    else process.env["STOPHIUM_HOME"] = previousHome;
    await rm(home, { recursive: true });
  });
  const browser = join(home, "chrome");
  await writeFile(browser, "");
  await writeFile(join(home, "libstophium_block.so"), "");
  const rulesFile = join(home, "rules.txt");
  await writeFile(rulesFile, "||ads.example^");
  const blocklist = async (identity: Identity): Promise<string[]> => {
    const { args } = await launchArgs({ chrome: browser, ...identity });
    return args.filter((arg) => arg.startsWith("--stophium-block="));
  };

  assert.deepEqual(await blocklist({ block: [], rules: [] }), []);
  const [media] = await blocklist({ block: ["images", "fonts"] });
  assert.ok(media?.startsWith(`--stophium-block=${home}/engines/`));
  assert.deepEqual(await blocklist({ block: ["fonts", "images"] }), [media]);
  const [byRule] = await blocklist({ rules: ["||ads.example^"] });
  assert.notEqual(byRule, media);
  assert.deepEqual(await blocklist({ rulesFile }), [byRule]);
  assert.equal((await blocklist({ rules: ["-banner-ad."] })).length, 1);
});

test(
  "launch starts the browser with the identity, scrollbars and a working popup blocker",
  { skip: process.env["STOPHIUM_CHROME"] === undefined },
  async () => {
    const browser = await launch({ timezone: "Asia/Tokyo", headless: true });
    try {
      const page = await browser.newPage();
      await page.goto(
        "data:text/html,<div style='height:3000px'></div><script>window.opened = window.open('about:blank') !== null</script>",
      );
      const seen: unknown = await page.evaluate(() => ({
        timezone: Intl.DateTimeFormat().resolvedOptions().timeZone,
        scrollbar: innerWidth - document.documentElement.clientWidth,
        opened: Reflect.get(window, "opened"),
      }));
      assert.deepEqual(seen, { timezone: "Asia/Tokyo", scrollbar: 15, opened: false });
    } finally {
      await browser.close();
    }
  },
);
