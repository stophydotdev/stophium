import assert from "node:assert/strict";
import { browserKiB } from "./memory.ts";
import { launch } from "../src/index.ts";
import { chromium as patchright } from "patchright-core";
import { firefox } from "camoufox-driver";
import { chromium as playwright } from "playwright-core";

const [, , executablePath, driver = "playwright", count = "10", width = "2"] = process.argv;
assert(executablePath, "usage: node browser.ts CHROME [playwright|patchright|camoufox|stophium] [cycles] [concurrency]");
assert(driver === "playwright" || driver === "patchright" || driver === "camoufox" || driver === "stophium");
const cycles = Number(count);
const concurrency = Number(width);
assert(Number.isSafeInteger(cycles) && cycles > 0);
assert(Number.isSafeInteger(concurrency) && concurrency > 0 && concurrency <= 64);

type Measurement =
  | { kind: "launch"; driver: typeof driver; version: string; launchMs: number }
  | { kind: "sample"; completed: number; pssKiB: number }
  | { kind: "loaded"; contexts: number; pssKiB: number }
  | { kind: "complete"; cycles: number; passed: number; concurrency: number; perSecond: number; p50Ms: number; p95Ms: number };

function report(result: Measurement) {
  process.stdout.write(`${JSON.stringify(result)}\n`);
}

const html = `<input><button>Save</button><output></output><script>
document.title = JSON.stringify([document.cookie, localStorage.getItem('marker')]);
document.querySelector('button').onclick = () => {
  const value = document.querySelector('input').value;
  localStorage.setItem('marker', value);
  document.cookie = 'marker=' + value;
  document.querySelector('output').textContent = value;
};</script>`;

const started = performance.now();
const browser = driver === "stophium" ? await launch({ chrome: executablePath })
  : await ({ playwright, patchright, camoufox: firefox })[driver].launch({ executablePath });

async function fixture(context: Awaited<ReturnType<typeof browser.newContext>>) {
  const page = await context.newPage();
  await page.route("**/*", route => route.fulfill({ contentType: "text/html", body: html }));
  await page.goto("http://127.0.0.1/fixture");
  assert.equal(await page.title(), JSON.stringify(["", null]));
  return page;
}

async function cycle(index: number): Promise<number> {
  const start = performance.now();
  const context = await browser.newContext();
  try {
    const page = await fixture(context);
    const marker = `cycle-${index}`;
    await page.fill("input", marker);
    await page.click("button");
    assert.equal(await page.textContent("output"), marker);
    await page.reload();
    assert.equal(await page.title(), JSON.stringify([`marker=${marker}`, marker]));
  } finally {
    await context.close();
  }
  return performance.now() - start;
}

try {
  report({ kind: "launch", driver, version: browser.version(), launchMs: performance.now() - started });
  const contexts = await Promise.all(Array.from({ length: Math.min(concurrency, cycles) }, async () => {
    const context = await browser.newContext();
    await fixture(context);
    return context;
  }));
  report({ kind: "loaded", contexts: contexts.length, pssKiB: browserKiB() });
  await Promise.all(contexts.map(context => context.close()));
  const durations: number[] = [];
  let elapsed = 0;
  for (let offset = 0; offset < cycles; offset += concurrency) {
    const length = Math.min(concurrency, cycles - offset);
    const start = performance.now();
    const batch = await Promise.allSettled(Array.from({ length }, (_, index) => cycle(offset + index)));
    elapsed += performance.now() - start;
    for (const result of batch) {
      if (result.status === "fulfilled") durations.push(result.value);
      else {
        if (!process.exitCode) console.error(result.reason);
        process.exitCode = 1;
      }
    }
    assert.equal(browser.contexts().length, 0);
    report({ kind: "sample", completed: offset + length, pssKiB: browserKiB() });
  }
  assert(durations.length, "no successful cycles");
  durations.sort((left, right) => left - right);
  function percentile(fraction: number) {
    const value = durations[Math.ceil(durations.length * fraction) - 1];
    assert(value !== undefined);
    return value;
  }
  report({ kind: "complete", cycles, passed: durations.length, concurrency, perSecond: durations.length * 1000 / elapsed,
    p50Ms: percentile(0.5), p95Ms: percentile(0.95) });
} finally {
  await browser.close();
}
