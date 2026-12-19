# Stophium for Node.js

Use Node.js 20 or later on Linux x64, Linux arm64 or Apple Silicon. npm
installs the CLI for your platform with the package. The browser download
supports Linux x64.

```sh
npm install stophium playwright-core
```

Save this example as `example.mjs` and run `node example.mjs`. The first
`install()` downloads the pinned browser and verifies its checksum. Later
calls return the cached executable path, even offline.

```js
import { install, launch } from "stophium";

const chrome = await install();
const browser = await launch({ chrome });
try {
  const page = await browser.newPage();
  await page.setContent("<h1>Hello from Stophium</h1>");
  console.log(await page.getByRole("heading").innerText());
} finally {
  await browser.close();
}
```

If you install during deployment, `launch()` can use the same cache at
runtime. To use an existing browser, pass its path to `launch({ chrome })`
and skip `install()`.

## Sandbox

`launch()` runs Chromium with its sandbox on, though Playwright turns it off
by default. The sandbox needs a non-root user and, on Linux, unprivileged user
namespaces. When those are missing, `launch()` fails with an error naming the
cause. Fix the host, or pass `launch({ sandbox: false })` to run without the
sandbox, for example as root in a throwaway container. Without it, a page that
exploits the browser runs with your process's rights. `launchArgs()` returns
`chromiumSandbox` for your own `chromium.launch()` and takes the same
`sandbox` option.

## Reading a static document

Use `readDocument` for permitted public pages whose HTML already contains the text.
It starts the HTTP request while opening a tab, renders the response in an offline
context, then returns the title and the body's rendered text. The context closes
before the call returns, including on failure.

```ts
import { launch, readDocument } from "stophium";

const browser = await launch();
try {
  const page = await readDocument(browser, "https://example.org/", "ExampleReader/1.0");
  if ("error" in page) console.error(page.status, page.error);
  else console.log(page.title, page.text);
} finally {
  await browser.close();
}
```

Check access rules and crawl delays before calling. The caller supplies the user agent.
Each call uses a new context and one HTTP GET via Playwright's request client. No page
scripts or external stylesheets run. Inline styles still affect the text. Redirects,
HTTP failures, retry instructions, marked challenges and non-HTML responses return an
error with the status. Network and browser failures throw. Use regular Playwright
navigation for applications that populate content with JavaScript.

## Comparing static document latency

From the repository root, set `STOPHIUM_BIN` to the built CLI and supply paths to
Stophium Chromium and stock Chrome. This benchmark makes live requests.

```sh
node packages/node/test/latency.ts "$STOPHIUM_CHROME" "$CHROME" > results.jsonl
python3 chromium/checks/latency.py < results.jsonl
```

The runner checks crawler policies on 100 hosts and alternates the first driver
over six rounds. It schedules up to six hosts at once. Each read includes context
creation, HTTP transfer, rendering, text validation, hashing and cleanup. Crawler
delays are outside the timer. A redirect or access failure stops visits to that host.

Each latency pair in the summary contains median and nearest-rank p95 milliseconds,
in that order. Only sites with matching normalized text hashes between the drivers
in every round contribute to latency. A site win compares its six-read medians.
Failed and skipped visits remain in the counts.

For a controlled comparison, add `--replay` after the two browser paths. The
runner requests each permitted original once and keeps the HTML in memory.
A loopback server returns those bytes to both readers for six rounds, one
read at a time. This mode times browser work and local delivery. It excludes
the original network transfer. Keep its results separate from live timings.
