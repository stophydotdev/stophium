# Blocking

Stophium blocks ads and trackers by default with EasyList and EasyPrivacy. That is
most of why it is faster. The lists are built in, so they update with each release.

To load everything:

```python
p.chromium.launch(executable_path=path, args=["--stophium-no-block"])
```

**Let through on purpose:** common bot and fraud checks, such as DataDome, PerimeterX
and Forter, also when a site serves PerimeterX from its own address. Blocking them
gives a browser away. Smaller ones may still be blocked.

**Not covered:** the page itself, later steps of a redirect, and WebSockets. Empty ad
boxes can stay on the page.
