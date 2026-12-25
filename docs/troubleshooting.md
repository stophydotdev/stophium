# Troubleshooting

## Missing libraries

Stophium needs the usual Chromium libraries. On Debian and Ubuntu, install them with:

```sh
python -m playwright install-deps chromium
```

stophwright installs the `playwright` package this uses. On other systems, install
your distribution's Chromium dependencies or use Docker.

## "No usable sandbox"

Ubuntu 23.10 and newer block Chromium's sandbox until you allow it for one program.
Follow Chromium's
[AppArmor guide](https://chromium.googlesource.com/chromium/src/+/main/docs/security/apparmor-userns-restrictions.md)
with this path: `/home/*/.local/share/stophium/*/chrome`.

In Docker, keep `--security-opt seccomp=unconfined`. Docker's default profile blocks
the sandbox. Do not use `--no-sandbox` on pages you do not trust.

## A page needs its ads

Pass `--stophium-no-block` to load ads and trackers:

```python
p.chromium.launch(executable_path=path, args=["--stophium-no-block"])
```

In Docker, put `serve` before it:

```sh
docker run -d --security-opt seccomp=unconfined -p 127.0.0.1:9222:9222 ghcr.io/stophydotdev/stophium serve --stophium-no-block
```

Common bot and fraud checks, such as DataDome, PerimeterX and Forter, are let through,
because blocking them gives a browser away. Smaller ones may still be blocked.
