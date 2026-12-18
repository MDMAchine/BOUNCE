"""Renderer guard, software-only D3D11 adapter: auto mode must force ANGLE onto WARP and paint.

Launches the built bounce.exe with BOUNCE_TEST_ADAPTER=software (test seam: behave as if the only
D3D11 adapter is the Microsoft Basic Render Driver), reads BOUNCE_RENDER_LOG and grabs the window.
Set BOUNCE_EXE to the bounce.exe under test (default: this checkout's app build).
Run: python -m pytest tests/test_render_guard_warp.py -q
"""
import ctypes
import json
import os
import pathlib
import subprocess
import tempfile
import time

import pytest

ROOT = pathlib.Path(__file__).resolve().parents[1]
EXE = pathlib.Path(os.environ.get("BOUNCE_EXE", ROOT / "app/build/windows/x64/runner/Release/bounce.exe"))
STOP_JOB = pathlib.Path.home() / ".claude/hooks/stop_job.ps1"


def _ps(*args):
    subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(STOP_JOB), *args],
                   capture_output=True, timeout=60)


def _window_of(pid, timeout=10.0):
    user32 = ctypes.windll.user32
    found = []
    proto = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)

    def cb(hwnd, _):
        owner = ctypes.c_ulong()
        user32.GetWindowThreadProcessId(ctypes.c_void_p(hwnd), ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(ctypes.c_void_p(hwnd)):
            found.append(hwnd)
        return True

    end = time.time() + timeout
    while time.time() < end and not found:
        user32.EnumWindows(proto(cb), 0)
        time.sleep(0.25)
    return found[0] if found else None


def _paint_stats(hwnd):
    from PIL import ImageGrab

    rect = (ctypes.c_long * 4)()
    ctypes.windll.user32.SetForegroundWindow(ctypes.c_void_p(hwnd))
    time.sleep(0.5)
    ctypes.windll.user32.GetWindowRect(ctypes.c_void_p(hwnd), rect)
    img = ImageGrab.grab(bbox=tuple(rect), all_screens=True).convert("RGB")
    w, h = img.size
    px = [img.getpixel((x, y)) for y in range(40, h - 8, 4) for x in range(8, w - 8, 4)]
    nonblack = sum(1 for p in px if sum(p) > 30)
    return img, len(px), nonblack, len(set(px))


@pytest.mark.skipif(os.name != "nt" or not EXE.exists(), reason="needs a Windows bounce.exe build")
def test_software_only_adapter_forces_angle_warp_and_paints():
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="bounce_warp_"))
    log = tmp / "render.jsonl"
    env = {k: v for k, v in os.environ.items() if not k.startswith("BOUNCE_")}
    env.update(BOUNCE_RENDER_LOG=str(log), BOUNCE_TEST_ADAPTER="software")
    proc = subprocess.Popen([str(EXE)], cwd=EXE.parent, env=env)
    _ps("-Register", "-ProcessId", str(proc.pid), "-Cmd", f"{EXE} (software adapter test)",
        "-Log", str(log), "-Cwd", str(EXE.parent), "-Session", "test_render_guard_warp")
    try:
        hwnd = _window_of(proc.pid)
        assert hwnd, "bounce.exe showed no window"
        time.sleep(5)
        img, n, nonblack, colours = _paint_stats(hwnd)
        img.save(tmp / "window.png")
    finally:
        _ps("-ProcessId", str(proc.pid))
        if proc.poll() is None:
            proc.wait(timeout=10)
    events = {e["event"]: e for e in map(json.loads, log.read_text().splitlines())} if log.exists() else {}
    decision, started = events.get("decision", {}), events.get("started", {})
    print(f"\nscreenshot={tmp / 'window.png'}")
    print(f"decision={decision}")
    print(f"started={started}")
    print(f"paint: samples={n} nonblack={nonblack} ({nonblack / max(n, 1):.3f}) distinct_colours={colours}")
    assert decision.get("adapter") == "software_only", decision
    assert decision.get("mode") == "warp" and decision.get("reason") == "software_adapter", decision
    assert decision.get("hook") == "installed", decision
    assert started.get("forced_warp", 0) >= 1 and started.get("refused", 1) == 0, started
    assert nonblack / max(n, 1) > 0.95 and colours >= 20, (n, nonblack, colours)
