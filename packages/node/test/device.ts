import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

function observed(): Record<string, Record<string, unknown>> {
  return {
    navigator: {
      hardwareConcurrency: navigator.hardwareConcurrency,
      maxTouchPoints: navigator.maxTouchPoints,
      deviceMemory: "deviceMemory" in navigator ? navigator.deviceMemory : null,
    },
    screen: {
      width: screen.width, height: screen.height,
      availWidth: screen.availWidth, availHeight: screen.availHeight,
      availLeft: "availLeft" in screen ? screen.availLeft : 0,
      availTop: "availTop" in screen ? screen.availTop : 0,
      colorDepth: screen.colorDepth, pixelDepth: screen.pixelDepth,
      devicePixelRatio: window.devicePixelRatio,
    },
  };
}

/** Compare only supplied fields and never report the device values. */
export function compareDevice(record: unknown, actual: ReturnType<typeof observed>): string[] {
  assert(record && typeof record === "object" && "id" in record && typeof record.id === "string" && record.id);
  const mismatches: string[] = [];
  let checked = 0;
  for (const [section, values] of Object.entries(actual)) {
    const expected: unknown = Reflect.get(record, section);
    if (expected === undefined) continue;
    assert(expected && typeof expected === "object");
    for (const [key, value] of Object.entries(values)) {
      if (!Object.hasOwn(expected, key)) continue;
      checked++;
      const reference: unknown = Reflect.get(expected, key);
      if (typeof reference !== "number" || reference !== value) mismatches.push(`${section}.${key}`);
    }
  }
  assert(checked > 0, "record has no supported navigator or screen fields");
  return mismatches;
}

if (import.meta.main) {
  const [, , chrome, path] = process.argv;
  assert(chrome && path, "usage: node device.ts STOPHIUM_CHROME RECORD");
  const record: unknown = JSON.parse(readFileSync(path, "utf8"));
  const { launch } = await import("../src/index.ts");
  const browser = await launch({ chrome, device: path });
  try {
    const page = await browser.newPage({ viewport: null });
    await page.route("**/*", route => route.fulfill({ contentType: "text/html", body: "<title>device</title>" }));
    await page.goto("http://127.0.0.1/fixture");
    const mismatches = new Set(compareDevice(record, await page.evaluate(observed)));
    await page.reload();
    for (const field of compareDevice(record, await page.evaluate(observed))) mismatches.add(field);
    console.log(JSON.stringify({ version: browser.version(), mismatches: [...mismatches] }));
    if (mismatches.size) process.exitCode = 1;
  } finally {
    await browser.close();
  }
}
