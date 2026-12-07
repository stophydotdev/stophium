# Security policy

## Reporting a vulnerability

Report privately through GitHub: open the repository's **Security** tab and choose **Report a vulnerability**. Please don't open a public issue.

We reply within 3 working days and keep you updated until it is fixed. With your permission, we credit you in the release notes.

## What counts

- A stophium patch that weakens Chromium's security: the sandbox, site isolation, or the same-origin policy.
- A way for a web page to read or control anything outside its own tab through stophium's changes.
- The `stophium` CLI downloading, verifying or running a binary it shouldn't trust.
- Leaks of a user's real IP address, DNS queries or local files through stophium's network changes.

A site that detects stophium is not a vulnerability. Send that as a [detection report](https://github.com/stophydotdev/stophium/issues/new?template=detection_report.yml).

## Supported versions

Only the latest release gets fixes. stophium follows Chromium stable, so upstream Chromium security fixes reach you when we rebase onto the next Chromium release. Run the latest version.
