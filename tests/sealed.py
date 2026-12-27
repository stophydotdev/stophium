"""Checks encrypted profiles against a real browser: sealed.py <launcher> <chrome>."""

import fcntl
import json
import os
import pathlib
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

COOKIE, STORAGE, DATABASE = (f"{name}{secrets.token_hex(8)}" for name in ("cookie", "storage", "database"))
MEMORY = pathlib.Path("/dev/shm")
LOG_IN = f"""new Promise((resolve) => {{
  localStorage.token = "{STORAGE}";
  const opening = indexedDB.open("app", 1);
  opening.onupgradeneeded = () => opening.result.createObjectStore("keys");
  opening.onsuccess = () => {{
    const saving = opening.result.transaction("keys", "readwrite");
    saving.objectStore("keys").put("{DATABASE}", "login");
    saving.oncomplete = () => resolve(true);
  }};
}})"""
LOOK = """new Promise((resolve) => {
  const opening = indexedDB.open("app", 1);
  opening.onupgradeneeded = () => opening.transaction.abort();
  opening.onerror = () => resolve([document.body.innerText, localStorage.token ?? null, null]);
  opening.onsuccess = () => {
    const reading = opening.result.transaction("keys").objectStore("keys").get("login");
    reading.onsuccess = () => resolve([document.body.innerText, localStorage.token, reading.result]);
  };
})"""


# IndexedDB reaches the files at once. Local storage takes seconds and cookies up to 30.
PUT = """new Promise((resolve) => {
  const opening = indexedDB.open("app", 1);
  opening.onsuccess = () => {
    const saving = opening.result.transaction("keys", "readwrite");
    saving.objectStore("keys").put("while open", "saved");
    saving.oncomplete = () => resolve(true);
  };
})"""


