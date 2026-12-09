import { execFile } from "node:child_process";
import { promisify } from "node:util";

import { chromium } from "playwright-core";
import type { Browser, LaunchOptions as PlaywrightLaunchOptions } from "playwright-core";

import { cliPath } from "./cli.ts";

const run = promisify(execFile);

/** Who the browser claims to be. Every field is optional. */
export interface Identity {
  /** The stophium Chromium binary. Defaults to `STOPHIUM_CHROME`, else the build `stophium install` downloaded. */
  chrome?: string;
  /** The OS to look like, taken from a real device captured on it. The host's own OS shows when left out. */
  os?: "windows" | "macos" | "linux";
  /** The browser to look like. Defaults to `chrome`; the others need a later stophium build. */
  browser?: "chrome" | "edge" | "brave" | "helium";
  /** One captured device record to look like. Overrides `os`. */
  device?: string;
  /** Seed for canvas, audio and WebGL readback noise. Random when left out. */
  seed?: number;
  /** IANA time zone, such as `America/New_York`. Match it to your proxy's exit. */
  timezone?: string;
  /** Public IP that WebRTC reports. Match it to your proxy's exit. */
  webrtcIp?: string;
  /**
   * What the browser blocks, such as `["ads", "trackers"]`. Besides `ads`, `trackers` and
   * `annoyances` (filter lists) and `fast` (those plus images, fonts and media), it takes
   * resource types such as `images`, `fonts`, `media` and `xhr`; `stophium args --help` lists
   * them all. `stylesheets` and `scripts` change what pages show, and a site can detect that.
   * Blocking happens inside the stophium browser: stock Chromium ignores it.
   */
  block?: string[];
  /** Extra filter lines in Adblock Plus syntax, such as `||ads.example^`, blocked on top of `block`. */
  rules?: string[];
  /** A file of filter lines in the same syntax as `rules`. */
  rulesFile?: string;
}

/** What Playwright's `chromium.launch()` needs to start stophium. */
export interface LaunchArgs {
  executablePath: string;
  args: string[];
  env: Record<string, string>;
  /** Playwright default switches that change what a page can observe. */
  ignoreDefaultArgs: string[];
}

/** An identity plus Playwright's own launch options, such as `headless` or `proxy`. The binary comes from `chrome`. */
export type LaunchOptions = Identity & Omit<PlaywrightLaunchOptions, "executablePath">;

/** Asks the `stophium` CLI for the binary, switches and environment of an identity. The CLI is `STOPHIUM_BIN`, else the one npm installed with this package, else `stophium` on `PATH`. */
export async function launchArgs(identity: Identity = {}): Promise<LaunchArgs> {
  const flags: string[] = ["args"];
  if (identity.chrome !== undefined) flags.push("--chrome", identity.chrome);
  if (identity.os !== undefined) flags.push("--os", identity.os);
  if (identity.browser !== undefined) flags.push("--browser", identity.browser);
  if (identity.device !== undefined) flags.push("--device", identity.device);
  if (identity.seed !== undefined) flags.push("--seed", String(identity.seed));
  if (identity.timezone !== undefined) flags.push("--timezone", identity.timezone);
  if (identity.webrtcIp !== undefined) flags.push("--webrtc-ip", identity.webrtcIp);
  if (identity.block?.length) flags.push("--block", identity.block.join(","));
  for (const rule of identity.rules ?? []) flags.push(`--rules=${rule}`);
  if (identity.rulesFile !== undefined) flags.push(`--rules-file=${identity.rulesFile}`);
  const { stdout } = await run(cliPath(), flags);
  return parseLaunchArgs(stdout);
}

/** Starts stophium through Playwright and returns a normal Playwright `Browser`. */
export async function launch(options: LaunchOptions = {}): Promise<Browser> {
  const stophium = await launchArgs(options);
  const { chrome, os, browser, device, seed, timezone, webrtcIp, block, rules, rulesFile, ...playwright } = options;
  return chromium.launch({
    ...playwright,
    executablePath: stophium.executablePath,
    args: [...stophium.args, ...(playwright.args ?? [])],
    env: { ...process.env, ...playwright.env, ...stophium.env },
    ignoreDefaultArgs:
      playwright.ignoreDefaultArgs === true
        ? true
        : [...stophium.ignoreDefaultArgs, ...(playwright.ignoreDefaultArgs || [])],
  });
}

function parseLaunchArgs(stdout: string): LaunchArgs {
  const parsed: unknown = JSON.parse(stdout);
  if (
    typeof parsed === "object" &&
    parsed !== null &&
    "executablePath" in parsed &&
    typeof parsed.executablePath === "string" &&
    "args" in parsed &&
    Array.isArray(parsed.args) &&
    parsed.args.every((arg): arg is string => typeof arg === "string") &&
    "env" in parsed &&
    typeof parsed.env === "object" &&
    parsed.env !== null &&
    !Array.isArray(parsed.env) &&
    "ignoreDefaultArgs" in parsed &&
    Array.isArray(parsed.ignoreDefaultArgs) &&
    parsed.ignoreDefaultArgs.every((arg): arg is string => typeof arg === "string")
  ) {
    const entries = Object.entries(parsed.env);
    if (entries.every((entry): entry is [string, string] => typeof entry[1] === "string")) {
      return {
        executablePath: parsed.executablePath,
        args: parsed.args,
        env: Object.fromEntries(entries),
        ignoreDefaultArgs: parsed.ignoreDefaultArgs,
      };
    }
  }
  throw new Error(`stophium args printed unexpected output: ${stdout.slice(0, 200)}`);
}
