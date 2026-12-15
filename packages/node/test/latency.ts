import assert from "node:assert/strict";
import { statSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { chromium as patchright } from "patchright-core";

import { launch, readDocument } from "../src/index.ts";
import { validate } from "./validate.ts";
import { publicPages } from "./public-pages.ts";
import { permission, userAgent } from "./public-policy.ts";
import { replay } from "./replay.ts";

const [, , candidate, stock, flag] = process.argv;
assert(!flag || flag === "--replay", "expected --replay");
assert(candidate && stock, "usage: node latency.ts STOPHIUM_CHROME CHROME");
const left = statSync(candidate, { bigint: true });
const right = statSync(stock, { bigint: true });
assert(left.dev !== right.dev || left.ino !== right.ino, "supply separate browser binaries");

const rounds = 6;
const width = flag ? 1 : 6;
const sites = publicPages.map(([url, expected], index) => ({ index, url, expected }));
const permissions = new Map<string, Awaited<ReturnType<typeof permission>>>();
const stopped = new Map<string, string>();
const drivers = new Map<string, Parameters<typeof readDocument>[0]>();

function report(row: object) {
  console.log(JSON.stringify(row));
}

async function live(url: string) {
  const policy = permissions.get(url) ?? await permission(url);
  permissions.set(url, policy);
  if ("skip" in policy) return policy;
  return { url, waitMs: policy.waitMs };
}

async function visit({ url, expected, index }: typeof sites[number], round: number, mirror: Awaited<ReturnType<typeof replay>> | undefined) {
  const target = mirror?.target(index) ?? await live(url);
  const order = Array.from(drivers);
  if ((index + round) % 2) order.reverse();
  for (const [name, browser] of order) {
    const key = { round, name, url };
    const reason = stopped.get(url);
    if ("skip" in target || reason) {
      report({ ...key, kind: "skip", reason: "skip" in target ? target.skip : reason });
      continue;
    }
    if (target.waitMs) await delay(target.waitMs);
    const started = performance.now();
    const timing = () => ({ ...key, kind: "result", ms: performance.now() - started });
    try {
      const doc = await readDocument(browser, target.url, userAgent);
      const result = "error" in doc ? doc : validate(doc.status, doc.title, doc.text.replace(/\s+/g, " ").trim(), expected);
      if ("error" in result) {
        report({ ...timing(), ...result });
        if (result.error !== "content") stopped.set(url, result.error);
      } else {
        const { chars, digest, status } = result;
        report({ ...timing(), status, chars, digest });
      }
    } catch (error) {
      if (!(error instanceof Error)) throw error;
      stopped.set(url, error.name);
      report({ ...timing(), error: error.name });
    }
  }
}

const stophium = await launch({ chrome: candidate });
try {
  const reference = await patchright.launch({ executablePath: stock });
  try {
    drivers.set("stophium", stophium);
    drivers.set("patchright", reference);
    const mirror = flag ? await replay(sites.map(site => site.url)) : undefined;
    try {
      report({ kind: "start", mode: mirror ? "replay" : "live", stophium: stophium.version(), patchright: reference.version(),
        sites: sites.length, rounds, width, userAgent });
      for (let round = 0; round < rounds; round++) {
        const queue = sites.values();
        await Promise.all(Array.from({ length: width }, async () => {
          for (const site of queue) await visit(site, round, mirror);
        }));
      }
    } finally {
      mirror?.close();
    }
  } finally {
    await reference.close();
  }
} finally {
  await stophium.close();
}
