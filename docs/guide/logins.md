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
- The folder holds your sessions, and anyone who copies it is logged in. Treat it like a
  password, or encrypt it.

## Encrypted profiles

Keep the profile in one encrypted file, and its key somewhere else:

```sh
(umask 077; openssl rand -hex 32 > ~/shop.key)
```

```python
context = p.chromium.launch_persistent_context(
    "",
    executable_path=os.path.expanduser("~/.local/bin/stophium"),
    args=[
        "--stophium-profile=/home/me/shop.sealed",
        "--stophium-key-file=/home/me/shop.key",
    ],
)
```

The first run creates the file. While the browser runs, the profile is open in a private
folder in memory, under `/dev/shm`. When the browser exits or crashes, or your program is
killed, Stophium encrypts the profile again and removes the folder.

| Option | |
|---|---|
| `--stophium-profile=FILE` | The encrypted profile |
| `--stophium-key-file=FILE` | The key: 64 hexadecimal digits |
| `--stophium-key-fd=N` | The key, from an open file descriptor instead |
| `--stophium-save-every=SECONDS` | Also save while the browser runs |
| `--stophium-import=FOLDER` | Encrypt an existing profile folder, then exit |
| `--stophium-new-key-file=FILE` | Change to this key, then exit |

```sh
stophium --stophium-profile=shop.sealed --stophium-key-file=shop.key --stophium-import=my-profile
```

Then delete `my-profile` yourself. It still holds the logins, and so do its backups.

- **Close the browser.** A power cut or a stopped container loses what changed since the last
  save. `--stophium-save-every=300` limits that. It pauses the browser for a moment each time.
  Cookies can take 30 seconds to reach the profile.
- **Lose the key and the profile is gone.** Delete the key and nobody can read the file again,
  or any copy of it.
- **After a key change**, older copies still open with the old key. If it leaked, log out on
  the site as well.
- **Memory:** the open profile and its cache take room in `/dev/shm`. Docker gives 64 MB
  unless you pass `--shm-size`.
- **Logging out of the server** can empty `/dev/shm`. Stophium then keeps the last saved
  profile. Run `loginctl enable-linger` for a browser that outlives your SSH session.
- Clients that read `DevToolsActivePort` from the profile folder, such as ChromeDriver, cannot
  use an encrypted profile.

It protects the file, its copies and its backups. It does not protect against:

- someone who controls the running machine, your account on it, or its memory, or a page that
  takes over the browser
- swap or hibernation, which can write memory to disk. Turn swap off or encrypt it
- someone who can replace the file with an older copy of it
- downloads, screenshots and anything else you save outside the profile
