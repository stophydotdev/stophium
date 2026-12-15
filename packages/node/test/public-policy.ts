const product = "StophiumBench";
export const userAgent: string = `${product}/1.0 (+https://github.com/stophydotdev/stophium)`;

type Rule = { path: string; allow: boolean };
type Policy = { skip: string } | { waitMs: number; allows: (url: string) => boolean };

function normalized(path: string) {
  return path.replace(/%([a-f0-9]{2})/gi, (escape, hex: string) => {
    const char = String.fromCharCode(parseInt(hex, 16));
    return /[a-z0-9._~-]/i.test(char) ? char : escape.toUpperCase();
  });
}

function matches(path: string, pattern: string) {
  const end = pattern.endsWith("$");
  const parts = (end ? pattern.slice(0, -1) : pattern).split("*");
  const first = parts.shift() ?? "";
  if (!path.startsWith(first)) return false;
  if (!parts.length) return !end || path === first;
  const last = end ? parts.pop() ?? "" : "";
  let offset = first.length;
  for (const part of parts) {
    const index = path.indexOf(part, offset);
    if (index < 0) return false;
    offset = index + part.length;
  }
  return path.length >= offset + last.length && path.endsWith(last);
}

/** Apply both the general crawler rules and any restrictions specifically naming this benchmark. */
export function robots(text: string, target: string): Policy {
  const general: Rule[] = [];
  const named: Rule[] = [];
  const rules = [general, named];
  let waitMs = 1000;
  const active = new Set<Rule[]>();
  let grouped = false;
  for (const line of text.split(/[\r\n]+/)) {
    const clean = line.split("#", 1)[0]?.trim();
    if (!clean) continue;
    const colon = clean.indexOf(":");
    if (colon < 0) return { skip: "robots-invalid" };
    const field = clean.slice(0, colon).trim().toLowerCase();
    const value = clean.slice(colon + 1).trim();
    if (field === "user-agent") {
      if (!grouped) active.clear();
      if (value === "*") active.add(general);
      if (value.toLowerCase() === product.toLowerCase()) active.add(named);
      grouped = true;
      continue;
    }
    grouped = false;
    if (!active.size || !value) continue;
    if (field === "crawl-delay") {
      const ms = Number(value) * 1000;
      if (!Number.isFinite(ms) || ms < 0 || ms > 5000) return { skip: "robots-delay" };
      waitMs = Math.max(waitMs, Math.ceil(ms));
    }
    if (field === "allow" || field === "disallow") {
      for (const list of active) list.push({ path: normalized(value), allow: field === "allow" });
    }
  }
  for (const list of rules) {
    list.sort((a, b) => b.path.length - a.path.length || Number(b.allow) - Number(a.allow));
  }
  const { origin } = new URL(target);
  const allows = (url: string) => {
    if (!URL.canParse(url)) return false;
    const page = new URL(url);
    if (page.origin !== origin) return false;
    const path = normalized(page.pathname + page.search);
    return rules.every(list => list.find(rule => matches(path, rule.path))?.allow ?? true);
  };
  return allows(target) ? { waitMs, allows } : { skip: "robots-disallow" };
}

export async function permission(target: string, read: typeof fetch = fetch): Promise<Policy> {
  try {
    const response = await read(new URL("/robots.txt", target), {
      headers: { "User-Agent": userAgent }, redirect: "manual", signal: AbortSignal.timeout(8000),
    });
    try {
      if (response.headers.has("retry-after")) return { skip: "robots-retry-after" };
      if (response.status === 404 || response.status === 410) return robots("", target);
      if (response.status !== 200) return { skip: `robots-${response.status}` };
      if (response.headers.get("content-type")?.includes("text/html")) return { skip: "robots-html" };
      return robots(await response.text(), target);
    } finally {
      if (!response.bodyUsed) await response.body?.cancel();
    }
  } catch {
    return { skip: "robots-unavailable" };
  }
}
