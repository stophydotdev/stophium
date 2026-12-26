# Notices

Stophium's own code is under the [MIT license](LICENSE).

The browser is built from other projects that keep their own licenses:

- **Chromium** and the libraries inside it. Open `chrome://credits` in the
  browser for every notice.
- **[ungoogled-chromium](https://github.com/ungoogled-software/ungoogled-chromium)**
  and its [Linux build](https://github.com/ungoogled-software/ungoogled-chromium-portablelinux),
  BSD-3-Clause.
- **[Hyphenation patterns](https://android.googlesource.com/platform/external/hyphenation-patterns/)**
  from the TeX project, in `hyphen-data`. Each language has its own license, listed in
  `licenses/hyphenation-patterns.txt`.

`libstophium_filter.so` is built from:

- **EasyList and EasyPrivacy** by [the EasyList authors](https://easylist.to/),
  used under [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/).
  Stophium drops the rules it cannot apply and adds exceptions for bot and fraud
  checks, listed in `filter/build.rs`. The compiled rules are under the same license.
- **[adblock-rust](https://github.com/brave/adblock-rust)**, MPL-2.0, and the
  crates in `filter/Cargo.lock`.

Its source is `filter/`. `scripts/filters` names the exact lists, and each
release includes them.

Stophium is not made or endorsed by Google. It does not include Widevine.
