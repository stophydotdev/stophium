import { chromium } from "playwright-core";
import type { LaunchOptions as PlaywrightLaunchOptions } from "playwright-core";
import { playwrightBrowserPool } from "crawlee";
import type { PlaywrightBrowserPool } from "crawlee";

import { launchArgs } from "./index.ts";
import type { LaunchOptions } from "./index.ts";

/**
 * What `PlaywrightCrawler` needs to run on stophium: a browser pool.
 *
 * Crawlee does not tear down a pool you hand it, so call `await browserPool.destroy()` after
 * `crawler.run()`.
 *
 * Crawlee's JavaScript fingerprint injection is off, because stophium's personas live in C++.
 * Crawlee's other additions to the launch are removed too: the `--user-agent` it adds in headless
 * mode and the `--disable-blink-features=AutomationControlled` flag. A `--user-agent` or flag you
 * pass in `args` stays. Not turned off: Crawlee still launches Playwright's persistent context and
 * routes it through a local proxy, as it does for every browser.
 */
export interface StophiumCrawleeOptions {
  browserPool: PlaywrightBrowserPool;
}

/** Builds the `PlaywrightCrawler` options that run it on stophium with the given identity. */
export async function crawleeOptions(options: LaunchOptions = {}): Promise<StophiumCrawleeOptions> {
  const stophium = await launchArgs(options);
  const { chrome, persona, seed, timezone, webrtcIp, ...playwright } = options;
  const args = [...stophium.args, ...(playwright.args ?? [])];
  return {
    browserPool: playwrightBrowserPool({
      useFingerprints: false,
      launchContext: {
        launcher: withoutCrawleeArgs(args),
        launchOptions: {
          ...playwright,
          executablePath: stophium.executablePath,
          args,
          env: { ...process.env, ...playwright.env, ...stophium.env },
        },
      },
    }),
  };
}

function withoutCrawleeArgs(ownArgs: string[]): typeof chromium {
  const clean = <T extends PlaywrightLaunchOptions>(options: T | undefined): T | undefined =>
    options?.args === undefined
      ? options
      : { ...options, args: options.args.filter((arg) => ownArgs.includes(arg) || !isCrawleeArg(arg)) };
  return new Proxy(chromium, {
    get(browserType, key) {
      if (key === "launch") return (options?: PlaywrightLaunchOptions) => browserType.launch(clean(options));
      if (key === "launchPersistentContext") {
        return (userDataDir: string, options?: Parameters<typeof browserType.launchPersistentContext>[1]) =>
          browserType.launchPersistentContext(userDataDir, clean(options));
      }
      return Reflect.get(browserType, key);
    },
  });
}

function isCrawleeArg(arg: string): boolean {
  return arg.startsWith("--user-agent=") || arg === "--disable-blink-features=AutomationControlled";
}
