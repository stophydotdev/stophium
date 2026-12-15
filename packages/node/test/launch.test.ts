import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { launch, launchArgs, type Identity } from "../src/index.ts";

process.env["STOPHIUM_BIN"] ??= new URL("../../../target/debug/stophium", import.meta.url).pathname;

test("launchArgs turns an identity into stophium switches", async () => {
  const args = await launchArgs({ chrome: "/opt/stophium/chrome", seed: 7, timezone: "Asia/Tokyo" });
  assert.equal(args.executablePath, "/opt/stophium/chrome");
  assert.deepEqual(args.args, ["--stophium-seed=7"]);
  assert.deepEqual(args.env, { TZ: "Asia/Tokyo" });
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

  assert.deepEqual(await blocklist({ block: ["none"], rules: [] }), []);
  const [media] = await blocklist({ block: ["none", "images", "fonts"] });
  assert.ok(media?.startsWith(`--stophium-block=${home}/engines/`));
  assert.deepEqual(await blocklist({ block: ["none", "fonts", "images"] }), [media]);
  const [byRule] = await blocklist({ block: ["none"], rules: ["||ads.example^"] });
  assert.notEqual(byRule, media);
  assert.deepEqual(await blocklist({ block: ["none"], rulesFile }), [byRule]);
  assert.equal((await blocklist({ block: ["none"], rules: ["-banner-ad."] })).length, 1);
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
