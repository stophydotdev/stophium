import assert from "node:assert/strict";
import { test } from "node:test";

import { publicPages } from "./public-pages.ts";
import { permission, robots, userAgent } from "./public-policy.ts";

const target = "https://example.org/docs/intro";

test("the public benchmark uses 100 distinct HTTPS hosts with expected phrases", () => {
  assert.equal(publicPages.length, 100);
  const hosts = publicPages.map(([url, phrase]) => {
    const page = new URL(url);
    assert.equal(page.protocol, "https:");
    assert.equal(page.href, url);
    assert(phrase.trim());
    return page.hostname;
  });
  assert.equal(new Set(hosts).size, 100);
});

test("honor grouped agents, exceptions, wildcards, path endings and crawl delays", () => {
  const policy = robots(`
    User-agent: *
    User-agent: SomeoneElse
    Disallow: /docs/
    Allow: /docs/intro$
    Disallow: /*.pdf$
    Disallow: /%7eprivate
    Crawl-delay: 2.5 # seconds
    User-agent: Other
    Disallow: /
  `, target);
  assert("waitMs" in policy);
  assert.equal(policy.waitMs, 2500);
  assert.equal(policy.allows(target), true);
  assert.equal(policy.allows(target + "/next"), false);
  assert.equal(policy.allows("https://example.org/report.pdf"), false);
  assert.equal(policy.allows("https://example.org/report.pdf.html"), true);
  assert.equal(policy.allows("https://example.org/~private"), false);
  assert.equal(policy.allows("https://other.example.org/"), false);
});

test("a wildcard exception cannot override restrictions on this benchmark", () => {
  const rules = "User-agent: *\nAllow: /docs/intro\nUser-agent: stophiumbench\nDisallow: /";
  assert.deepEqual(robots(rules, target), { skip: "robots-disallow" });
  assert.deepEqual(robots("User-agent: *\nCrawl-delay: 60", target), { skip: "robots-delay" });
});

test("robots requests identify the benchmark and fail closed on denials, retry hints or network errors", async () => {
  const reader = (status: number, headers = {}) => async (input: Parameters<typeof fetch>[0], init?: RequestInit) => {
    assert.equal(String(input), "https://example.org/robots.txt");
    assert.equal(init?.redirect, "manual");
    assert.equal(new Headers(init?.headers).get("user-agent"), userAgent);
    return new Response("", { status, headers });
  };
  assert("waitMs" in await permission(target, reader(404)));
  for (const status of [301, 401, 403, 429, 500, 503]) {
    assert.deepEqual(await permission(target, reader(status)), { skip: `robots-${status}` });
  }
  assert.deepEqual(await permission(target, reader(200, { "retry-after": "5" })), { skip: "robots-retry-after" });
  assert.deepEqual(await permission(target, reader(200, { "content-type": "text/html" })), { skip: "robots-html" });
  assert.deepEqual(await permission(target, async () => { throw new Error("offline"); }), { skip: "robots-unavailable" });
});
