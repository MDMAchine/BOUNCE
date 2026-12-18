// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#include "render_guard.h"

#include <windows.h>
#include <d3d11.h>
#include <dxgi1_2.h>

#pragma comment(lib, "dxgi.lib")

#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>

namespace {

using D3D11CreateDeviceFn = HRESULT(WINAPI*)(IDXGIAdapter*, D3D_DRIVER_TYPE, HMODULE, UINT,
                                             const D3D_FEATURE_LEVEL*, UINT, UINT, ID3D11Device**,
                                             D3D_FEATURE_LEVEL*, ID3D11DeviceContext**);
using GetProcAddressFn = FARPROC(WINAPI*)(HMODULE, LPCSTR);

RenderMode g_mode = RenderMode::kHardware;
GetProcAddressFn g_real_get_proc_address = nullptr;
D3D11CreateDeviceFn g_real_create_device = nullptr;
std::atomic<int> g_create_calls{0};
std::atomic<int> g_forced_warp{0};
std::atomic<int> g_refused{0};

std::string Env(const char* name) {
  char* value = nullptr;
  size_t len = 0;
  if (_dupenv_s(&value, &len, name) != 0 || value == nullptr) return {};
  std::string out(value);
  free(value);
  return out;
}

std::string Lower(std::string s) {
  for (char& c : s) c = static_cast<char>(tolower(static_cast<unsigned char>(c)));
  return s;
}

HRESULT WINAPI HookedD3D11CreateDevice(IDXGIAdapter* adapter, D3D_DRIVER_TYPE type, HMODULE sw,
                                       UINT flags, const D3D_FEATURE_LEVEL* levels, UINT n,
                                       UINT sdk, ID3D11Device** device, D3D_FEATURE_LEVEL* level,
                                       ID3D11DeviceContext** context) {
  g_create_calls++;
  if (g_mode == RenderMode::kSoftware) {
    // Fail every ANGLE D3D11 attempt so the engine falls back to its software renderer.
    g_refused++;
    if (device) *device = nullptr;
    if (context) *context = nullptr;
    return DXGI_ERROR_UNSUPPORTED;
  }
  if (g_mode == RenderMode::kWarp) {
    // An explicit adapter needs D3D_DRIVER_TYPE_UNKNOWN; WARP needs no adapter.
    g_forced_warp++;
    return g_real_create_device(nullptr, D3D_DRIVER_TYPE_WARP, nullptr, flags, levels, n, sdk,
                                device, level, context);
  }
  return g_real_create_device(adapter, type, sw, flags, levels, n, sdk, device, level, context);
}

FARPROC WINAPI HookedGetProcAddress(HMODULE module, LPCSTR name) {
  FARPROC real = g_real_get_proc_address(module, name);
  if (real != nullptr && !IS_INTRESOURCE(name) && strcmp(name, "D3D11CreateDevice") == 0) {
    g_real_create_device = reinterpret_cast<D3D11CreateDeviceFn>(real);
    return reinterpret_cast<FARPROC>(&HookedD3D11CreateDevice);
  }
  return real;
}

// Points flutter_windows.dll's KERNEL32!GetProcAddress import at HookedGetProcAddress.
bool PatchFlutterGetProcAddress() {
  auto* base = reinterpret_cast<BYTE*>(GetModuleHandleW(L"flutter_windows.dll"));
  if (base == nullptr) return false;
  auto* dos = reinterpret_cast<IMAGE_DOS_HEADER*>(base);
  auto* nt = reinterpret_cast<IMAGE_NT_HEADERS*>(base + dos->e_lfanew);
  const IMAGE_DATA_DIRECTORY& dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
  if (dir.VirtualAddress == 0) return false;
  for (auto* imp = reinterpret_cast<IMAGE_IMPORT_DESCRIPTOR*>(base + dir.VirtualAddress);
       imp->Name != 0; ++imp) {
    if (_stricmp(reinterpret_cast<char*>(base + imp->Name), "KERNEL32.dll") != 0) continue;
    auto* names = reinterpret_cast<IMAGE_THUNK_DATA*>(base + imp->OriginalFirstThunk);
    auto* slots = reinterpret_cast<IMAGE_THUNK_DATA*>(base + imp->FirstThunk);
    for (; names->u1.AddressOfData != 0; ++names, ++slots) {
      if (IMAGE_SNAP_BY_ORDINAL(names->u1.Ordinal)) continue;
      auto* by_name = reinterpret_cast<IMAGE_IMPORT_BY_NAME*>(base + names->u1.AddressOfData);
      if (strcmp(reinterpret_cast<char*>(by_name->Name), "GetProcAddress") != 0) continue;
      DWORD old = 0;
      if (!VirtualProtect(&slots->u1.Function, sizeof(slots->u1.Function), PAGE_READWRITE, &old)) {
        return false;
      }
      g_real_get_proc_address = reinterpret_cast<GetProcAddressFn>(slots->u1.Function);
      slots->u1.Function = reinterpret_cast<ULONG_PTR>(&HookedGetProcAddress);
      VirtualProtect(&slots->u1.Function, sizeof(slots->u1.Function), old, &old);
      return true;
    }
  }
  return false;
}

// Creates a D3D11 device of `type`, a flip swap chain on a hidden window, and presents one frame.
// Returns "ok" or "fail:<step>:0x<hr>".
std::string ProbeD3D11(D3D_DRIVER_TYPE type) {
  ID3D11Device* device = nullptr;
  ID3D11DeviceContext* context = nullptr;
  HRESULT hr = D3D11CreateDevice(nullptr, type, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr,
                                 0, D3D11_SDK_VERSION, &device, nullptr, &context);
  char buf[64];
  if (FAILED(hr)) {
    snprintf(buf, sizeof(buf), "fail:device:0x%08lx", static_cast<unsigned long>(hr));
    return buf;
  }
  std::string result = "ok";
  IDXGIDevice* dxgi_device = nullptr;
  IDXGIAdapter* adapter = nullptr;
  IDXGIFactory2* factory = nullptr;
  IDXGISwapChain1* swap = nullptr;
  WNDCLASSW wc = {};
  wc.lpfnWndProc = DefWindowProcW;
  wc.hInstance = GetModuleHandleW(nullptr);
  wc.lpszClassName = L"BOUNCE_RENDER_PROBE";
  RegisterClassW(&wc);
  HWND hwnd = CreateWindowExW(0, wc.lpszClassName, L"", WS_POPUP, 0, 0, 64, 64, nullptr, nullptr,
                              wc.hInstance, nullptr);
  const char* step = "window";
  hr = hwnd ? S_OK : E_FAIL;
  if (SUCCEEDED(hr)) {
    step = "factory";
    hr = device->QueryInterface(__uuidof(IDXGIDevice), reinterpret_cast<void**>(&dxgi_device));
  }
  if (SUCCEEDED(hr)) hr = dxgi_device->GetAdapter(&adapter);
  if (SUCCEEDED(hr)) hr = adapter->GetParent(__uuidof(IDXGIFactory2), reinterpret_cast<void**>(&factory));
  if (SUCCEEDED(hr)) {
    step = "swapchain";
    DXGI_SWAP_CHAIN_DESC1 desc = {};
    desc.Width = 64;
    desc.Height = 64;
    desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    desc.SampleDesc.Count = 1;
    desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    desc.BufferCount = 2;
    desc.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    hr = factory->CreateSwapChainForHwnd(device, hwnd, &desc, nullptr, nullptr, &swap);
  }
  if (SUCCEEDED(hr)) {
    step = "present";
    hr = swap->Present(0, 0);
  }
  if (FAILED(hr)) {
    snprintf(buf, sizeof(buf), "fail:%s:0x%08lx", step, static_cast<unsigned long>(hr));
    result = buf;
  }
  if (swap) swap->Release();
  if (factory) factory->Release();
  if (adapter) adapter->Release();
  if (dxgi_device) dxgi_device->Release();
  if (hwnd) DestroyWindow(hwnd);
  context->Release();
  device->Release();
  return result;
}

// True when DXGI lists at least one adapter and every one is a software adapter (the WARP-backed
// Microsoft Basic Render Driver, VEN_1414 DEV_008C, or any adapter flagged DXGI_ADAPTER_FLAG_SOFTWARE).
bool OnlySoftwareAdapters() {
  IDXGIFactory1* factory = nullptr;
  if (FAILED(CreateDXGIFactory1(__uuidof(IDXGIFactory1), reinterpret_cast<void**>(&factory)))) return false;
  int total = 0;
  int hardware = 0;
  IDXGIAdapter1* adapter = nullptr;
  for (UINT i = 0; factory->EnumAdapters1(i, &adapter) != DXGI_ERROR_NOT_FOUND; ++i) {
    DXGI_ADAPTER_DESC1 desc = {};
    if (SUCCEEDED(adapter->GetDesc1(&desc))) {
      ++total;
      const bool basic_render = desc.VendorId == 0x1414 && desc.DeviceId == 0x8c;
      if (!(desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE) && !basic_render) ++hardware;
    }
    adapter->Release();
  }
  factory->Release();
  return total > 0 && hardware == 0;
}

void AppendLog(const std::string& line) {
  std::string path = Env("BOUNCE_RENDER_LOG");
  if (path.empty()) return;
  FILE* f = nullptr;
  if (fopen_s(&f, path.c_str(), "ab") != 0 || f == nullptr) return;
  fprintf(f, "%s\n", line.c_str());
  fclose(f);
}

}  // namespace

