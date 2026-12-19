import assert from "node:assert/strict";
import { test } from "node:test";

import { explainLaunchFailure, sandboxBlocker, type Host } from "../src/sandbox.ts";

const host = (uid: number, files: Record<string, string> = {}, platform: NodeJS.Platform = "linux"): Host => ({
  platform,
  uid,
  read: (path) => files[path],
});

test("sandboxBlocker names root and each switch that turns user namespaces off", () => {
  assert.equal(sandboxBlocker(host(1000)), undefined);
  assert.match(sandboxBlocker(host(0)) ?? "", /runs as root/);
  assert.equal(sandboxBlocker(host(0, {}, "darwin")), undefined);
  const off = {
    "/proc/sys/kernel/unprivileged_userns_clone": /unprivileged_userns_clone = 0/,
    "/proc/sys/user/max_user_namespaces": /max_user_namespaces = 0/,
  };
  for (const [path, cause] of Object.entries(off)) {
    assert.match(sandboxBlocker(host(1000, { [path]: "0" })) ?? "", cause);
    assert.equal(sandboxBlocker(host(1000, { [path]: "1" })), undefined);
  }
  const apparmor = "/proc/sys/kernel/apparmor_restrict_unprivileged_userns";
  assert.match(sandboxBlocker(host(1000, { [apparmor]: "1" })) ?? "", /AppArmor/);
  assert.equal(sandboxBlocker(host(1000, { [apparmor]: "0" })), undefined);
});

test("explainLaunchFailure names the cause and the opt-out, keeping the original error", () => {
  const original = new Error("Target page, context or browser has been closed");
  assert.equal(explainLaunchFailure(original, host(1000)), original);
  const explained = explainLaunchFailure(original, host(0));
  assert.ok(explained instanceof Error);
  assert.match(explained.message, /runs as root.*`sandbox: false`/);
  assert.equal(explained.cause, original);
});
