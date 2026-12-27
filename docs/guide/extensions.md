# Extensions

Stophium cannot install from the Chrome Web Store page. Download an extension with a command
instead, then name its folder each time you start the browser.

## Get one

Use the 32 letters at the end of its Web Store address, or a `.crx` file:

```sh
python3 ~/.local/share/stophium/current/extension.py ddkjiahejlhfcafbddmgiahcphecmpfh
python3 ~/.local/share/stophium/current/extension.py my-extension.crx
```

It needs `openssl`. It checks that the file is signed by the key the id comes from, lists what
the extension may do, and prints the folder it unpacked to:
`~/.local/share/stophium-extensions/<id>/<version>`. Add another folder at the end of the
command to unpack there.

Run it again for a newer version. It goes to a new folder, so your scripts keep the version
they name. Nothing updates by itself.

A folder with a `manifest.json` works as it is, but nothing checks its signature.

## Use it

Extensions need a [profile folder](logins.md), with or without a window. Pages from
`launch()` and `new_context()` do not get them.

```python
extension = "/home/me/.local/share/stophium-extensions/ddkjiahejlhfcafbddmgiahcphecmpfh/2026.1223.54"
context = p.chromium.launch_persistent_context(
    "my-profile",
    executable_path=os.path.expanduser("~/.local/bin/stophium"),
    args=[f"--load-extension={extension}"],
    ignore_default_args=["--disable-extensions"],
)
```

- Separate several folders with commas.
- Leave the argument out and the extension is gone from the next start.
- Keep the folder writable. Chromium stores the rules of some extensions in it.

In Puppeteer, pass `enableExtensions: [extension]` and a `userDataDir` to `launch()`.

Any other client can start `stophium --headless --load-extension=<folder>` with
`--remote-debugging-port` and a `--user-data-dir`, then use the browser's first context.

## What it may do

**An extension gets everything its manifest asks for at once. Nobody is asked.** With
`<all_urls>` it can read and change every page, including your logins. Load only those you
trust, and keep them out of profiles that do not need them. A signature proves who made it,
not that it is safe.

Pages can sometimes notice an extension by what it changes.

ungoogled-chromium's `--extension-mime-request-handling` does not help here: a browser under
automation saves the `.crx` as a download.
