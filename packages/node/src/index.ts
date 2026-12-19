import { execFile } from "node:child_process";
import { promisify } from "node:util";

import { chromium } from "playwright-core";
import type { Browser, LaunchOptions as PlaywrightLaunchOptions } from "playwright-core";

import { cliPath } from "./cli.ts";
import { explainLaunchFailure } from "./sandbox.ts";

/** Downloads and verifies the pinned browser if missing, then returns its executable path. */
export async function install(): Promise<string> {
  const { stdout } = await promisify(execFile)(cliPath(), ["install"]);
  const chrome = stdout.trimEnd();
  if (!chrome) throw new Error("stophium install returned no browser path");
  return chrome;
}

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

/** Whether Chromium runs with its sandbox. */
export interface Sandbox {
  /**
   * Defaults to `true`. Playwright turns Chromium's sandbox off unless asked, so stophium asks.
   * The sandbox needs a non-root user and, on Linux, unprivileged user namespaces; `false`
   * runs without it, so a compromised page runs with this process's rights.
   */
  sandbox?: boolean;
}

/** What Playwright's `chromium.launch()` needs to start stophium. */
export interface LaunchArgs {
  executablePath: string;
  args: string[];
  env: Record<string, string>;
  /** Playwright default switches that change what a page can observe. */
  ignoreDefaultArgs: string[];
  /** Playwright's switch for Chromium's sandbox, from `sandbox`. */
  chromiumSandbox: boolean;
}

/**
 * An identity plus Playwright's own launch options, such as `headless` or `proxy`. The binary
 * comes from `chrome` and the sandbox from `sandbox`.
 */
export type LaunchOptions = Identity & Sandbox & Omit<PlaywrightLaunchOptions, "executablePath" | "chromiumSandbox">;

/**
 * Asks the `stophium` CLI for the binary, switches and environment of an identity. The CLI is
 * `STOPHIUM_BIN`, else the one npm installed with this package, else `stophium` on `PATH`. Each
 * value goes as `--flag=value`, so none passes for a flag.
 */
export async function launchArgs(identity: Identity & Sandbox = {}): Promise<LaunchArgs> {
  const { chrome, os, browser, device, seed, timezone, webrtcIp, block, rules, rulesFile, sandbox = true } = identity;
  const given = { chrome, os, browser, device, seed, timezone, webrtcIp, block, rules, rulesFile };
  const flags = Object.entries(given).flatMap(([name, value]) =>
    [value ?? []].flat().map((item) => `--${name.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}=${item}`),
  );
  const { stdout } = await promisify(execFile)(cliPath(), ["args", ...flags]);
  const { executablePath, args, env, ignoreDefaultArgs }: Record<string, unknown> = Object(JSON.parse(stdout));
  if (typeof executablePath === "string" && isStrings(args) && isEnv(env) && isStrings(ignoreDefaultArgs)) {
    return { executablePath, args, env, ignoreDefaultArgs, chromiumSandbox: sandbox };
  }
  throw new Error(`stophium args printed unexpected output: ${stdout.slice(0, 200)}`);
}

/**
 * Starts stophium through Playwright and returns a normal Playwright `Browser`. When Chromium
 * reports that its sandbox could not start, the error names the `sandbox: false` opt-out and
 * what on this host stops the sandbox, such as running as root or user namespaces being off.
 */
export async function launch(options: LaunchOptions = {}): Promise<Browser> {
  const stophium = await launchArgs(options);
  const { chrome, os, browser, device, seed, timezone, webrtcIp, block, rules, rulesFile, sandbox, ...playwright } =
    options;
  const ignored = playwright.ignoreDefaultArgs;
  try {
    return await chromium.launch({
      ...playwright,
      executablePath: stophium.executablePath,
      args: [...stophium.args, ...(playwright.args ?? [])],
      env: { ...process.env, ...playwright.env, ...stophium.env },
      ignoreDefaultArgs: ignored === true || [...stophium.ignoreDefaultArgs, ...(ignored || [])],
      chromiumSandbox: stophium.chromiumSandbox,
    });
  } catch (error) {
    throw stophium.chromiumSandbox ? explainLaunchFailure(error) : error;
  }
}

const isStrings = (value: unknown): value is string[] =>
  Array.isArray(value) && value.every((item) => typeof item === "string");

const isEnv = (value: unknown): value is Record<string, string> =>
  typeof value === "object" && value !== null && !Array.isArray(value) && isStrings(Object.values(value));

export { readDocument, type DocumentResult } from "./document.ts";
