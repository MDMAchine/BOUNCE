# BOUNCE third-party codec stack: build, licence and relinking

BOUNCE (MPL-2.0) links these libraries. **Every LGPL library is a separate shared library loaded at
runtime**, so you can replace it with your own build (LGPL-2.1 section 6).

| Library | Version | Licence | Windows binary | How BOUNCE links it |
|---|---|---|---|---|
| FFmpeg (libavutil, libavcodec, libavformat) | 8.1.4 | LGPL-2.1-or-later | `avutil-60.dll`, `avcodec-62.dll`, `avformat-62.dll` | dynamic (import libs) |
| LAME (libmp3lame) | 3.100 | LGPL-2.0-or-later | `libmp3lame.dll` | dynamic, loaded by avcodec |
| libsoxr | 0.1.3 | LGPL-2.1-or-later | `soxr.dll` | dynamic (import lib), used directly by bounce-dsp |
| libopus | 1.6.1 | BSD-3-Clause | inside `avcodec-62.dll` | static into the LGPL DLL (permitted) |
| libogg / libvorbis | 1.3.6 / 1.3.7 | BSD-3-Clause | inside `avcodec-62.dll` | static into the LGPL DLL (permitted) |
| Monkey's Audio SDK | 13.61 | BSD-3-Clause (verified from the SDK's `License.txt`) | statically linked | static (permitted) |
| Windows Media Foundation (`aac_mf`) | OS | OS component | system | dynamic, not redistributed |

FFmpeg is configured with **`--disable-gpl --disable-nonfree --disable-version3 --disable-autodetect`**.
`libfdk-aac` is never used. The exact configure line is in `ffmpeg_configure_msvc.sh`, and the archive hashes are in `SOURCES.lock`.

## Build-time and runtime gates
- `bounce-codec/build.rs` loads the DLLs it is about to link and **fails the build** unless avutil,
  avcodec and avformat all report `LGPL version 2.1 or later`. The build also fails if the configure line contains `--enable-gpl`,
  `--enable-nonfree`, `--enable-version3` or `--enable-libfdk-aac`, or if the native `aac` encoder's presence doesn't
  match the Cargo feature (`ffmpeg-aac`, the default, or `os-aac-only`).
- `bounce-licgate <dir>` runs the same check on any folder of DLLs (exit 0 = pass, 1 = violations).
- At runtime BOUNCE only **warns** if the loaded DLLs are not pure LGPL. Swapping in your own build is
  your right under the LGPL, so BOUNCE doesn't block it, but don't redistribute that combination as BOUNCE.

## Rebuilding / relinking on Windows (no Docker, no WSL)
Prerequisites: VS 2022 Build Tools (MSVC), CMake 3.20+ with Ninja, NASM, and a minimal MSYS2 with
`make diffutils pkgconf`. MSYS2 is used only as the POSIX shell that FFmpeg's `configure` needs; the
compiler is MSVC.

```powershell
# unpack the archives listed in SOURCES.lock (or your modified sources) into <root>\src, then:
.\third_party\build_windows.ps1 -Root C:\path\to\build_root            # all stages
.\third_party\build_windows.ps1 -Root C:\path\to\build_root -Stages ffmpeg -Force
.\third_party\build_windows.ps1 -Root C:\path\to\build_root -OsAacOnly  # variant without native aac
```
Copy `<root>\prefix\bin\*.dll` over the DLLs next to `bounce.exe` / `bounce-cli.exe`. The ABI is pinned
to the major versions above. `bounce-cli libs` prints the versions and licences of the loaded DLLs.

### Source patches
- **LAME 3.100:** `include/lame.def` exports `lame_init_old`, which 3.100 no longer defines. The script
  drops that one line in a scratch copy before building `libmp3lame.dll` (`nmake -f Makefile.MSVC
  comp=msvc asm=no MSVCVER=Win64 MACHINE=/machine:X64 libmp3lame.dll`).
- **FFmpeg 8.1.4:** none. Two configure-level workarounds for MSVC 14.44:
  - `--enable-parser=av1`, which keeps libavformat's CBS table non-empty (otherwise MSVC hits C1001).
  - `--enable-d3d11va`, because `mfenc.c` needs the D3D11 types to compile.
  Neither affects audio behaviour or licensing.

- **Monkey's Audio SDK 13.61:** built from a scratch copy with two CMake-only patches:
  - guard the GCC-only `add_compile_options(-Wall -Wextra)` with `if(NOT MSVC)`;
  - drop `Source/MACDll/MACDll.cpp`, the MFC DLL wrapper BOUNCE doesn't use.
  The codec sources are unmodified.

## Android (.so)
The Android build script (`build_android.sh`, NDK r27, `arm64-v8a` + `x86_64`) lands with Slice 4.
Because BOUNCE is open source, relinking on Android is a full rebuild: build the `.so` files, put them in
`app/android/app/src/main/jniLibs/<abi>/`, then `flutter build apk` and sign with your own key.
