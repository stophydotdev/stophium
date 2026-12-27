# Updating

Stophium never updates by itself and never looks for updates. Run the installer again to get
the newest release:

```sh
curl -fsSL https://raw.githubusercontent.com/stophydotdev/stophium/main/install.sh | sh
```

It checks the download, then switches in one step. If you have the newest release, it says
`Already current` and changes nothing.

- **Browsers that are open keep running** the version they started with. New ones start the
  new version.
- **Your profiles are not touched**, as long as you keep them outside `~/.local/share/stophium`.
- **Old versions are removed**, except the one before and any that your user still runs.
- **Widevine** is updated too if you installed it, and never added.

## On a schedule

It asks nothing without a terminal. For cron, add this with `crontab -e` to update every
Monday at 04:17:

```
17 4 * * 1 curl -fsSL https://raw.githubusercontent.com/stophydotdev/stophium/main/install.sh | sh
```

## Staying on one version

Name a [release](https://github.com/stophydotdev/stophium/releases) to install it, or to go back to it:

```sh
curl -fsSL https://raw.githubusercontent.com/stophydotdev/stophium/main/install.sh | sh -s -- --version 159.0.8154.112-1
```

Nothing changes until you run the installer again. Chromium does not support opening a
profile in an older version than the one that last used it, so keep a copy before going back.

With Docker, choose the version by [the image's tag](docker.md) instead.
