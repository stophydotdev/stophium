import { createRequire } from "node:module";

/** Where to look for the CLI. Both default to this process and this package. */
export interface CliLookup {
  env?: NodeJS.ProcessEnv;
  /** The file to resolve the platform package from. */
  from?: string;
}

/**
 * The `stophium` CLI from this platform's `stophium-cli-<platform>-<arch>` package, which npm
 * installs as an optional dependency. Its `os` and `cpu` fields match `process.platform` and
 * `process.arch`, so npm installs only the one for this machine.
 */
export function bundledCli(from: string = import.meta.url): string | undefined {
  const binary = process.platform === "win32" ? "stophium.exe" : "stophium";
  try {
    return createRequire(from).resolve(`stophium-cli-${process.platform}-${process.arch}/bin/${binary}`);
  } catch {
    return undefined;
  }
}

/** The `stophium` CLI: `STOPHIUM_BIN`, else the bundled one, else `stophium` on `PATH`. */
export function cliPath({ env = process.env, from = import.meta.url }: CliLookup = {}): string {
  return env["STOPHIUM_BIN"] || bundledCli(from) || "stophium";
}
