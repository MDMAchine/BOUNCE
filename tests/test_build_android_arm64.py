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


MSYS_BASH = Path("C:/MD_FastScratch/bounce_build/msys64/usr/bin/bash.exe")
ANDROID_PREFIX = "C:/MD_FastScratch/bounce_build/prefix_android_arm64"


def _pkgconfig_lines(sh):
    """The script's own PKG_CONFIG_* assignment lines (the ffmpeg case), in order."""
    return [ln.strip() for ln in sh.splitlines() if re.search(r"\bPKG_CONFIG_(LIBDIR|PATH|SYSROOT_DIR)=", ln)]


class AndroidPkgConfigIsolation(unittest.TestCase):
    """Card bounce-android-ffmpeg-opus-configure-1217: FFmpeg configure stopped at
    'opus not found using pkg-config' although opus.pc was in the Android prefix. MSYS2 pkg-config splits
    PKG_CONFIG_LIBDIR on ':', so 'C:/...' became 'C' + '/MD_FastScratch/...' (a non-existent MSYS path).
    The prefix must be handed over as a POSIX path, PKG_CONFIG_LIBDIR must be the only search dir, and
    PKG_CONFIG_PATH must be empty so no host MSYS2/Windows .pc can leak into the Android link."""

    def setUp(self):
        self.sh = SH.read_text(encoding="utf-8")
        self.lines = _pkgconfig_lines(self.sh)

    def test_libdir_is_posix_android_prefix_only(self):
        libdir = [ln for ln in self.lines if "PKG_CONFIG_LIBDIR=" in ln]
        self.assertEqual(len(libdir), 1, f"want exactly one PKG_CONFIG_LIBDIR line, got {libdir}")
        val = libdir[0].split("PKG_CONFIG_LIBDIR=", 1)[1]
        self.assertIn("cygpath -u", val, f"PKG_CONFIG_LIBDIR must be converted to a POSIX path: {val}")
        self.assertIn("$BA_PREFIX/lib/pkgconfig", val, f"PKG_CONFIG_LIBDIR must point at the Android prefix: {val}")
        self.assertNotRegex(val, r"[:;]\s*\$|/usr|/mingw|ucrt64|clang64", f"PKG_CONFIG_LIBDIR has a second dir: {val}")
        path = [ln for ln in self.lines if re.search(r"\bPKG_CONFIG_PATH=", ln)]
        self.assertEqual(path, ['export PKG_CONFIG_PATH=""'], f"PKG_CONFIG_PATH must be empty: {path}")

    @unittest.skipUnless(MSYS_BASH.is_file() and Path(ANDROID_PREFIX, "lib/pkgconfig/opus.pc").is_file(),
                         "needs the scratch MSYS2 and a cross-compiled Android prefix")
    def test_live_msys_pkgconfig_finds_android_opus(self):
        import subprocess
        snippet = "set -e; BA_PREFIX=%s; %s; pkg-config --modversion opus; pkg-config --variable=libdir opus" % (
            ANDROID_PREFIX, "; ".join(self.lines))
        r = subprocess.run([str(MSYS_BASH), "-lc", snippet], capture_output=True, text=True,
                           env={**__import__("os").environ, "MSYSTEM": "MSYS", "CHERE_INVOKING": "1"})
        print(f"\n[live pkg-config] rc={r.returncode} out={r.stdout.split()} err={r.stderr.strip()[-120:]!r}")
        self.assertEqual(r.returncode, 0, r.stderr)
        ver, libdir = r.stdout.split()
        self.assertEqual(ver, "1.6.1")
        self.assertEqual(libdir.lower(), (ANDROID_PREFIX + "/lib").lower())


def _pkg_config_flags(sh: str) -> str:
    """Value of the script's --pkg-config-flags= option ('' when absent), as FFmpeg configure would get it."""
    m = re.search(r"--pkg-config-flags=(\"[^\"]*\"|'[^']*'|\S+)", sh)
    return m.group(1).strip("\"'") if m else ""