const char* RenderModeName(RenderMode m) {
  switch (m) {
    case RenderMode::kWarp:
      return "warp";
    case RenderMode::kSoftware:
      return "software";
    default:
      return "hardware";
  }
}

RenderDecision ChooseRenderMode(const RenderInputs& in) {
  const std::string o = Lower(in.override_mode);
  if (o == "hardware") return {RenderMode::kHardware, "override"};
  if (o == "software") return {RenderMode::kSoftware, "override"};
  if (o == "warp") {
    if (in.warp_ok) return {RenderMode::kWarp, "override"};
    return {RenderMode::kSoftware, "override_warp_failed"};
  }
  if (in.remote_session) {
    if (in.warp_ok) return {RenderMode::kWarp, "remote_session"};
    return {RenderMode::kSoftware, "remote_session_warp_failed"};
  }
  if (in.software_adapter) {
    if (in.warp_ok) return {RenderMode::kWarp, "software_adapter"};
    return {RenderMode::kSoftware, "software_adapter_warp_failed"};
  }
  if (!in.hardware_ok) {
    if (in.warp_ok) return {RenderMode::kWarp, "hardware_present_failed"};
    return {RenderMode::kSoftware, "hardware_and_warp_failed"};
  }
  return {RenderMode::kHardware, "default"};
}

