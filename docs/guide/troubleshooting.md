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

**Maps or 3D do not show**: the machine has no GPU that Stophium can use. Let its user
write to `/dev/dri/renderD128`. For pages you trust, `--use-angle=swiftshader-webgl` draws
them slowly in software.

**Protected video does not play**: Widevine is not included, because Google does not
allow it, and its license requires an agreement with Google to use it. If you may use it,
copy the folder from an installed Google Chrome, then restart Stophium:

```sh
cp -r /opt/google/chrome/WidevineCdm ~/.local/share/stophium/current/
```

Each Stophium update installs to a new folder, so copy it again after updating.
