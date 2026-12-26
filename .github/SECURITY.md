# Security

Report a vulnerability privately: open the **Security** tab and choose **Report a
vulnerability**. Do not open an issue.

These count:

- A page that escapes the sandbox, or reads another site's data, because of our changes.
- Your real address reaching a site from behind a proxy.
- A release, Docker image or `install.sh` that could deliver a changed browser.

These do not:

- A site that detects Stophium. Send a
  [detection report](https://github.com/stophydotdev/stophium/issues/new?template=detection_report.yml) instead.
- Someone using port 9222 after you opened it to the network.
- A bug in Chromium itself. Report it to [Chromium](https://www.chromium.org/Home/chromium-security/reporting-security-bugs/).
  We get those fixes when we move to a newer version.

## Updates

Only the newest release gets fixes. We aim to rebuild for each Chromium security release,
once [ungoogled-chromium](https://github.com/ungoogled-software/ungoogled-chromium) supports it.
Until then, a published Chromium bug can still affect Stophium.
