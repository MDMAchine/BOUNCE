"""Android app shell (SPEC.md:45,53,65): Flutter android/ host, Kotlin BounceService (mediaProcessing
FGS) owning the engine through JNI, Flutter UI talking only over a MethodChannel.

Static wiring checks; the emulator smoke run is in tools/android_smoke.ps1."""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
AND = ROOT / "app" / "android" / "app"
MANIFEST = AND / "src" / "main" / "AndroidManifest.xml"
KT = AND / "src" / "main" / "kotlin" / "com" / "mdmachine" / "bounce"
FFI = ROOT / "crates" / "bounce-ffi"


def _read(p: Path) -> str:
    assert p.is_file(), f"missing {p.relative_to(ROOT)}"
    return p.read_text(encoding="utf-8")


def test_manifest_declares_media_processing_fgs():
    m = _read(MANIFEST)
    assert 'android.permission.FOREGROUND_SERVICE"' in m
    assert "android.permission.FOREGROUND_SERVICE_MEDIA_PROCESSING" in m
    svc = re.search(r"<service[^>]*BounceService[^>]*>", m, re.S)
    assert svc, "no <service> for BounceService"
    assert 'android:foregroundServiceType="mediaProcessing"' in svc.group(0)


def test_application_id():
    g = (AND / "build.gradle.kts")
    assert 'applicationId = "com.mdmachine.bounce"' in _read(g)


def test_service_starts_foreground_with_media_processing():
    s = _read(KT / "BounceService.kt")
    assert "startForeground(" in s
    assert "FOREGROUND_SERVICE_TYPE_MEDIA_PROCESSING" in s
    assert "BounceNative" in s, "service must own the engine"


def test_kotlin_loads_core_ffi_and_jni_symbols_exist_in_rust():
    k = _read(KT / "BounceNative.kt")
    assert 'System.loadLibrary("bounce_core_ffi")' in k
    funs = re.findall(r"external fun (\w+)", k)
    assert len(funs) >= 2, funs
    rust = "".join(p.read_text(encoding="utf-8") for p in (FFI / "src").glob("*.rs"))
    missing = [f for f in funs if f"Java_com_mdmachine_bounce_BounceNative_{f}" not in rust]
    assert not missing, f"Kotlin externals with no Rust JNI export: {missing}"


def test_method_channel_names_match():
    a = _read(KT / "MainActivity.kt")
    d = _read(ROOT / "app" / "lib" / "android_shell.dart")
    ka = set(re.findall(r'MethodChannel\([^,]+,\s*"([^"]+)"', a))
    da = set(re.findall(r"MethodChannel\('([^']+)'", d))
    assert ka and ka == da, (ka, da)


def test_ffi_engine_is_optional_for_stub_android_build():
    c = _read(FFI / "Cargo.toml")
    assert re.search(r'default\s*=\s*\[\s*"engine"\s*\]', c)
    assert re.search(r"bounce-codec\s*=\s*\{[^}]*optional\s*=\s*true", c)
