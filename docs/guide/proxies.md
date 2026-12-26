# Proxies

Give each context its own proxy, and match the language and time zone to its country:

```python
context = browser.new_context(
    proxy={"server": "http://proxy.example:8080", "username": "user", "password": "pass"},
    locale="de-DE",
    timezone_id="Europe/Berlin",
)
```

Behind a proxy, WebRTC shows no address, so a page cannot use it to find yours. This
covers proxies set here, by flag, by environment variable or in the desktop's settings.

Do not set a user agent. It would disagree with the rest of the browser.
