# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Renderer guard driven through the LIVE entrypoint: the real bounce.exe wWinMain.

wWinMain (app/windows/runner/main.cpp) calls ApplyRenderGuard() before any Flutter object exists
and LogRenderGuardStarted() once the Flutter window is up. This test launches the built app under
each guard path (test seams from render_guard.h) and checks the app's own BOUNCE_RENDER_LOG:

- the "decision" line (mode, reason, probes, hook) proves the guard ran inside wWinMain;
- the "started" line's counters prove ANGLE's real D3D11CreateDevice calls went where the
  decision said (hardware untouched, redirected to WARP, or refused -> Flutter software renderer).

Exe: $BOUNCE_APP_EXE, else C:/MD_FastScratch/bounce_build/dist/BOUNCE/bounce.exe (tools/build_app.ps1
output). Run: python -m pytest tests/test_render_guard_live.py -v
"""

import json
import os
import subprocess
import tempfile
import time
from pathlib import Path

import pytest

DEFAULT_EXE = Path(r"C:\MD_FastScratch\bounce_build\dist\BOUNCE\bounce.exe")
BELOW_NORMAL = 0x00004000
START_TIMEOUT_S = 45


def app_exe() -> Path:
    env = os.environ.get("BOUNCE_APP_EXE")
    exe = Path(env) if env else DEFAULT_EXE
    if not exe.is_file():
        pytest.skip(f"built app not found: {exe} (run tools/build_app.ps1 or set BOUNCE_APP_EXE)")
    return exe


def launch(extra_env: dict) -> tuple[dict, dict]:
    """Start bounce.exe with extra_env, return (decision, started) log records for its pid."""
    exe = app_exe()
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith("BOUNCE_")}
    env.update(extra_env)
    with tempfile.TemporaryDirectory(prefix="bounce_rg_") as tmp:
        log = Path(tmp) / "render.jsonl"
        env["BOUNCE_RENDER_LOG"] = str(log)
        proc = subprocess.Popen([str(exe)], cwd=str(exe.parent), env=env,
                                creationflags=BELOW_NORMAL)
        try:
            recs: list = []
            t0 = time.monotonic()
            while time.monotonic() - t0 < START_TIMEOUT_S:
                if log.is_file():
                    recs = [json.loads(l) for l in log.read_text().splitlines() if l.strip()]
                    recs = [r for r in recs if r.get("pid") == proc.pid]
                    if any(r.get("event") == "started" for r in recs):
                        break
                if proc.poll() is not None:
                    break
                time.sleep(0.1)
        finally:
            proc.kill()
            proc.wait(timeout=15)
    by_event = {r["event"]: r for r in recs}
    assert "decision" in by_event, (
        f"no guard decision logged by wWinMain (exit={proc.returncode}, records={recs})")
    assert "started" in by_event, f"app never reached LogRenderGuardStarted: {recs}"
    print(f"\n  env={extra_env}\n  decision={by_event['decision']}\n  started={by_event['started']}")
    return by_event["decision"], by_event["started"]


def test_desktop_session_keeps_hardware():
    d, s = launch({})
    if d["remote_source"] == "system":
        pytest.skip("this session really is remote (SM_REMOTESESSION); hardware path not testable")
    assert (d["mode"], d["reason"], d["hardware_probe"], d["hook"]) == (
        "hardware", "default", "ok", "not_needed")
    assert s["d3d11_create_calls"] == 0  # hook not installed, nothing intercepted
    assert s["forced_warp"] == 0 and s["refused"] == 0


def test_remote_session_redirects_angle_to_warp():
    d, s = launch({"BOUNCE_TEST_REMOTE_SESSION": "1"})
    assert d["mode"] == "warp" and d["reason"] == "remote_session"
    assert d["remote_session"] is True and d["warp_probe"] == "ok" and d["hook"] == "installed"
    assert s["d3d11_create_calls"] >= 1, "ANGLE never reached the hooked D3D11CreateDevice"
    assert s["forced_warp"] == s["d3d11_create_calls"] and s["refused"] == 0


def test_failed_hardware_present_falls_back_to_warp():
    d, s = launch({"BOUNCE_TEST_D3D_FAIL": "hardware"})
    assert (d["mode"], d["reason"], d["hardware_probe"], d["warp_probe"], d["hook"]) == (
        "warp", "hardware_present_failed", "fail:test_seam", "ok", "installed")
    assert s["forced_warp"] >= 1 and s["refused"] == 0


def test_hardware_and_warp_failed_uses_software_renderer():
    d, s = launch({"BOUNCE_TEST_D3D_FAIL": "all"})
    assert (d["mode"], d["reason"], d["hook"]) == ("software", "hardware_and_warp_failed", "installed")
    assert s["refused"] >= 1, "ANGLE D3D11 attempts were not refused"
    assert s["forced_warp"] == 0 and s["refused"] == s["d3d11_create_calls"]


def test_support_override_software():
    d, s = launch({"BOUNCE_RENDERER": "software"})
    assert (d["mode"], d["reason"], d["override"]) == ("software", "override", "software")
    assert s["refused"] >= 1 and s["forced_warp"] == 0
