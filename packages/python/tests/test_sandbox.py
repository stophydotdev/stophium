import pytest

from stophium._sandbox import Host, sandbox_blocker, sandbox_error

APPARMOR = "/proc/sys/kernel/apparmor_restrict_unprivileged_userns"
ROOT = "zygote_host_impl_linux.cc(100)] Running as root without --no-sandbox is not supported."


def _host(uid: int, files: dict[str, str] | None = None, platform: str = "linux") -> Host:
    found = files or {}
    return Host(platform=platform, uid=uid, read=found.get)


def test_nothing_blocks_a_non_root_linux_user_with_namespaces_on() -> None:
    assert sandbox_blocker(_host(1000)) is None
    assert sandbox_blocker(_host(1000, {APPARMOR: "0"})) is None
    assert sandbox_blocker(_host(0, platform="darwin")) is None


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
    error = sandbox_error(RuntimeError(ROOT), _host(uid, files))
    assert error is not None
    assert cause in str(error)
    assert "sandbox=False" in str(error)


def test_a_failure_that_is_not_about_the_sandbox_is_left_alone_even_as_root() -> None:
    missing = RuntimeError("BrowserType.launch: Executable doesn't exist at /opt/stophium/chrome")
    assert sandbox_error(missing, _host(0)) is None
    assert (
        sandbox_error(RuntimeError("Target page, context or browser has been closed"), _host(0))
        is None
    )


@pytest.mark.parametrize(
    "text",
    [
        ROOT,
        "[1:1:FATAL:zygote_host_impl_linux.cc(127)] No usable sandbox! Update your kernel",
        "The SUID sandbox helper binary was found, but is not configured correctly.",
        "The SUID sandbox helper binary is missing: /opt/stophium/chrome-sandbox Aborting now.",
        "Failed to move to new namespace: PID namespaces supported, Network namespace supported",
    ],
)
def test_chromiums_sandbox_errors_name_the_opt_out_and_the_host_cause_when_known(text: str) -> None:
    error = RuntimeError(
        f"BrowserType.launch: Target page, context or browser has been closed\n{text}"
    )
    as_root = sandbox_error(error, _host(0))
    assert as_root is not None
    assert "could not start its sandbox: this process runs as root" in str(as_root)
    unknown = sandbox_error(error, _host(1000))
    assert unknown is not None
    assert str(unknown).startswith("Chromium could not start its sandbox. Run as a non-root user")
    assert "sandbox=False" in str(unknown)
