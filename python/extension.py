"""Checks and unpacks a Chrome extension: extension.py <Web Store id | file.crx> [folder].

Prints the unpacked folder, for --load-extension. Needs openssl to check the signature.
"""

import base64
import hashlib
import io
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
import zipfile
import zlib

STORE = (
    "https://clients2.google.com/service/update2/crx"
    "?response=redirect&acceptformat=crx3&prodversion={}&x=id%3D{}%26uc"
)
DAMAGED = "The extension is damaged. Nothing was installed."


def fields(data):
    """Yield the number and bytes of each field in a protobuf message that has only bytes."""
    at = 0

    def varint():
        nonlocal at
        value = shift = 0
        while True:
            if at == len(data):
                sys.exit(DAMAGED)
            byte = data[at]
            at += 1
            value |= (byte & 127) << shift
            shift += 7
            if byte < 128:
                return value

    while at < len(data):
        key, size = varint(), varint()
        if key & 7 != 2 or at + size > len(data):
            sys.exit(DAMAGED)
        yield key >> 3, data[at : at + size]
        at += size


def signed(key, signature, data):
    with tempfile.TemporaryDirectory() as folder:
        pathlib.Path(folder, "key").write_bytes(key)
        pathlib.Path(folder, "signature").write_bytes(signature)
        command = ["openssl", "dgst", "-sha256", "-keyform", "DER", "-verify", "key", "-signature", "signature"]
        return subprocess.run(command, input=data, cwd=folder, capture_output=True).returncode == 0


def verify(crx):
    """Return the id, public key and archive of a CRX3 file signed by the key its id comes from."""
    if crx[:8] != b"Cr24\x03\0\0\0":
        sys.exit("This is not a CRX3 extension.")
    size = int.from_bytes(crx[8:12], "little")
    if 12 + size > len(crx):
        sys.exit(DAMAGED)
    header, archive = list(fields(crx[12 : 12 + size])), crx[12 + size :]
    about = b"".join(value for number, value in header if number == 10000)
    digest = b"".join(value for number, value in fields(about) if number == 1)
    message = b"CRX3 SignedData\0" + len(about).to_bytes(4, "little") + about + archive
    for number, value in header:
        if number in (2, 3):
            proof = dict(fields(value))
            key = proof.get(1, b"")
            if hashlib.sha256(key).digest()[:16] == digest and signed(key, proof.get(2, b""), message):
                return digest.hex().translate(str.maketrans("0123456789abcdef", "abcdefghijklmnop")), key, archive
    sys.exit("The extension's signature is wrong. Nothing was installed.")


def unpack(archive, key, folder):
    """Unpack the archive and return the extension's version and what it asks for."""
    with zipfile.ZipFile(io.BytesIO(archive)) as files:
        for name in files.namelist():
            if name.startswith("/") or "\\" in name or ".." in name.split("/"):
                sys.exit(f"The extension has an unsafe file name: {name!r}")
        files.extractall(folder)
    # Without the key, Chromium makes up an id from the folder's path.
    manifest = json.loads((folder / "manifest.json").read_text("utf-8-sig"))
    manifest["key"] = base64.b64encode(key).decode()
    (folder / "manifest.json").write_text(json.dumps(manifest, indent=2))
    sites = [site for script in manifest.get("content_scripts", []) for site in script.get("matches", [])]
    asked = [*manifest.get("permissions", []), *manifest.get("host_permissions", []), *sites]
    return manifest["version"], list(dict.fromkeys(map(str, asked)))


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    wanted = sys.argv[1]
    data = pathlib.Path(os.environ.get("XDG_DATA_HOME") or pathlib.Path.home() / ".local/share")
    home = pathlib.Path(sys.argv[2] if len(sys.argv) == 3 else data / "stophium-extensions").absolute()
    if re.fullmatch("[a-p]{32}", wanted):
        chrome = pathlib.Path(__file__).resolve().with_name("chrome")
        version = subprocess.check_output([chrome, "--version"], text=True).split()[-1]
        try:
            with urllib.request.urlopen(STORE.format(version, wanted), timeout=60) as reply:
                crx = reply.read()
        except urllib.error.URLError as error:
            sys.exit(f"The Web Store did not send {wanted}: {error}")
        if not crx:
            sys.exit(f"The Web Store has no {wanted} for Chromium {version}.")
    else:
        crx = pathlib.Path(wanted).read_bytes()
    name, key, archive = verify(crx)
    if wanted != name and re.fullmatch("[a-p]{32}", wanted):
        sys.exit(f"The Web Store sent {name} instead of {wanted}. Nothing was installed.")

    home.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=home, prefix=".") as temporary:
        unpacked = pathlib.Path(temporary, "extension")
        unpacked.mkdir()
        try:
            version, asked = unpack(archive, key, unpacked)
        except (AttributeError, FileNotFoundError, KeyError, TypeError, ValueError, zipfile.BadZipFile, zlib.error):
            sys.exit(DAMAGED)
        if not re.fullmatch(r"[0-9]+(\.[0-9]+)*", str(version)):
            sys.exit(f"The extension has a wrong version: {version!r}")
        folder = home / name / str(version)
        folder.parent.mkdir(exist_ok=True)
        if folder.exists():
            print("This version is already there and was left as it is.", file=sys.stderr)
        else:
            unpacked.rename(folder)

    print(f"{name} {version} gets, without asking:", *asked, file=sys.stderr)
    print(folder)


main()
