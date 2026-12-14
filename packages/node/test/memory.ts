import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";

function whileAlive<T>(read: () => T): T | undefined {
  try {
    return read();
  } catch (error) {
    if (error instanceof Error && "code" in error &&
        (error.code === "ENOENT" || error.code === "ESRCH")) return undefined;
    throw error;
  }
}

/** Linux proportional set size of the benchmark's children, excluding Node. */
export function browserKiB(): number {
  const pending = new Set([process.pid]);
  let total = 0;
  for (const pid of pending) {
    const root = `/proc/${pid}`;
    if (pid !== process.pid) {
      const rollup = whileAlive(() => readFileSync(`${root}/smaps_rollup`, "utf8"));
      if (rollup === undefined) continue;
      const pss = /^Pss:\s+(\d+)/m.exec(rollup);
      assert(pss, "missing PSS");
      total += Number(pss[1]);
    }
    for (const tid of whileAlive(() => readdirSync(`${root}/task`)) ?? []) {
      const children = whileAlive(() => readFileSync(`${root}/task/${tid}/children`, "utf8"));
      for (const child of children?.match(/\d+/g) ?? []) pending.add(Number(child));
    }
  }
  assert(total > 0, "missing browser process memory");
  return total;
}
