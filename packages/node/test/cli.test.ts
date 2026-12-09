import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";

import { cliPath } from "../src/cli.ts";

const releasePlatforms: Partial<Record<NodeJS.Platform, string>> = {
  darwin: "macos",
  linux: "linux",
  win32: "windows",
};
const releasePlatform = releasePlatforms[process.platform];
const binary = process.platform === "win32" ? "stophium.exe" : "stophium";

test("cliPath prefers STOPHIUM_BIN, then the platform package, then PATH", (t) => {
  const project = mkdtempSync(join(tmpdir(), "stophium-cli-"));
  t.after(() => rmSync(project, { recursive: true, force: true }));
  const from = pathToFileURL(join(project, "app.js")).href;
  assert.equal(cliPath({ env: {}, from }), "stophium");

  const bin = join(project, "node_modules", "@stophium", `cli-${releasePlatform}-${process.arch}`, "bin");
  mkdirSync(bin, { recursive: true });
  writeFileSync(join(bin, binary), "");
  assert.equal(cliPath({ env: {}, from }), join(bin, binary));

  assert.equal(cliPath({ env: { STOPHIUM_BIN: "/opt/stophium" }, from }), "/opt/stophium");
});
