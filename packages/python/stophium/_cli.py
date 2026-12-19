"""Finding and running the ``stophium`` CLI."""

from __future__ import annotations

import asyncio
import contextlib
import os
import subprocess
import sysconfig
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Mapping

BINARY = "stophium.exe" if os.name == "nt" else "stophium"

CANCEL_GRACE_SECONDS = 2.0


def cli_path(environ: Mapping[str, str]) -> str:
    """Return ``STOPHIUM_BIN``, else the bundled CLI, else ``stophium`` on ``PATH``.

    A platform wheel installs the CLI into this environment's scripts folder, or into the user
    scripts folder after a ``pip install --user``.
    """
    schemes = (sysconfig.get_default_scheme(), sysconfig.get_preferred_scheme("user"))
    bundled = (Path(sysconfig.get_path("scripts", scheme)) / BINARY for scheme in schemes)
    found = next((str(path) for path in bundled if path.is_file()), "stophium")
    return environ.get("STOPHIUM_BIN") or found


def run(command: str, *args: str) -> str:
    """Return CLI output, reporting a failed command with its diagnostic."""
    result = subprocess.run(  # noqa: S603 the configured CLI, an argument list, no shell
        [cli_path(os.environ), command, *args], check=False, capture_output=True
    )
    return _output(command, result.returncode, result.stdout, result.stderr)


async def run_async(command: str, *args: str) -> str:
    """Run a CLI command without blocking the event loop.

    Cancelling the call ends the CLI before the cancellation propagates, even when the caller
    cancels again while it waits.
    """
    pipe = asyncio.subprocess.PIPE
    process = await asyncio.create_subprocess_exec(
        cli_path(os.environ), command, *args, stdout=pipe, stderr=pipe
    )
    try:
        stdout, stderr = await process.communicate()
    except BaseException:
        ending = asyncio.create_task(_end(process))
        while not ending.done():
            with contextlib.suppress(asyncio.CancelledError):
                await asyncio.shield(ending)
        raise
    return _output(command, process.returncode, stdout, stderr)


async def _end(process: asyncio.subprocess.Process) -> None:
    """Terminate the CLI, kill it if it outlives ``CANCEL_GRACE_SECONDS``, and reap it."""
    with contextlib.suppress(ProcessLookupError):
        process.terminate()
    try:
        await asyncio.wait_for(process.wait(), CANCEL_GRACE_SECONDS)
    except TimeoutError:
        with contextlib.suppress(ProcessLookupError):
            process.kill()
        await process.wait()


def _output(command: str, code: int | None, stdout: bytes, stderr: bytes) -> str:
    if code != 0:
        message = (
            f"stophium {command} exited with {code}: {stderr.decode(errors='replace').strip()}"
        )
        raise RuntimeError(message)
    return stdout.decode()
