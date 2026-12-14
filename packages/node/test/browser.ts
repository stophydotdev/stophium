import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { chromium as patchright } from "patchright-core";
import { chromium as playwright } from "playwright-core";

const [, , executablePath, driver = "playwright", count = "10", width = "2"] = process.argv;
assert(executablePath, "usage: node browser.ts CHROME [playwright|patchright] [cycles] [concurrency]");
assert(driver === "playwright" || driver === "patchright");
const cycles = Number(count);
const concurrency = Number(width);
assert(Number.isSafeInteger(cycles) && cycles > 0);
assert(Number.isSafeInteger(concurrency) && concurrency > 0 && concurrency <= 64);

type Measurement =
  | { kind: "launch"; driver: typeof driver; version: string; launchMs: number }
  | { kind: "sample"; completed: number; pssKiB: number }
  | { kind: "complete"; cycles: number; concurrency: number; perSecond: number; p50Ms: number; p95Ms: number };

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
const browser = await ({ playwright, patchright })[driver].launch({ executablePath });

async function cycle(index: number): Promise<number> {
  const start = performance.now();
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    await page.route("**/*", route => route.fulfill({ contentType: "text/html", body: html }));
    await page.goto("http://127.0.0.1/fixture");
    assert.equal(await page.title(), JSON.stringify(["", null]));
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
  const session = await browser.newBrowserCDPSession();
  const durations: number[] = [];
  let elapsed = 0;
  while (durations.length < cycles) {
    const length = Math.min(concurrency, cycles - durations.length);
    const start = performance.now();
    durations.push(...await Promise.all(Array.from({ length }, (_, index) => cycle(durations.length + index))));
    elapsed += performance.now() - start;
    assert.equal(browser.contexts().length, 0);
    const { processInfo } = await session.send("SystemInfo.getProcessInfo");
    const memory = processInfo.map(({ id }) => {
      const rollup = readFileSync(`/proc/${id}/smaps_rollup`, "utf8");
      return Number(/^Pss:\s+(\d+)/m.exec(rollup)?.[1]);
    });
    const pssKiB = memory.reduce((total, size) => total + size, 0);
    assert(pssKiB > 0, "missing process memory");
    report({ kind: "sample", completed: durations.length, pssKiB });
  }
  durations.sort((left, right) => left - right);
  function percentile(fraction: number) {
    const value = durations[Math.ceil(cycles * fraction) - 1];
    assert(value !== undefined);
    return value;
  }
  report({ kind: "complete", cycles, concurrency, perSecond: cycles * 1000 / elapsed,
    p50Ms: percentile(0.5), p95Ms: percentile(0.95) });
} finally {
  await browser.close();
}
