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

**Maps or 3D do not show**: the machine has no GPU that Stophium can use. Let its user
write to `/dev/dri/renderD128`. `--use-angle=swiftshader-webgl` draws them slowly in
software and names an Intel card. Chromium calls that unsafe for untrusted pages.

**A page is missing something**: try `--stophium-no-block`. If that fixes it, open an
issue with the address.

**Protected video does not play**: Widevine is not included, because Google does not
allow it. Put Chrome's `WidevineCdm` folder beside Stophium's `chrome`.
