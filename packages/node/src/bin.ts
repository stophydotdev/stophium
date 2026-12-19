#!/usr/bin/env node
import { spawnSync } from "node:child_process";

import { bundledCli } from "./cli.ts";

const cli = process.env["STOPHIUM_BIN"] || bundledCli();
if (cli === undefined) {
  process.stderr.write(
    `stophium: no CLI for ${process.platform}-${process.arch}. Install stophium where npm can add stophium-cli-${process.platform}-${process.arch}, or set STOPHIUM_BIN.\n`,
  );
  process.exitCode = 1;
} else {
  const run = spawnSync(cli, process.argv.slice(2), { stdio: "inherit" });
  if (run.error !== undefined) {
    process.stderr.write(`stophium: ${cli}: ${run.error.message}\n`);
  }
  process.exitCode = run.status ?? 1;
}
