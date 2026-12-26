# Notices

Stophium's own code is under the [MIT license](LICENSE).

The browser is built from other projects that keep their own licenses:

- **Chromium** and the libraries inside it. Open `chrome://credits` in the
  browser for every notice.
- **[ungoogled-chromium](https://github.com/ungoogled-software/ungoogled-chromium)**
  and its [Linux build](https://github.com/ungoogled-software/ungoogled-chromium-portablelinux),
  BSD-3-Clause.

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

## Widevine

Widevine is closed-source DRM software from Google. Some sites need it to play protected
video and audio. `install.sh --widevine` downloads it from Google and installs it. Sites
that use Widevine can see which protected formats your device supports, which could help
them fingerprint and track you.

By installing Widevine, you agree to Google's terms of use. Stophium cannot inspect or
verify the contents of Widevine, and is not responsible for any loss or damage from your
use of it.
