"""Checks python/extension.py with extensions signed here. Needs openssl."""

import hashlib
import io
import json
import pathlib
import subprocess
import sys
import tempfile
import zipfile

SCRIPT = pathlib.Path(__file__).parent.parent / "python/extension.py"
MANIFEST = json.dumps({"manifest_version": 3, "name": "test", "version": "1.2", "permissions": ["storage"]})
folder = tempfile.TemporaryDirectory()
root = pathlib.Path(folder.name)


def openssl(*command, data=b""):
    return subprocess.run(["openssl", *command], input=data, cwd=root, check=True, capture_output=True).stdout


def field(number, value):
    out = b""
    for part in (number << 3 | 2, len(value)):
        while part > 127:
            out += bytes([part & 127 | 128])
            part >>= 7
        out += bytes([part])
    return out + value


def pack(number, algorithm, option, names=(), digest=None, manifest=MANIFEST):
    openssl("genpkey", "-algorithm", algorithm, "-pkeyopt", option, "-out", "private")
    key = openssl("pkey", "-in", "private", "-pubout", "-outform", "DER")
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, "w") as files:
        for name in (*(["manifest.json"] if manifest else []), *names):
            files.writestr(name, manifest)
    about = field(1, digest or hashlib.sha256(key).digest()[:16])
    message = b"CRX3 SignedData\0" + len(about).to_bytes(4, "little") + about + archive.getvalue()
    signature = openssl("dgst", "-sha256", "-sign", "private", data=message)
    header = field(number, field(1, key) + field(2, signature)) + field(10000, about)
    return b"Cr24" + (3).to_bytes(4, "little") + len(header).to_bytes(4, "little") + header + archive.getvalue()


def unpack(crx):
    (root / "test.crx").write_bytes(crx)
    command = [sys.executable, SCRIPT, root / "test.crx", root / "out"]
    return subprocess.run(command, capture_output=True, text=True)


RSA = (2, "RSA", "rsa_keygen_bits:2048")
for kind in (RSA, (3, "EC", "ec_paramgen_curve:P-256")):
    done = unpack(pack(*kind))
    assert done.returncode == 0, done.stderr
    unpacked = pathlib.Path(done.stdout.strip())
    assert json.loads((unpacked / "manifest.json").read_text())["key"]
    assert "storage" in done.stderr

good = pack(*RSA)
before = sorted((root / "out").rglob("*"))
for bad, reason in (
    (good[:-1] + bytes([good[-1] ^ 1]), "signature is wrong"),
    (good + b"more", "signature is wrong"),
    (pack(*RSA, digest=b"0" * 16), "signature is wrong"),
    (pack(*RSA, names=["../escaped"]), "unsafe file name"),
    (pack(*RSA, names=["/escaped"]), "unsafe file name"),
    (pack(*RSA, manifest=MANIFEST.replace("1.2", "../1")), "wrong version"),
    (good[:-1], "signature is wrong"),
    (good[:10], "is damaged"),
    (good[:20], "is damaged"),
    (good[:8] + (1).to_bytes(4, "little") + b"\x92", "is damaged"),
    (good[:8] + (2).to_bytes(4, "little") + b"\x12\x05", "is damaged"),
    (pack(*RSA, manifest=""), "is damaged"),
    (pack(*RSA, manifest="[]"), "is damaged"),
    (pack(*RSA, manifest="{"), "is damaged"),
    (pack(*RSA, manifest="{}"), "is damaged"),
    (b"PK" + good, "not a CRX3"),
):
    done = unpack(bad)
    assert done.returncode and reason in done.stderr and "Traceback" not in done.stderr, (reason, done.stderr)
assert sorted((root / "out").rglob("*")) == before
assert not (root / "escaped").exists()
