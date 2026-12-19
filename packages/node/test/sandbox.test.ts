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

test("explainLaunchFailure leaves a failure that is not about the sandbox alone, even as root", () => {
  const missing = new Error("Failed to launch: Error: spawn /opt/stophium/chrome ENOENT");
  assert.equal(explainLaunchFailure(missing, host(0)), missing);
  const closed = "Target page, context or browser has been closed";
  assert.equal(explainLaunchFailure(closed, host(0)), closed);
});

test("explainLaunchFailure turns Chromium's sandbox errors into the cause and the opt-out", () => {
  const sandbox = [
    "[1:1:ERROR:zygote_host_impl_linux.cc(100)] Running as root without --no-sandbox is not supported. See https://crbug.com/638180.",
    "[1:1:FATAL:zygote_host_impl_linux.cc(127)] No usable sandbox! Update your kernel",
    "The SUID sandbox helper binary was found, but is not configured correctly.",
    "The SUID sandbox helper binary is missing: /opt/stophium/chrome-sandbox Aborting now.",
    "Failed to move to new namespace: PID namespaces supported, Network namespace supported",
  ];
  for (const text of sandbox) {
    const original = new Error(`browserType.launch: Target page, context or browser has been closed\nBrowser logs:\n${text}`);
    const explained = explainLaunchFailure(original, host(0));
    assert.ok(explained instanceof Error, text);
    assert.match(explained.message, /could not start its sandbox: this process runs as root.*`sandbox: false`/);
    assert.equal(explained.cause, original);
    const unknown = explainLaunchFailure(original, host(1000));
    assert.ok(unknown instanceof Error, text);
    assert.match(unknown.message, /^Chromium could not start its sandbox\. Run as a non-root user/);
  }
});
