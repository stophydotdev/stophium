import asyncio
import os
import sys
from pathlib import Path

import pytest

from stophium import install, install_async


def test_install_reuses_the_cached_browser(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    root = Path(__file__).resolve().parents[3]
    binary = os.environ.get("STOPHIUM_BIN", str(root / "target/debug/stophium"))
    monkeypatch.setenv("STOPHIUM_BIN", binary)
    monkeypatch.setenv("STOPHIUM_DOWNLOAD_URL", "http://127.0.0.1:9")
    home = tmp_path / "browser cache"
    monkeypatch.setenv("STOPHIUM_HOME", str(home))
    monkeypatch.setenv("PATH", str(tmp_path))
    version = (root / "chromium/VERSION").read_text(encoding="utf-8").strip()
    executable = "Chromium.app/Contents/MacOS/Chromium" if sys.platform == "darwin" else "chrome"
    browser = home / "browser" / version / executable
    browser.parent.mkdir(parents=True)
    browser.touch()

    assert install() == str(browser)
    assert asyncio.run(install_async()) == str(browser)


def test_install_reports_cli_errors(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    fake = tmp_path / "stophium"
    _ = fake.write_text("#!/bin/sh\necho 'checksum mismatch' >&2\nexit 1\n", encoding="utf-8")
    fake.chmod(0o755)
    monkeypatch.setenv("STOPHIUM_BIN", str(fake))

    message = "stophium install exited with 1: checksum mismatch"
    with pytest.raises(RuntimeError, match=message):
        _ = install()
    with pytest.raises(RuntimeError, match=message):
        _ = asyncio.run(install_async())

    _ = fake.write_text("#!/bin/sh\necho\n", encoding="utf-8")
    with pytest.raises(ValueError, match="no browser path"):
        _ = install()
