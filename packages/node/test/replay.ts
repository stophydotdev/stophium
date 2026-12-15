import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { setTimeout as delay } from "node:timers/promises";

import { permission, userAgent } from "./public-policy.ts";

type Document = { status: number; type: string; body: Buffer } | { skip: string };

async function collect(url: string): Promise<Document> {
  const policy = await permission(url);
  if ("skip" in policy) return policy;
  await delay(policy.waitMs);
  try {
    const response = await fetch(url, {
      headers: { "User-Agent": userAgent, Accept: "text/html" },
      redirect: "manual", signal: AbortSignal.timeout(12000),
    });
    try {
      if (response.headers.has("retry-after")) return { skip: "retry-after" };
      if (response.headers.get("cf-mitigated") === "challenge") return { skip: "challenge" };
      if (!response.ok) return { skip: `http-${response.status}` };
      const type = response.headers.get("content-type") ?? "";
      if (!/^text\/html\s*(;|$)/i.test(type)) return { skip: "content-type" };
      return { status: response.status, type, body: Buffer.from(await response.arrayBuffer()) };
    } finally {
      if (!response.bodyUsed) await response.body?.cancel();
    }
  } catch {
    return { skip: "unavailable" };
  }
}

/** Serve identical bytes to each driver without storing public page content on disk. */
export async function replay(urls: string[]): Promise<{
  target(index: number): { url: string; waitMs: number } | { skip: string };
  close(): void;
}> {
  const documents = new Map<string, Document>();
  const queue = urls.entries();
  await Promise.all(Array.from({ length: 6 }, async () => {
    for (const [index, url] of queue) documents.set("/" + index, await collect(url));
  }));
  const server = createServer((request, response) => {
    const doc = documents.get(request.url ?? "");
    if (!doc || "skip" in doc) return response.writeHead(404).end();
    return response.writeHead(doc.status, { "content-type": doc.type, "cache-control": "no-store" }).end(doc.body);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert(address && typeof address !== "string");
  return {
    target(index: number) {
      const doc = documents.get("/" + index);
      assert(doc);
      if ("skip" in doc) return doc;
      return { url: `http://127.0.0.1:${address.port}/${index}`, waitMs: 0 };
    },
    close() { server.close(); },
  };
}
