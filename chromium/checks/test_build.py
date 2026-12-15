"""Check Linux browser packaging without downloading Chromium or running a cross-built binary."""

import os
import platform
import shutil
import subprocess
import tarfile
import tempfile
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
