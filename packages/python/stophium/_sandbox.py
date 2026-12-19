"""Why Chromium's sandbox cannot start on a host."""

from __future__ import annotations

import os
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Callable


def _read(path: str) -> str | None:
    try:
        return Path(path).read_text(encoding="utf-8").strip()
    except OSError:
        return None


@dataclass(frozen=True)
class Host:
    """What ``sandbox_blocker`` reads from the host, so tests can stand in for it."""

    platform: str
    uid: int | None
    read: Callable[[str], str | None]


def real_host() -> Host:
    """Describe this process and the machine it runs on."""
    uid = os.geteuid() if hasattr(os, "geteuid") else None
    return Host(platform=sys.platform, uid=uid, read=_read)


_NAMESPACES_OFF = (
    (
        "/proc/sys/kernel/unprivileged_userns_clone",
        "0",
        "unprivileged user namespaces are off (kernel.unprivileged_userns_clone = 0)",
    ),
    (
        "/proc/sys/user/max_user_namespaces",
        "0",
        "user namespaces are off (user.max_user_namespaces = 0)",
    ),
    (
        "/proc/sys/kernel/apparmor_restrict_unprivileged_userns",
        "1",
        "AppArmor blocks unprivileged user namespaces (apparmor_restrict_unprivileged_userns = 1)",
    ),
)


def sandbox_blocker(host: Host) -> str | None:
    """Why Chromium's sandbox cannot start on ``host``, or ``None`` when nothing stops it."""
    if not host.platform.startswith("linux"):
        return None
    if host.uid == 0:
        return "this process runs as root, and Chromium refuses to sandbox a root browser"
    for path, value, cause in _NAMESPACES_OFF:
        if host.read(path) == value:
            return cause
    return None


class SandboxError(RuntimeError):
    """Chromium reported that its sandbox could not start."""


_SANDBOX_FAILURES = (
    "Running as root without --no-sandbox is not supported",
    "No usable sandbox!",
    "The SUID sandbox helper binary was found, but is not configured correctly",
    "The SUID sandbox helper binary is missing",
    "Failed to move to new namespace",
)
"""What Chromium prints when its sandbox cannot start: as root, with no user namespaces and no
usable SUID helper, with a misconfigured or missing SUID helper, or when a namespace is refused."""


def sandbox_error(error: BaseException, host: Host) -> SandboxError | None:
    """Explain ``error`` when it carries Chromium's own sandbox failure, else return ``None``.

    The ``SandboxError`` names the opt-out, and what on ``host`` stops the sandbox when known.
    """
    text = str(error)
    if not any(failure in text for failure in _SANDBOX_FAILURES):
        return None
    blocker = sandbox_blocker(host)
    cause = "" if blocker is None else f": {blocker}"
    message = (
        f"Chromium could not start its sandbox{cause}. Run as a non-root user with user"
        " namespaces enabled, or pass sandbox=False to launch without the sandbox."
    )
    return SandboxError(message)
