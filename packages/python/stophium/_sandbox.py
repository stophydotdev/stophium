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
    """Chromium could not start because the host stops its sandbox."""


def sandbox_error(host: Host) -> SandboxError | None:
    """Name the cause and the opt-out in a ``SandboxError`` when ``host`` stops the sandbox."""
    blocker = sandbox_blocker(host)
    if blocker is None:
        return None
    message = (
        f"Chromium could not start its sandbox: {blocker}. Run as a non-root user with user"
        " namespaces enabled, or pass sandbox=False to launch without the sandbox."
    )
    return SandboxError(message)
