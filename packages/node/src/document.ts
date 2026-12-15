import type { APIRequestContext, BrowserContextOptions } from "playwright-core";

interface DocumentBrowser {
  newContext(options: BrowserContextOptions): Promise<{
    request: Pick<APIRequestContext, "get">;
    newPage(): Promise<{
      goto(url: string, options: { waitUntil: "domcontentloaded"; timeout: number }): Promise<unknown>;
      url(): string;
      evaluate<T>(read: () => T): Promise<T>;
    }>;
    route(pattern: string, handle: (route: {
      abort(): Promise<void>;
      fulfill(options: { status: number; body: Buffer; contentType: string; headers: Record<string, string> }): Promise<void>;
      request(): { url(): string; isNavigationRequest(): boolean };
    }) => Promise<void>): Promise<unknown>;
    close(): Promise<void>;
  }>;
}

/** A static HTML response, or the reason it could not be read. Transport failures throw. */
export type DocumentResult = { status: number; title: string; text: string } |
  { status: number; error: "http" | "redirect" | "retry-after" | "challenge" | "content-type" };

/**
 * Read a permitted public HTML document in a fresh context. The HTTP client fetches just
 * the supplied URL while a tab opens. Scripts, redirects and subresources are disabled.
 * This does not inherit tab cookies or site permissions. Check crawl permissions first.
 */
export async function readDocument(browser: DocumentBrowser, url: string,
  userAgent: string): Promise<DocumentResult> {
  const target = new URL(url);
  if (!["http:", "https:"].includes(target.protocol) || target.username || target.password) {
    throw new TypeError("Expected an HTTP(S) URL without credentials");
  }
  target.hash = "";
  const context = await browser.newContext({
    userAgent, offline: true, javaScriptEnabled: false, serviceWorkers: "block", locale: "en-US",
  });
  try {
    const [response, page] = await Promise.all([
      context.request.get(target.href, { maxRedirects: 0, timeout: 12000, headers: { Accept: "text/html" } }),
      context.newPage(),
    ]);
    const status = response.status();
    const headers = response.headers();
    if (headers["retry-after"] !== undefined) return { status, error: "retry-after" };
    if (headers["cf-mitigated"] === "challenge") return { status, error: "challenge" };
    if (status >= 300 && status < 400) return { status, error: "redirect" };
    if (!response.ok()) return { status, error: "http" };
    const type = headers["content-type"] ?? "";
    if (!/^text\/html\s*(;|$)/i.test(type)) return { status, error: "content-type" };
    const body = await response.body();
    let delivered = false;
    await context.route("**/*", route => {
      const request = route.request();
      if (delivered || !request.isNavigationRequest() || request.url() !== target.href) return route.abort();
      delivered = true;
      return route.fulfill({ status, body, contentType: type,
        headers: { "content-security-policy": "sandbox allow-same-origin; default-src 'none'; style-src 'unsafe-inline'" } });
    });
    await page.goto(target.href, { waitUntil: "domcontentloaded", timeout: 15000 });
    if (page.url() !== target.href) return { status, error: "redirect" };
    const content = await page.evaluate(() => {
      if (document.querySelector('meta[http-equiv="refresh" i][content]')) return null;
      return { title: document.title, text: document.body.innerText };
    });
    return content ? { status, ...content } : { status, error: "redirect" };
  } finally {
    await context.close();
  }
}