class StaticPkgConfigLinkTest(unittest.TestCase):
    """vorbis.pc carries 'Requires.private: ogg'. We link the static libvorbis.a, so FFmpeg configure must ask
    pkg-config with --static; without it the link line drops -logg and lld fails on oggpack_* (the
    'vorbis not found' configure stop after 0cbf244)."""

    def setUp(self):
        self.sh = SH.read_text(encoding="utf-8")

    def test_configure_asks_pkgconfig_for_static_libs(self):
        flags = _pkg_config_flags(self.sh)
        print(f"\n[pkg-config-flags] {flags!r}")
        self.assertIn("--static", flags.split(), "configure must get --pkg-config-flags=--static")

    @unittest.skipUnless(MSYS_BASH.is_file() and Path(ANDROID_PREFIX, "lib/pkgconfig/vorbis.pc").is_file(),
                         "needs the scratch MSYS2 and a cross-compiled Android prefix")
    def test_live_vorbis_link_line_pulls_ogg(self):
        import subprocess
        lines = _pkgconfig_lines(self.sh)
        flags = _pkg_config_flags(self.sh)
        snippet = "set -e; BA_PREFIX=%s; %s; pkg-config %s --libs vorbis vorbisenc" % (
            ANDROID_PREFIX, "; ".join(lines), flags)
        r = subprocess.run([str(MSYS_BASH), "-lc", snippet], capture_output=True, text=True,
                           env={**__import__("os").environ, "MSYSTEM": "MSYS", "CHERE_INVOKING": "1"})
        libs = r.stdout.split()
        print(f"\n[live vorbis libs] flags={flags!r} rc={r.returncode} libs={libs} ogg={'-logg' in libs}")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("-lvorbis", libs)
        self.assertIn("-logg", libs, "static vorbis link line is missing -logg (oggpack_* unresolved)")


# Dry-run: PowerShell's own parser reads the script (nothing runs: no NDK, no MSYS2, no build). The AST gives
# the param block, the $Libs build order, the $Steps keys and the outer->inner (run_heavy) command line.
_PS_DRY = r"""
$ErrorActionPreference = 'Stop'
$t = $null; $e = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($env:BA_DRY_PS1, [ref]$t, [ref]$e)
function Get-Assign($name) {
  @($ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.AssignmentStatementAst] -and
    $n.Left -is [System.Management.Automation.Language.VariableExpressionAst] -and
    $n.Left.VariablePath.UserPath -eq $name }, $true))[0]
}
$steps = (Get-Assign 'Steps').FindAll({ param($n) $n -is [System.Management.Automation.Language.HashtableAst] }, $true) |
  Select-Object -First 1
[ordered]@{
  errors = @($e | ForEach-Object { "$($_.Extent.StartLineNumber): $($_.Message)" })
  params = @($ast.ParamBlock.Parameters | ForEach-Object { $_.Name.VariablePath.UserPath })
  libs   = @((Get-Assign 'Libs').Right.Expression.SafeGetValue())
  steps  = @($steps.KeyValuePairs | ForEach-Object { $_.Item1.Value })
  cmd    = (Get-Assign 'cmd').Right.Extent.Text
} | ConvertTo-Json -Compress -Depth 3
"""


def _ps_dry_run(path):
    import json, os, shutil, subprocess
    exe = shutil.which("powershell") or shutil.which("pwsh")
    if not exe:
        raise unittest.SkipTest("no PowerShell on PATH")
    r = subprocess.run([exe, "-NoProfile", "-NonInteractive", "-Command", _PS_DRY], capture_output=True, text=True,
                       env={**os.environ, "BA_DRY_PS1": str(path)}, timeout=60)
    assert r.returncode == 0, r.stderr
    return json.loads(r.stdout)


class BuildAndroidArm64DryRun(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.d = _ps_dry_run(PS1)
        print(f"\n[ps1 dry-run] errors={len(cls.d['errors'])} params={cls.d['params']} libs={cls.d['libs']} "
              f"steps={cls.d['steps']}")

    def test_parses_with_zero_errors(self):
        self.assertEqual(self.d["errors"], [])

    def test_param_block(self):
        self.assertEqual(self.d["params"], ["Root", "Jobs", "Api", "Ndk", "Only", "Inner"])

    def test_every_lib_has_a_step_in_dependency_order(self):
        libs = self.d["libs"]
        self.assertEqual(sorted(libs), sorted(LIBS))
        self.assertEqual(sorted(self.d["steps"]), sorted(libs), "a lib with no $Steps entry fails; a step not in $Libs never runs")
        pos = {lib: i for i, lib in enumerate(libs)}
        self.assertLess(pos["ogg"], pos["vorbis"], "vorbis links libogg")
        for dep in ("ogg", "vorbis", "opus", "soxr", "lame"):
            self.assertLess(pos[dep], pos["ffmpeg"], f"ffmpeg links {dep}, so {dep} must build first")

    def test_outer_call_forwards_every_param_to_inner(self):
        cmd = self.d["cmd"]
        for flag in ("-Inner", "-Root", "-Jobs $Jobs", "-Api $Api", "-Ndk", "$onlyArg"):
            self.assertIn(flag, cmd, f"run_heavy inner command drops {flag}: {cmd}")


if __name__ == "__main__":
    unittest.main()
