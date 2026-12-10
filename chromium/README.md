# chromium

Chromium at the tag in `VERSION`, with our C++ in `src/` and our changes in `patches/`.

## Layout

- `VERSION`: the Chromium tag every patch applies to.
- `args.gn`: release build flags. They include Google Chrome's H.264 and AAC codecs, because plain Chromium lacks them and pages can tell.
- `src/`: our own C++. `build.sh` copies it to `src/stophium/` in the Chromium tree. New behaviour lives here, so the patches stay small and survive each Chromium major.
  `src/block/` is also a Rust crate in the CLI's workspace: `build.sh build` compiles it with Chromium's own Rust toolchain into `libstophium_block`, beside `chrome`, so the browser reads the engine files the CLI writes with the same adblock version.
- `patches/`: one fingerprint surface per patch, applied in the order `series` lists. `0001` makes Chromium report what Google Chrome reports, `01xx` the captured device (hardware, screen, GPU strings, storage quota), `02xx` headless, `03xx` readback noise, `04xx` fonts, `05xx` OS identity and voices, `06xx` WebRTC and proxy timing, `07xx` CDP input, `08xx` WebGL and WebGPU profile.

- `devices/`: the device record schema and `capture.html`, the page that captures a record on a real device. `stophium --os windows` picks a record captured on Windows from `~/.cache/stophium/devices`; `--device <file>` names one. The browser reads it through `--stophium-persona`, an internal switch name.
- `checks/`: scripts that load probe pages in a build and compare what they report with a device record.

A patch never creates a file: new files go in `src/`. `cargo xtask repo` enforces that, and that `series` lists every patch exactly once.

## Build

A build needs a Linux machine with about 100 GB of free disk and as many cores as you can get.

```sh
chromium/build.sh fetch ~/w             # depot_tools, the Chromium source at VERSION, build deps
chromium/build.sh check ~/w             # apply the series, build out/dev/chrome and stophium_unittests, run the tests
chromium/build.sh build ~/w release     # the optimised release build
```

`check` prints `CHECK PASS`, or the patch that failed to apply, or the compile errors.

## Write a patch

1. In `~/w/src`, commit the series as it applies today, then edit on top of it.
2. Save your change as one surface: `git -C ~/w/src diff --src-prefix=a/ --dst-prefix=b/ HEAD > chromium/patches/0NNN-<surface>.patch`.
3. Add it to `series` and run `chromium/build.sh check ~/w`.

A patch earns its place by changing a detection result. One that only looks closer to Chrome on paper is cut.
