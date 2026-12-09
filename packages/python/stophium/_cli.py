"""Finding the ``stophium`` CLI."""

from __future__ import annotations

import os
import sysconfig
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Mapping

BINARY = "stophium.exe" if os.name == "nt" else "stophium"


def bundled_cli() -> Path | None:
    """Return the CLI a platform wheel installed into this environment's scripts folder.

    A ``pip install --user`` puts it in the user scripts folder instead.
    """
    for scheme in (sysconfig.get_default_scheme(), sysconfig.get_preferred_scheme("user")):
        path = Path(sysconfig.get_path("scripts", scheme)) / BINARY
        if path.is_file():
            return path
    return None


def cli_path(environ: Mapping[str, str]) -> str:
    """Return ``STOPHIUM_BIN``, else the bundled CLI, else ``stophium`` on ``PATH``."""
    explicit = environ.get("STOPHIUM_BIN")
    if explicit:
        return explicit
    bundled = bundled_cli()
    return str(bundled) if bundled else "stophium"
