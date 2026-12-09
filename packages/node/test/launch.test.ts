import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { launch, launchArgs, type Identity } from "../src/index.ts";

process.env["STOPHIUM_BIN"] ??= new URL("../../../target/debug/stophium", import.meta.url).pathname;
const chrome = process.env["STOPHIUM_CHROME"];

test("launchArgs turns an identity into stophium switches", async () => {
  const args = await launchArgs({ chrome: "/opt/stophium/chrome", seed: 7, timezone: "Asia/Tokyo" });
  assert.equal(args.executablePath, "/opt/stophium/chrome");
  assert.deepEqual(args.args, ["--stophium-seed=7"]);
  assert.deepEqual(args.env, { TZ: "Asia/Tokyo" });
});

test("launchArgs turns block and rules into one blocklist switch", async () => {
  const home = await mkdtemp(join(tmpdir(), "stophium-"));
  const previousHome = process.env["STOPHIUM_HOME"];
  process.env["STOPHIUM_HOME"] = home;
  const browser = join(home, "chrome");
  await writeFile(browser, "");
  await writeFile(join(home, "libstophium_block.so"), "");
  const blocklist = async (identity: Identity): Promise<string[]> => {
    const { args } = await launchArgs({ chrome: browser, seed: 7, ...identity });
    return args.filter((arg) => arg !== "--stophium-seed=7");
  };
  try {
    assert.deepEqual(await blocklist({ block: [], rules: [] }), []);

    const [media] = await blocklist({ block: ["images", "fonts"] });
    assert.ok(media?.startsWith(`--stophium-block=${home}/engines/`));
    assert.deepEqual(await blocklist({ block: ["fonts", "images"] }), [media]);

    const rulesFile = join(home, "rules.txt");
    await writeFile(rulesFile, "||ads.example^");
    const [byRule] = await blocklist({ rules: ["||ads.example^"] });
    assert.notEqual(byRule, media);
    assert.deepEqual(await blocklist({ rulesFile }), [byRule]);

    const [leadingDash] = await blocklist({ rules: ["-banner-ad."] });
    assert.ok(leadingDash?.startsWith("--stophium-block="));
  } finally {
    if (previousHome === undefined) delete process.env["STOPHIUM_HOME"];
    else process.env["STOPHIUM_HOME"] = previousHome;
    await rm(home, { recursive: true });
  }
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
