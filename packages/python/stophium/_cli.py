"""Finding the ``stophium`` CLI."""

from __future__ import annotations

import os
import sysconfig
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Mapping

BINARY = "stophium.exe" if os.name == "nt" else "stophium"


def cli_path(environ: Mapping[str, str]) -> str:
    """Return ``STOPHIUM_BIN``, else the bundled CLI, else ``stophium`` on ``PATH``.

    A platform wheel installs the CLI into this environment's scripts folder, or into the user
    scripts folder after a ``pip install --user``.
    """
    schemes = (sysconfig.get_default_scheme(), sysconfig.get_preferred_scheme("user"))
    bundled = (Path(sysconfig.get_path("scripts", scheme)) / BINARY for scheme in schemes)
    found = next((str(path) for path in bundled if path.is_file()), "stophium")
    return environ.get("STOPHIUM_BIN") or found
