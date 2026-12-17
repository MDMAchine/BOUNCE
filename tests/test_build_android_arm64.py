"""Static checks for the Android arm64 cross-compile scripts (card bounce-android-s2b-crosscompile-script-1217).

The build itself needs the NDK and ~10 min of CPU, so CI checks the script contract instead:
pinned NDK, every archive SHA-pinned in SOURCES.lock, LGPL-only FFmpeg flags, <= 8 jobs under run_heavy,
and the bounce-licgate gate wired on the produced .so set.
"""
import re
import unittest
from pathlib import Path

TP = Path(__file__).resolve().parents[1] / "third_party"
PS1 = TP / "build_android_arm64.ps1"
SH = TP / "ffmpeg_configure_android.sh"
LIBS = ["ffmpeg", "lame", "opus", "ogg", "vorbis", "soxr", "mac"]


class BuildAndroidArm64(unittest.TestCase):
    def setUp(self):
        self.assertTrue(PS1.is_file(), f"missing {PS1}")
        self.assertTrue(SH.is_file(), f"missing {SH}")
        self.ps1 = PS1.read_text(encoding="utf-8-sig")
        self.sh = SH.read_text(encoding="utf-8")

    def test_ndk_pinned(self):
        self.assertIn("27.0.12077973", self.ps1)
        self.assertIn("aarch64-linux-android", self.sh)
        self.assertIn("arm64-v8a", self.ps1)

    def test_every_archive_sha_pinned(self):
        pins = {m.group(2): m.group(1) for m in re.finditer(r"^([0-9a-f]{64})\s+(\S+)", (TP / "SOURCES.lock").read_text(), re.M)}
        archives = dict(re.findall(r"(\w+)='([^']+\.(?:tar\.xz|tar\.gz|zip))'", self.ps1))
        self.assertEqual(sorted(archives), sorted(LIBS))
        for lib, name in archives.items():
            self.assertIn(name, pins, f"{lib}: {name} not pinned in SOURCES.lock")
        self.assertIn("Get-FileHash", self.ps1)
        self.assertNotRegex(self.ps1 + self.sh, r"https?://(?!\S*ffmpeg\.org/legal)\S+\.(tar|zip)")  # offline only

    def test_lgpl_only(self):
        both = self.ps1 + self.sh
        for bad in ("--enable-gpl", "--enable-nonfree", "--enable-version3"):
            self.assertNotRegex(both, rf"^\s*[^#\n]*{bad}", f"{bad} on a non-comment line")
        for good in ("--disable-gpl", "--disable-nonfree", "--disable-version3", "--enable-shared"):
            self.assertIn(good, self.sh)

    def test_heavy_wrapped_max_8_jobs(self):
        self.assertIn("run_heavy.ps1", self.ps1)
        self.assertRegex(self.ps1, r"\[ValidateRange\(1,\s*8\)\]\[int\]\$Jobs")

    def test_licgate_runs_on_so_set(self):
        self.assertIn("bounce-licgate", self.ps1)
        self.assertIn("prefix_android_arm64", self.ps1)
        self.assertIn("libavcodec.so", self.ps1)

    def test_tar_path_backslashes_intact(self):
        # Line 73 once lost its backslashes: "\t" in "\tar.exe" became a TAB and "\System32" vanished,
        # so Windows bsdtar was never found and every .tar.* source failed to extract.
        self.assertTrue(r'& "$env:SystemRoot\System32\tar.exe" -xf' in self.ps1, "tar.exe path lost its backslashes")
        for name, text in (("ps1", self.ps1), ("sh", self.sh)):
            bad = [i + 1 for i, ln in enumerate(text.splitlines()) if re.search(r"[\x00-\x08\x09\x0b\x0c\x0e-\x1f]", ln)]
            self.assertEqual(bad, [], f"{name}: control char (e.g. TAB from a lost backslash) on lines {bad}")


if __name__ == "__main__":
    unittest.main()
