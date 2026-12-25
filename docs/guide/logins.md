# Staying logged in

Keep a profile folder, and cookies and storage survive between runs:

```python
context = p.chromium.launch_persistent_context(
    "my-profile", executable_path=os.path.expanduser("~/.local/bin/stophium")
)
page = context.pages[0]
```

- Use a profile in one browser at a time.
- Keep one identity per login: the same profile, proxy country and language.
- The folder holds your sessions. Treat it like a password.
