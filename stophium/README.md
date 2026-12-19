# Stophium for Rust

Add `stophium = "0.1.0"` to your dependencies. The synchronous Rust API
controls Chromium directly. It does not run a CLI subprocess or require Node
or Python. Each browser owns a temporary profile. Pages share that profile
and close on drop.

```no_run
fn main() -> Result<(), stophium::Error> {
    stophium::install()?;
    let browser = stophium::launch()?;
    let mut page = browser.new_page()?;
    page.goto("data:text/html,<title>Guide</title><p>Hello</p>")?;
    assert_eq!(page.title()?, "Guide");
    assert_eq!(page.text()?, "Hello");
    Ok(())
}
```

For scraping, give each job a context of its own: its own cookies, and its own proxy,
which may carry a login. The context's time zone follows the proxy's exit unless you set one.
A read reports a bot challenge instead of failing on it, and `state()` returns the cookies in
Playwright's `storageState` format for an HTTP client to reuse.

```no_run
use std::time::Duration;

fn main() -> Result<(), stophium::Error> {
    let browser = stophium::Browser::launch(&stophium::Launch::default())?;
    let context = browser.context(stophium::Context {
        proxy: Some("http://user:pass@proxy.example:7000".to_owned()),
        ..stophium::Context::default()
    })?;
    let page = context.read("https://example.com/", Duration::from_secs(30))?;
    println!("{} {} {:?}", page.status, page.url, page.challenge);
    let cookies = context.state()?.cookies;
    println!("{} cookies", cookies.len());
    Ok(())
}
```

A `Pool` runs many reads at once. Each read gets a fresh context on a pooled browser and returns
the page, and its cookies and localStorage when `Read::state` asks. A browser is replaced after
`retire_after` reads or once it dies, and a read waits while the machine lacks the CPU or memory
for it:

```no_run
let pool = stophium::Pool::new(stophium::Settings::default());
let read = stophium::Read {
    url: "https://example.com/".to_owned(),
    country: Some("DE".to_owned()),
    ..stophium::Read::default()
};
let outcome = pool.read(&read)?;
# Ok::<(), stophium::Error>(())
```

## Scaling from zero

A service can keep nothing on a machine between requests, so machines stop when idle and start
on demand. A session lives as a `Parked` value: its context's settings, cookies, localStorage
and page. `Parked::to_bytes` gives bytes to keep anywhere, such as R2 or Postgres, and
`Pool::resume` wakes them on any machine, reads, and returns the session parked again:

```no_run
let pool = stophium::Pool::new(stophium::Settings::default());
let stored = stophium::Parked::new(stophium::Context::default()).to_bytes();
let parked = stophium::Parked::from_bytes(&stored)?;
let url = Some("https://example.com/");
let (page, parked) = pool.resume(&parked, url, std::time::Duration::from_secs(60))?;
let stored = parked.to_bytes();
# Ok::<(), stophium::Error>(())
```

A wake on a full machine fails at once with `stophium.busy`; answer it with HTTP 503, so the load
balancer sends the request to another machine. `Pool::capacity()`, cores times `per_core`, is
how many reads one machine runs at once.

On Fly.io, suspend idle machines rather than keep one running: a suspended machine resumes in
hundreds of milliseconds with its browser still launched. Fly's proxy starts a machine when
requests come, sends a new request elsewhere once a machine has `soft_limit` in flight, and never
gives it more than `hard_limit`. With one core and the default `per_core`, capacity is 3:

```toml
[http_service]
  auto_stop_machines = "suspend"
  auto_start_machines = true
  min_machines_running = 0

  [http_service.concurrency]
    type = "requests"
    soft_limit = 2 # Pool::capacity() - 1
    hard_limit = 3 # Pool::capacity()
```

Suspend needs a machine of at most 2 GB; `Sizing::for_this_machine` says how many browsers and
sessions it holds, and the pool's defaults use it. A pool keeps one browser launched and one
slot on it ready (`Settings::warm`), so the first read after a start or a resume waits for no
launch. Before a read takes the slot, the pool checks the browser still answers; one whose
connection did not survive the suspend is replaced at once.

The bundled browser download supports Linux x64. To use a local Chromium
executable, skip installation and use `Browser::launch_with_path(path)`
or set `STOPHIUM_CHROME` before calling `launch()`. Installation reuses
the versioned cache. Only navigate to pages you have permission to access.

The default `cli` feature builds the `stophium` command line. A service that
embeds the library can leave it out, and with it clap:

```toml
stophium = { version = "0.1.0", default-features = false }
```
