import asyncio
import os
import sysconfig
from pathlib import Path

import pytest

from stophium import _cli
from stophium._cli import BINARY, cli_path, run_async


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


@pytest.mark.parametrize(
    ("trap", "cancels"),
    [("", 1), ("trap '' TERM\n", 1), ("trap '' TERM\n", 2)],
    ids=["terminated", "killed", "killed-despite-a-second-cancel"],
)
def test_a_cancelled_call_ends_and_reaps_the_cli(
    trap: str, cancels: int, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    pid_file = tmp_path / "pid"
    fake = tmp_path / "stophium"
    _ = fake.write_text(f"#!/bin/sh\n{trap}echo $$ > {pid_file}\nexec sleep 30\n", encoding="utf-8")
    fake.chmod(0o755)
    monkeypatch.setenv("STOPHIUM_BIN", str(fake))
    monkeypatch.setattr(_cli, "CANCEL_GRACE_SECONDS", 0.2)

    async def cancel() -> int:
        call = asyncio.create_task(run_async("args"))
        for _ in range(500):
            if pid_file.exists() and pid_file.read_text(encoding="utf-8").endswith("\n"):
                break
            await asyncio.sleep(0.01)
        _ = call.cancel()
        for _ in range(cancels - 1):
            await asyncio.sleep(0.1)
            _ = call.cancel()
        with pytest.raises(asyncio.CancelledError):
            await call
        return int(pid_file.read_text(encoding="utf-8"))

    pid = asyncio.run(cancel())
    with pytest.raises(ProcessLookupError):
        os.kill(pid, 0)
