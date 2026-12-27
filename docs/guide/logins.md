# Staying logged in

Keep a profile folder, and cookies and storage survive between runs:

```python
context = p.chromium.launch_persistent_context(
    "my-profile", executable_path=os.path.expanduser("~/.local/bin/stophium")
)
page = context.pages[0]
```

Stophium encrypts the profile for you. There is nothing to set up.

- Close the browser when you are done. Stophium also saves every 5 minutes, but a power cut
  loses what came after that.
- Use a profile in one browser at a time.
- Keep one identity per login: the same profile, proxy country and language.

## What is encrypted

While the browser runs, the profile is open in a private folder in memory, `/dev/shm`. When it
exits or crashes, or your program is killed, Stophium encrypts it into
`my-profile/stophium.sealed` and removes the folder. You can move, copy or delete `my-profile`
as before.

Each profile has its own random key. It is in your desktop's keyring if there is one and
`secret-tool` is installed, and otherwise in a file only you can read, under
`~/.config/stophium/keys`.

This protects a copy or backup of the profile folder alone. It does not protect against:

- someone who copies your whole home folder or disk, because the key is there too
- someone who uses your account, or controls the running machine or its memory
- swap or hibernation, which can write memory to disk. Turn swap off or encrypt it
- someone who replaces the encrypted file with an older copy of it
- downloads, screenshots and anything else you save outside the profile

To protect against the first one, keep the key on another machine or in a secret store, and
[pass it yourself](#your-own-key).

**Not encrypted:** the temporary profiles of `launch()`, Puppeteer, ChromeDriver and
browser-use, which those delete themselves, and a browser started without a profile folder.

## Back up the key

Without its key, a profile cannot be opened, by you or anyone else. This shows where it is:

```sh
stophium --user-data-dir=my-profile --stophium-show-key
```

It prints a file to copy, or a command that prints the key from the keyring. On another
machine, put the file in the same place under your home folder. If the key is missing,
Stophium refuses to start and leaves the profile as it is.

A key in the keyring opens the profile only inside that desktop session, so not from cron
or SSH. Use your own key there.

## A profile you already have

A profile from an earlier version, or from Chromium, keeps working unencrypted, and Stophium
says so when it starts. To encrypt it, close the browser and run:

```sh
stophium --user-data-dir=my-profile --stophium-encrypt
```

This deletes the unencrypted files once the encrypted profile opens. Older backups still hold
the logins.

To turn encryption off for a new profile, pass `--stophium-no-encrypt` each time. For one that
is encrypted, run once with `--stophium-decrypt`.

## Your own key

```sh
(umask 077; openssl rand -hex 32 > ~/shop.key)
```

```python
context = p.chromium.launch_persistent_context(
    "my-profile",
    executable_path=os.path.expanduser("~/.local/bin/stophium"),
    args=["--stophium-key-file=/home/me/shop.key"],
)
```

| Option | |
|---|---|
| `--stophium-key-file=FILE` | The key: 64 hexadecimal digits |
| `--stophium-key-fd=N` | The key, from an open file descriptor instead |
| `--stophium-new-key-file=FILE` | Change to this key, then exit. Pass it from then on |
| `--stophium-save-every=SECONDS` | Save this often while the browser runs. 300 by default, 0 for never |
| `--stophium-profile=FILE` | Keep the encrypted profile in this file, not in the profile folder |
| `--stophium-import=FOLDER` | Encrypt a copy of this unencrypted profile, then exit |

After a key change, older copies still open with the old key. If it leaked, log out on the
site as well.

## Good to know

- **Memory:** the open profile and its cache take room in `/dev/shm`. A new profile needs 32 MB
  free there, and Docker gives 64 MB unless you pass `--shm-size`. Stophium refuses to start
  when there is too little, rather than leave the profile unencrypted.
- **Saving while open** pauses the browser for a moment: 20 ms for a small profile, 230 ms for
  one of 150 MB. It is skipped when nothing changed. Cookies can take 30 seconds to reach the
  profile.
- **The web cache** is not kept between runs.
- **Logging out of the server** can empty `/dev/shm`. Stophium then keeps the last saved
  profile. Run `loginctl enable-linger` for a browser that outlives your SSH session.
- **Containers:** the key must live as long as the profile. See [Docker](docker.md).
