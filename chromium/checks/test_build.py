"""Check Linux browser packaging without downloading Chromium or running a cross-built binary."""

import os
import platform
import shutil
import subprocess
import tarfile
import tempfile
import time
import unittest
from pathlib import Path

CHROMIUM = Path(__file__).resolve().parents[1]
SCRIPT = CHROMIUM / "build.sh"
VERSION = (CHROMIUM / "VERSION").read_text().strip()


@unittest.skipUnless(
    platform.system() == "Linux" and platform.machine() == "x86_64", "Linux x64"
)
class BrowserBuild(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.out = self.work / "src/out/release"
        self.out.mkdir(parents=True)
        for name in (
            "icudtl.dat",
            "v8_context_snapshot.bin",
            "resources.pak",
            "vk_swiftshader_icd.json",
        ):
            (self.out / name).touch()
        (self.out / "locales").mkdir()
        self.binaries = (
            "chrome",
            "chrome_crashpad_handler",
            "libEGL.so",
            "libGLESv2.so",
            "libvk_swiftshader.so",
            "libvulkan.so.1",
            "libstophium_block.so",
        )
        for name in self.binaries:
            shutil.copy("/bin/true", self.out / name)

    def mark_arm64(self, name):
        machine_offset = 18
        em_aarch64 = 183
        with (self.out / name).open("r+b") as elf:
            elf.seek(machine_offset)
            elf.write(em_aarch64.to_bytes(2, "little"))

    def pack(self, target, *options):
        return subprocess.run(
            [SCRIPT, "pack", self.work, "release", *options],
            env={**os.environ, "STOPHIUM_PLATFORM": target},
            capture_output=True,
            text=True,
            check=False,
        )

    def test_native_archive_keeps_its_license_and_rejects_a_mixed_replacement(self):
        built = self.pack("linux-x64")
        self.assertEqual(built.returncode, 0, built.stderr)
        path = self.work / f"stophium-chromium-{VERSION}-linux-x64.tar.gz"
        original = path.read_bytes()
        with tarfile.open(path) as archive:
            self.assertEqual(
                archive.extractfile("LICENSE").read(),
                (CHROMIUM.parent / "LICENSE").read_bytes(),
            )
            self.assertTrue(archive.getmember("chrome").mode & 0o111)
        self.mark_arm64("libstophium_block.so")
        failed = self.pack("linux-x64")
        self.assertNotEqual(failed.returncode, 0)
        self.assertIn("libstophium_block.so", failed.stderr)
        self.assertEqual(original, path.read_bytes())

    def test_arm_target_refuses_the_host_browser_before_stripping(self):
        failed = self.pack("linux-arm64")
        self.assertNotEqual(failed.returncode, 0)
        self.assertIn("chrome is not a linux-arm64 binary", failed.stderr)
        self.assertFalse(list(self.work.glob("*.tar.gz")))

    def test_arm_dry_run_selects_the_installers_archive_name(self):
        for name in self.binaries:
            self.mark_arm64(name)
        result = self.pack("linux-arm64", "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"stophium-chromium-{VERSION}-linux-arm64.tar.gz", result.stdout)
        self.assertFalse(list(self.work.glob("*.tar.gz")))

    @unittest.skipUnless(shutil.which("zstd"), "checkpoint compression needs zstd")
    def test_only_a_timeout_can_pass_an_unfinished_build_to_the_next_runner(self):
        disk = self.work / "volume"
        checkout = disk / "work"
        tools = checkout / "depot_tools"
        tools.mkdir(parents=True)
        (checkout / ".gclient").touch()
        output = checkout / "src/out/release"
        output.mkdir(parents=True)
        state = output / ".ninja_log"
        state.write_text("completed work")
        timestamp = state.stat().st_mtime_ns
        (output / "linked").symlink_to(state.name)
        command = tools / "autoninja"
        command.write_text('#!/bin/sh\nexit "$RESULT"\n')
        command.chmod(0o755)
        env = dict(
            os.environ,
            RUNNER_TEMP=str(self.work),
            RUNNER_ENVIRONMENT="github-hosted",
            RUNNER_OS="Linux",
            RUNNER_ARCH="X64",
            GITHUB_WORKSPACE=str(CHROMIUM.parent),
            GITHUB_OUTPUT=str(self.work / "result"),
            STARTED=str(int(time.time())),
        )
        script = CHROMIUM / "hosted.sh"
        checkpoint = disk / "checkpoint.tar.zst"
        for code, stage in (("2", "1"), ("124", "4")):
            result = subprocess.run(
                [script, "compile", stage],
                check=False,
                capture_output=True,
                env=dict(env, RESULT=code),
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(checkpoint.exists())
        subprocess.run(
            [script, "compile", "1"], env=dict(env, RESULT="124"), check=True
        )
        self.assertEqual((self.work / "result").read_text(), "complete=false\n")
        checkout.rename(disk / "first")
        fake_bin = self.work / "bin"
        fake_bin.mkdir()
        (fake_bin / "sudo").symlink_to("/bin/true")
        subprocess.run(
            [script, "resume"],
            env=dict(env, PATH=f"{fake_bin}:{env['PATH']}"),
            check=True,
        )
        self.assertEqual(state.stat().st_mtime_ns, timestamp)
        self.assertEqual((output / "linked").read_text(), "completed work")
        self.assertTrue(os.access(command, os.X_OK))
        self.assertFalse(checkpoint.exists())
