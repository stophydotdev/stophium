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
the page and the state. A browser is replaced after `retire_after` reads or once it dies, and a
read waits while the machine lacks the memory for it:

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

The bundled browser download supports Linux x64. To use a local Chromium
executable, skip installation and use `Browser::launch_with_path(path)`
or set `STOPHIUM_CHROME` before calling `launch()`. Installation reuses
the versioned cache. Only navigate to pages you have permission to access.

The default `cli` feature builds the `stophium` command line. A service that
embeds the library can leave it out, and with it clap:

```toml
stophium = { version = "0.1.0", default-features = false }
```