class Site(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        known = f"login={COOKIE}" in self.headers.get("Cookie", "")
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        if self.path == "/login":
            self.send_header("Set-Cookie", f"login={COOKIE}; Max-Age=99999; HttpOnly")
        self.end_headers()
        self.wfile.write(b"welcome" if known else b"stranger")


class Browser:
    def __init__(self, *args, pass_fds=(), program=None):
        self.socket, theirs = socket.socketpair()
        self.socket.settimeout(20)
        self.replies = self.socket.makefile("rb")
        self.id = 0
        pipe = theirs.fileno()
        self.process = subprocess.Popen(
            ["sh", "-c", f'exec "$@" 3<&{pipe} 4>&{pipe}', "sh", program or launcher, "--headless", "--no-first-run",
             "--remote-debugging-pipe", *args], pass_fds=[pipe, *pass_fds], stderr=subprocess.PIPE, start_new_session=True)
        theirs.close()

    def call(self, method, session=None, **params):
        self.id += 1
        message = {"id": self.id, "method": method, "params": params} | ({"sessionId": session} if session else {})
        self.socket.sendall(json.dumps(message).encode() + b"\0")
        while True:
            text = b"".join(iter(lambda: self.replies.read(1), b"\0"))
            reply = json.loads(text)
            if reply.get("id") == self.id:
                return reply["result"]

    def open(self, url):
        target = self.call("Target.createTarget", url="about:blank")["targetId"]
        session = self.call("Target.attachToTarget", targetId=target, flatten=True)["sessionId"]
        self.call("Page.enable", session)
        self.call("Page.navigate", session, url=url)
        while b"Page.loadEventFired" not in b"".join(iter(lambda: self.replies.read(1), b"\0")):
            pass
        return session

    def run(self, session, code):
        return self.call("Runtime.evaluate", session, expression=code, awaitPromise=True, returnByValue=True)["result"]["value"]

    def log_in(self):
        self.run(self.open(url + "login"), LOG_IN)

    def logged_in(self):
        return self.run(self.open(url), LOOK) == ["welcome", STORAGE, DATABASE]

    def chrome(self):
        """The browser's main process."""
        for path in pathlib.Path("/proc").glob("[0-9]*"):
            try:
                args = (path / "cmdline").read_bytes().split(b"\0")
                if f"--user-data-dir={self.folder()}".encode() in args and not any(a.startswith(b"--type=") for a in args):
                    if (path / "exe").resolve().name == "chrome":
                        return int(path.name)
            except OSError:
                continue
        raise RuntimeError("The browser is not running")

    def folder(self):
        folders = open_folders()
        assert len(folders) == 1, folders
        return folders[0]

    def close(self):
        self.call("Browser.close")
        return self.wait()

    def wait(self):
        errors = self.process.communicate(timeout=20)[1].decode()
        self.replies.close()
        self.socket.close()
        return self.process.returncode, errors


def open_folders():
    return [path for path in MEMORY.glob("stophium-*") if path.stat().st_uid == os.getuid()]


def refused(*args):
    code, errors = Browser(*args).wait()
    assert code == 1, (code, errors)
    return errors


def command(*args):
    return subprocess.run([launcher, *args], check=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True).stdout


def until(check):
    deadline = time.monotonic() + 20
    while not check():
        assert time.monotonic() < deadline
        time.sleep(0.05)


def leaks(*folders):
    """The files under folders that show a login, in the encodings the browser stores."""
    words = [word.encode(code) for word in (COOKIE, STORAGE, DATABASE) for code in ("utf-8", "utf-16-le")]
    files = (path for folder in folders for path in folder.rglob("*") if path.is_file() and not path.is_symlink())
    return [path for path in files if any(word in path.read_bytes() for word in words)]


def key(name):
    path = home / name
    path.write_text(secrets.token_hex(32) + "\n")
    return path


launcher, chrome = map(os.path.abspath, sys.argv[1:3])
assert not open_folders(), "Close other browsers with an encrypted profile first"
with ThreadingHTTPServer(("127.0.0.1", 0), Site) as site, tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as temporary:
    threading.Thread(target=site.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{site.server_port}/"
    home = pathlib.Path(temporary)
    os.environ |= {"HOME": temporary, "TMPDIR": temporary}
    for name in ("DBUS_SESSION_BUS_ADDRESS", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR"):
        os.environ.pop(name, None)
    shutil.copy(launcher, home / "stophium-launch")
    launcher = str(home / "stophium-launch")
    (home / "chrome").symlink_to(os.path.realpath(chrome))
    sealed, right, wrong = home / "shop.sealed", key("right"), key("wrong")
    profile = [f"--stophium-profile={sealed}", f"--stophium-key-file={right}"]

    browser = Browser(*profile, f"--user-data-dir={home / 'ignored'}")
    browser.log_in()
    folder = browser.folder()
    assert folder.stat().st_mode & 0o777 == 0o700
    assert leaks(folder), "The search finds a login while the profile is open"
    assert "Another browser" in refused(*profile)
    assert browser.close()[0] == 0
    assert not open_folders() and not (home / "ignored").exists() and not leaks(home)
    assert sealed.stat().st_mode & 0o777 == 0o600
    print("Logged in and closed. Nothing on disk or in memory shows the login")

    good = sealed.read_bytes()
    assert "key is wrong" in refused(profile[0], f"--stophium-key-file={wrong}")
    assert "needs a value" in refused("--stophium-profile", str(sealed))
    assert sealed.read_bytes() == good
    for damage, message in (
        (good[:40] + bytes([good[40] ^ 1]) + good[41:], "key is wrong"),
        (good[:-1] + bytes([good[-1] ^ 1]), "changed or is cut off"),
        (good[:-9], "changed or is cut off"),
        (good[: 57 + 65553], "is cut off"),
        (good + b"\0", "changed or is cut off"),
        (good[:16] + b"\1" + good[17:], "format 1"),
        (b"", "not an encrypted"),
    ):
        sealed.write_bytes(damage)
        errors = refused(*profile)
        assert message in errors, (message, errors)
        assert sealed.read_bytes() == damage and not open_folders()
    sealed.write_bytes(good)
    print("Refused a wrong key and changed files, and left them alone")

    reading, writing = os.pipe()
    reading = fcntl.fcntl(reading, fcntl.F_DUPFD, 10)
    key_pipe = os.readlink(f"/proc/self/fd/{reading}")
    os.write(writing, right.read_bytes())
    os.close(writing)
    browser = Browser(profile[0], f"--stophium-key-fd={reading}", pass_fds=[reading])
    os.close(reading)
    assert browser.logged_in()
    process = pathlib.Path(f"/proc/{browser.chrome()}")
    opened = [os.readlink(path) for path in (process / "fd").iterdir()]
    assert key_pipe not in opened and not [path for path in opened if "shop.sealed" in path]
    assert b"stophium-key" not in (process / "cmdline").read_bytes()
    os.killpg(browser.process.pid, signal.SIGTERM)
    os.kill(browser.chrome(), signal.SIGTERM)
    assert browser.wait()[0] == 0
    print("Still logged in, with the key from a file descriptor. Stopped by a signal to every process")

    browser = Browser(*profile)
    browser.open(url)
    os.killpg(browser.process.pid, signal.SIGKILL)
    assert browser.wait()[0] == -signal.SIGKILL and not open_folders()
    browser = Browser(*profile)
    assert browser.logged_in()
    os.kill(browser.chrome(), signal.SIGSEGV)
    assert browser.wait()[0] == -signal.SIGSEGV
    assert not open_folders() and not leaks(home) and not list(home.rglob("*.dmp"))
    print("Killed the client's process, then crashed the browser. Both saved, and left no copy or crash dump")

    browser = Browser(*profile, "--stophium-save-every=1")
    session = browser.open(url)
    for _ in range(2):
        before = sealed.stat().st_ino
        browser.run(session, PUT)
        until(lambda: sealed.stat().st_ino != before)
    guard = pathlib.Path(f"/proc/{browser.process.pid}/task/{browser.process.pid}/children").read_text().split()
    os.kill(int(guard[0]), signal.SIGKILL)
    assert browser.wait()[0] == -signal.SIGKILL and len(open_folders()) == 1
    browser = Browser(*profile)
    assert browser.logged_in()
    assert browser.run(browser.open(url), LOOK.replace('"login"', '"saved"'))[2] == "while open"
    shutil.rmtree(browser.folder(), ignore_errors=True)
    code, errors = browser.close()
    assert code == 1 and "Kept the last saved profile" in errors, errors
    print("Saved while open. Removed the folder that a killed run left, and never saved an emptied one")

    data = home / "data"
    keys = home / ".config/stophium/keys"
    auto = data / "stophium.sealed"
    ordinary = f"--user-data-dir={data}"
    (data / "Default").mkdir(parents=True)
    (data / "Default/Preferences").write_text('{"stophium_test": {"from": "client"}}')
    (data / "Local State").write_text("{}")
    (data / "notes.txt").write_text("not the browser's")
    browser = Browser(ordinary, "--remote-debugging-port=0")
    browser.log_in()
    port, path = (data / "DevToolsActivePort").read_text().split()
    with urllib.request.urlopen(f"http://127.0.0.1:{port}/json/version") as answer:
        assert json.load(answer)["webSocketDebuggerUrl"].endswith(path)
    assert "Another browser" in refused(ordinary)
    assert browser.close()[0] == 0
    assert sorted(os.listdir(data)) == ["notes.txt", "stophium.sealed", "stophium.sealed.lock"] and not leaks(home)
    (stored,) = keys.iterdir()
    assert keys.stat().st_mode & 0o777 == 0o700 and stored.stat().st_mode & 0o777 == 0o600
    assert command(ordinary, "--stophium-show-key") == f"{stored}\n"
    browser = Browser(ordinary)
    assert browser.logged_in()
    assert json.loads((browser.folder() / "Default/Preferences").read_text())["stophium_test"] == {"from": "client"}
    assert browser.close()[0] == 0
    print("A folder is encrypted with no option. The port file and the client's settings work")

    shutil.copytree(data, home / "copied")
    data.rename(home / "moved")
    for folder in ("copied", "moved"):
        browser = Browser(f"--user-data-dir={home / folder}")
        assert browser.logged_in()
        assert browser.close()[0] == 0
    (home / "moved").rename(data)
    assert len(list(keys.iterdir())) == 1
    good = auto.read_bytes()
    stored.rename(home / "backup")
    errors = refused(ordinary)
    assert "is missing" in errors and str(stored) in errors, errors
    assert auto.read_bytes() == good and not stored.exists()
    browser = Browser(ordinary, f"--stophium-key-file={home / 'backup'}")
    assert browser.logged_in()
    assert browser.close()[0] == 0
    (home / "backup").rename(stored)
    assert "Cannot open" in refused(f"--user-data-dir={home / 'new'}", "--stophium-key-file=/none") and not (home / "new").exists()
    print("Opened after a move and a copy. Refused without the key, and opened with its backup")

    assert "--stophium-decrypt" in refused(ordinary, "--stophium-no-encrypt")
    command(ordinary, "--stophium-decrypt")
    assert leaks(data) and not auto.exists() and not (data / "stophium.decrypted").exists()
    before = sorted(path.name for path in data.iterdir())
    browser = Browser(ordinary)
    assert browser.logged_in() and not open_folders()
    assert "Close the browser" in refused(ordinary, "--stophium-encrypt")
    code, errors = browser.close()
    assert code == 0 and errors.count("--stophium-encrypt") == 1 and leaks(data), errors
    command(ordinary, "--stophium-encrypt")
    assert not leaks(home) and (data / "notes.txt").exists() and not (data / "Default").exists()
    browser = Browser(ordinary)
    assert browser.logged_in()
    assert browser.close()[0] == 0
    print("Decrypted a folder, ran it unencrypted with a notice, and encrypted it again")

    known = len(list(keys.iterdir()))
    for name in ("playwright_chromiumdev_profile-abc", "puppeteer_dev_chrome_profile-abc", "browser-use-chrome-abc/profile"):
        browser = Browser(f"--user-data-dir={home / name}")
        browser.log_in()
        assert not open_folders() and leaks(home / name)
        code, errors = browser.close()
        assert code == 0 and "Stophium:" not in errors
        shutil.rmtree(home / name)
    assert len(list(keys.iterdir())) == known
    browser = Browser(f"--user-data-dir={home / 'deleted'}")
    browser.log_in()
    shutil.rmtree(home / "deleted")
    code, errors = browser.close()
    assert code == 0 and "nothing was saved" in errors and len(list(keys.iterdir())) == known
    print("Left the clients' throwaway folders alone. Kept no key for a deleted folder")

    plain = home / "plain"
    browser = Browser(f"--user-data-dir={plain}", "--stophium-no-encrypt")
    browser.log_in()
    assert os.path.realpath(f"/proc/{browser.process.pid}/exe") == os.path.realpath(chrome)
    imported = [f"--stophium-profile={home / 'imported.sealed'}", f"--stophium-key-file={right}"]
    assert "Close the browser" in refused(*imported, f"--stophium-import={plain}")
    assert browser.close()[0] == 0
    assert "unencrypted profile" in refused(*imported, f"--user-data-dir={plain}")
    command(*imported, f"--stophium-import={plain}")
    shutil.rmtree(plain)
    command(*imported, f"--stophium-new-key-file={wrong}")
    assert "key is wrong" in refused(*imported)
    browser = Browser(imported[0], f"--stophium-key-file={wrong}")
    assert browser.logged_in()
    assert browser.close()[0] == 0 and not open_folders()
    print("Switched encryption off. Imported that profile and changed its key")
    site.shutdown()
