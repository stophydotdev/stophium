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

The bundled browser download supports Linux x64. To use a local Chromium
executable, skip installation and use `Browser::launch_with_path(path)`
or set `STOPHIUM_CHROME` before calling `launch()`. Installation reuses
the versioned cache. Only navigate to pages you have permission to access.

The default `cli` feature builds the `stophium` command line. A service that
embeds the library can leave it out, and with it clap:

```toml
stophium = { version = "0.1.0", default-features = false }
```
