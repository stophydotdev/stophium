import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { install } from "../src/index.ts";

test("install reports download failures and returns the cached browser path offline", async (t) => {
  const home = await mkdtemp(join(tmpdir(), "stophium cache "));
  t.after(() => rm(home, { recursive: true, force: true }));
  process.env["STOPHIUM_BIN"] ??= fileURLToPath(new URL("../../../target/debug/stophium", import.meta.url));
  process.env["STOPHIUM_HOME"] = home;
  const path = process.env["PATH"];
  t.after(() => { process.env["PATH"] = path; });
  process.env["PATH"] = home;
  process.env["STOPHIUM_DOWNLOAD_URL"] = "invalid://offline";
  await assert.rejects(install(), /invalid:\/\/offline/);

  const version = await readFile(new URL("../../../chromium/VERSION", import.meta.url), "utf8");
  const executable = process.platform === "darwin" ? "Chromium.app/Contents/MacOS/Chromium" : "chrome";
  const chrome = join(home, "browser", version.trim(), executable);
  await mkdir(dirname(chrome), { recursive: true });
  await writeFile(chrome, "");
  assert.equal(await install(), chrome);
});
