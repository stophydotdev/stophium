# Contributing to stophium

stophium is built by a small team at Stophy. Review time is the bottleneck, so these are the contributions that help most, in order.

## 1. Detection reports

The most useful thing you can send is evidence that a site detects stophium. Open a [detection report](https://github.com/stophydotdev/stophium/issues/new?template=detection_report.yml) with:

- the page and the anti-bot vendor, if you know it
- what happened: a block page, a challenge loop, a low score
- whether stock Google Chrome passes on the same machine, network and proxy

That last check matters most. If stock Chrome fails too, the problem is the IP address or the request pattern, not the browser.

## 2. Bug fixes

Fix one problem per pull request, and link the issue it closes. A small fix of an obvious bug can skip the issue; say why in the PR.

## 3. New patches and features

Open an issue first. Each patch changes one fingerprint surface and has to earn its place: it must move a detection result, not just look closer to Chrome on paper. Patches we don't measure, we can't maintain through every Chromium release.

## Pull requests

1. Enable the hooks once: `git config core.hooksPath .githooks`.
2. Make your change. [AGENTS.md](AGENTS.md) has the code rules; they apply to people and coding agents alike.
3. Run `cargo xtask ci`. It runs every gate CI runs, and it must exit 0.
4. Title the PR `type(scope): what changed`, in lowercase, and fill in the template, including proof that it works.

If an agent wrote the change, say which model and harness at the end of the PR. That is welcome here.

## Security

Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes, never in a public issue.
