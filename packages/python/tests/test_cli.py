import sysconfig
from pathlib import Path

import pytest

from stophium._cli import BINARY, cli_path


def test_cli_path_prefers_stophium_bin_then_the_wheel_then_path(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    def scripts(_name: str, _scheme: str) -> str:
        return str(tmp_path)

    monkeypatch.setattr(sysconfig, "get_path", scripts)
    assert cli_path({}) == "stophium"

    (tmp_path / BINARY).touch()
    assert cli_path({}) == str(tmp_path / BINARY)

    assert cli_path({"STOPHIUM_BIN": "/opt/stophium"}) == "/opt/stophium"
