import pytest

from stophium._sandbox import Host, sandbox_blocker, sandbox_error

APPARMOR = "/proc/sys/kernel/apparmor_restrict_unprivileged_userns"


def _host(uid: int, files: dict[str, str] | None = None, platform: str = "linux") -> Host:
    found = files or {}
    return Host(platform=platform, uid=uid, read=found.get)


def test_nothing_blocks_a_non_root_linux_user_with_namespaces_on() -> None:
    assert sandbox_blocker(_host(1000)) is None
    assert sandbox_blocker(_host(1000, {APPARMOR: "0"})) is None
    assert sandbox_blocker(_host(0, platform="darwin")) is None
    assert sandbox_error(_host(1000)) is None


@pytest.mark.parametrize(
    ("uid", "files", "cause"),
    [
        (0, {}, "runs as root"),
        (1000, {"/proc/sys/kernel/unprivileged_userns_clone": "0"}, "unprivileged_userns_clone"),
        (1000, {"/proc/sys/user/max_user_namespaces": "0"}, "max_user_namespaces = 0"),
        (1000, {APPARMOR: "1"}, "AppArmor"),
    ],
)
def test_root_and_each_switch_that_turns_namespaces_off_block_the_sandbox(
    uid: int, files: dict[str, str], cause: str
) -> None:
    assert cause in (sandbox_blocker(_host(uid, files)) or "")
    error = sandbox_error(_host(uid, files))
    assert error is not None
    assert cause in str(error)
    assert "sandbox=False" in str(error)
