// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Renderer guard: picks hardware D3D11, D3D11 WARP or the Flutter software renderer BEFORE the
// Flutter engine starts, so a Remote Desktop session or a GPU whose D3D11 present fails gets a
// visible window instead of a blank one.
//
// Why a guard is needed: the Flutter 3.32 Windows engine has no setting for this. Its last ANGLE
// "WARP" attempt does not actually request WARP (egl/manager.cc passes no device type), and the
// software renderer is used only when every ANGLE eglInitialize fails. ANGLE loads d3d11.dll at run
// time and resolves D3D11CreateDevice through flutter_windows.dll's KERNEL32!GetProcAddress import,
// so the guard patches that one import entry:
//   warp:     D3D11CreateDevice is redirected to D3D_DRIVER_TYPE_WARP (ANGLE renders on WARP);
//   software: D3D11CreateDevice fails, ANGLE fails, the engine uses its software renderer (GDI).
//
// Inputs (environment):
//   BOUNCE_RENDERER=auto|hardware|warp|software   user/support override (default auto)
//   BOUNCE_RENDER_LOG=<path>                      append one JSON line with the decision
//   BOUNCE_TEST_REMOTE_SESSION=1                  test seam: behave as if SM_REMOTESESSION != 0
//   BOUNCE_TEST_D3D_FAIL=hardware|all             test seam: make the hardware (or every) probe fail
//   BOUNCE_TEST_ADAPTER=software                  test seam: behave as if the only DXGI adapter is the
//                                                 Microsoft Basic Render Driver (VM, no GPU driver)
//
// Software-only adapter: when DXGI lists no hardware adapter, auto mode forces ANGLE onto WARP
// directly instead of letting the engine walk its hardware feature-level attempts first.

#ifndef RUNNER_RENDER_GUARD_H_
#define RUNNER_RENDER_GUARD_H_

#include <string>

enum class RenderMode { kHardware, kWarp, kSoftware };

struct RenderInputs {
  std::string override_mode;  // "", "auto", "hardware", "warp", "software"
  bool remote_session = false;
  bool software_adapter = false;  // DXGI lists only software adapters (Basic Render Driver)
  bool hardware_ok = true;  // hardware D3D11 device + swap chain + Present succeeded
  bool warp_ok = true;      // WARP D3D11 device + swap chain + Present succeeded
};

struct RenderDecision {
  RenderMode mode = RenderMode::kHardware;
  std::string reason;
};

// Pure decision; no system calls.
RenderDecision ChooseRenderMode(const RenderInputs& in);

const char* RenderModeName(RenderMode m);

// Probes the system (honouring the test seams), decides, installs the D3D11 hook for warp/software,
// and writes the BOUNCE_RENDER_LOG line. Call at the top of wWinMain, before any Flutter object.
RenderDecision ApplyRenderGuard();

// Appends the post-start counters (D3D11CreateDevice calls seen by the hook) to BOUNCE_RENDER_LOG.
void LogRenderGuardStarted();

#endif  // RUNNER_RENDER_GUARD_H_
