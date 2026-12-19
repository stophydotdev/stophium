import { readFileSync } from "node:fs";

/** What `sandboxBlocker` reads from the host, so tests can stand in for it. */
export interface Host {
  platform: NodeJS.Platform;
  uid: number | undefined;
  /** The trimmed contents of a file, or `undefined` when it cannot be read. */
  read(path: string): string | undefined;
}

const realHost = (): Host => ({
  platform: process.platform,
  uid: process.getuid?.(),
  read: (path) => {
    try {
      return readFileSync(path, "utf8").trim();
    } catch {
      return undefined;
    }
  },
});

/** Why Chromium's sandbox cannot start on this host, or `undefined` when nothing stops it. */
export function sandboxBlocker(host: Host = realHost()): string | undefined {
  if (host.platform !== "linux") return undefined;
  if (host.uid === 0) return "this process runs as root, and Chromium refuses to sandbox a root browser";
  if (host.read("/proc/sys/kernel/unprivileged_userns_clone") === "0") {
    return "unprivileged user namespaces are off (kernel.unprivileged_userns_clone = 0)";
  }
  if (host.read("/proc/sys/user/max_user_namespaces") === "0") {
    return "user namespaces are off (user.max_user_namespaces = 0)";
  }
  if (host.read("/proc/sys/kernel/apparmor_restrict_unprivileged_userns") === "1") {
    return "AppArmor blocks unprivileged user namespaces (kernel.apparmor_restrict_unprivileged_userns = 1)";
  }
  return undefined;
}

/** Explains a failed sandboxed launch when the host stops the sandbox, else returns `error` unchanged. */
export function explainLaunchFailure(error: unknown, host: Host = realHost()): unknown {
  const blocker = sandboxBlocker(host);
  if (blocker === undefined) return error;
  return new Error(
    `Chromium could not start its sandbox: ${blocker}. Run as a non-root user with user namespaces ` +
      "enabled, or pass `sandbox: false` to launch without the sandbox.",
    { cause: error },
  );
}
