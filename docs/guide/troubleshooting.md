# Troubleshooting

**"error while loading shared libraries"**: install Chromium's libraries. On Debian
and Ubuntu:

```sh
stophwright install-deps        # Python
npx stophwright install-deps    # Node.js or Puppeteer
```

On other systems, install your distribution's Chromium dependencies or use Docker.

**"No usable sandbox"**: Ubuntu 23.10 and newer block it until you allow the program.
Follow [Chromium's guide](https://chromium.googlesource.com/chromium/src/+/main/docs/security/apparmor-userns-restrictions.md)
with the path `/home/*/.local/share/stophium/*/chrome`.

**It will not start as root**: Chromium's sandbox refuses root. Run it as another user.
Avoid `--no-sandbox` on pages you do not trust.

**A page is missing something**: try `--stophium-no-block`. If that fixes it, open an
issue with the address.

**Protected video does not play**: it needs Google's Widevine module, which Stophium does
not include. Its license requires an agreement with Google to use it. To download it from
Google and install it, run:

```sh
curl -fsSL https://raw.githubusercontent.com/stophydotdev/stophium/main/install.sh | sh -s -- --widevine
```

Then restart Stophium. Later updates with `install.sh` refresh it too. To remove it, delete
`~/.local/share/stophium/current/WidevineCdm`. Some streaming services may still refuse.