RenderDecision ApplyRenderGuard() {
  RenderInputs in;
  in.override_mode = Lower(Env("BOUNCE_RENDERER"));
  const bool test_remote = Env("BOUNCE_TEST_REMOTE_SESSION") == "1";
  const bool system_remote = GetSystemMetrics(SM_REMOTESESSION) != 0;
  in.remote_session = system_remote || test_remote;
  const std::string test_fail = Lower(Env("BOUNCE_TEST_D3D_FAIL"));
  const bool test_sw_adapter = Lower(Env("BOUNCE_TEST_ADAPTER")) == "software";
  in.software_adapter = test_sw_adapter || OnlySoftwareAdapters();
  // Anything but the three explicit modes (including typos) means auto.
  const bool is_auto = in.override_mode != "hardware" && in.override_mode != "warp" &&
                       in.override_mode != "software";

  std::string hw_probe = "skipped";
  std::string warp_probe = "skipped";
  if (is_auto && !in.remote_session && !in.software_adapter) {
    hw_probe = (test_fail == "hardware" || test_fail == "all") ? "fail:test_seam"
                                                                : ProbeD3D11(D3D_DRIVER_TYPE_HARDWARE);
    in.hardware_ok = hw_probe == "ok";
  }
  if ((is_auto && (in.remote_session || in.software_adapter || !in.hardware_ok)) || in.override_mode == "warp") {
    warp_probe = test_fail == "all" ? "fail:test_seam" : ProbeD3D11(D3D_DRIVER_TYPE_WARP);
    in.warp_ok = warp_probe == "ok";
  }

  RenderDecision d = ChooseRenderMode(in);
  g_mode = d.mode;
  const char* hook = "not_needed";
  if (d.mode != RenderMode::kHardware) hook = PatchFlutterGetProcAddress() ? "installed" : "failed";

  char line[512];
  snprintf(line, sizeof(line),
           "{\"event\":\"decision\",\"pid\":%lu,\"mode\":\"%s\",\"reason\":\"%s\","
           "\"override\":\"%s\",\"remote_session\":%s,\"remote_source\":\"%s\","
           "\"adapter\":\"%s\",\"hardware_probe\":\"%s\",\"warp_probe\":\"%s\",\"hook\":\"%s\"}",
           GetCurrentProcessId(), RenderModeName(d.mode), d.reason.c_str(),
           is_auto ? "auto" : in.override_mode.c_str(), in.remote_session ? "true" : "false",
           system_remote ? "system" : (test_remote ? "test_seam" : "none"),
           in.software_adapter ? "software_only" : "hardware", hw_probe.c_str(),
           warp_probe.c_str(), hook);
  AppendLog(line);
  return d;
}

void LogRenderGuardStarted() {
  char line[256];
  snprintf(line, sizeof(line),
           "{\"event\":\"started\",\"pid\":%lu,\"mode\":\"%s\",\"d3d11_create_calls\":%d,"
           "\"forced_warp\":%d,\"refused\":%d}",
           GetCurrentProcessId(), RenderModeName(g_mode), g_create_calls.load(),
           g_forced_warp.load(), g_refused.load());
  AppendLog(line);
}
