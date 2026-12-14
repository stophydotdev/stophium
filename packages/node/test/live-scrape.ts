import { createHash } from "node:crypto";
import { setTimeout as delay } from "node:timers/promises";

import type { start } from "./drivers.ts";

type Browser = Awaited<ReturnType<typeof start>>;

type Result = { status: number; error: string } |
  { status: number; title: string; chars: number; excerpt: string; digest: string };

export async function scrape(browser: Browser, url: string, expected: string, textOnly = false): Promise<Result> {
  const context = await browser.newContext({ locale: "en-US" });
  let status = 0;
  try {
    if (textOnly) {
      await context.route("**/*", route => ["image", "font", "media"].includes(route.request().resourceType())
        ? route.abort() : route.continue());
    }
    const page = await context.newPage();
    const response = await page.goto(url, { waitUntil: "domcontentloaded", timeout: 15000 });
    status = response?.status() ?? 0;
    if (response?.headers()["cf-mitigated"] === "challenge") return { status, error: "challenge" };
    if (!response?.ok()) return { status, error: "http" };
    const deadline = performance.now() + 3000;
    const body = page.locator("body");
    do {
      const text = (await body.innerText({ timeout: 3000 })).replace(/\s+/g, " ").trim();
      const title = await page.title();
      if (/^(just a moment|security check|human verification|verify you are human)[.!…]*$/i.test(title.trim()) &&
          /verify (that )?you( are|'re) (a )?human|checking your browser|enable javascript and cookies to continue/i.test(text)) {
        return { status, error: "challenge" };
      }
      const index = text.toLowerCase().indexOf(expected.toLowerCase());
      if (index >= 0 && text.length >= 200) {
        const excerpt = text.slice(index, index + 160);
        return { status, title, chars: text.length, excerpt,
          digest: createHash("sha256").update(text).digest("hex") };
      }
      await delay(100);
    } while (performance.now() < deadline);
    return { status, error: "content" };
  } catch (error) {
    if (!(error instanceof Error)) throw error;
    return { status, error: error.message.match(/net::\w+/)?.[0] ?? error.name };
  } finally {
    await context.close();
  }
}
