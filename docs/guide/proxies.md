# Proxies

Give each context its own proxy, and match the language and time zone to its country:

```python
context = browser.new_context(
    proxy={"server": "http://proxy.example:8080", "username": "user", "password": "pass"},
    locale="de-DE",
    timezone_id="Europe/Berlin",
)
```

`open_profile` in `stophium.py` does this for you, and keeps the profile between runs:

```python
from stophium import open_profile

context = await open_profile(
    p, "my-profile", {"server": "http://proxy.example:8080", "username": "user", "password": "pass"}
)
```

It asks [ipinfo.io](https://ipinfo.io) through the proxy where the proxy is, then uses that
time zone and the country's main language. It asks once per profile, and again if the
proxy's server or username changes. Pass `lookup=` to use another address that answers with
the same `country` and `timezone`, or `locale=` and `timezone_id=` to override it. For how
to run a script with `stophium.py`, see [reading pages faster](reader.md).

Without a window, each profile also gets its own common screen size and keeps it. Canvas,
sound and fonts stay the same in every profile, as they do in Chrome. Without a GPU they do
not single you out: the Docker image drew the same canvas on an Intel and an ARM machine.

Behind a proxy, WebRTC shows no address, so a page cannot use it to find yours. This
covers proxies set here, by flag, by environment variable or in the desktop's settings.

Do not set a user agent. It would disagree with the rest of the browser.
