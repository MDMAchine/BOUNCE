<#
.SYNOPSIS
  Reproducible native Windows build of BOUNCE's LGPL/BSD codec stack (no Docker, no WSL).

  Produces, under <Root>\prefix:
    bin\  avcodec-*.dll avformat-*.dll avutil-*.dll swresample-*.dll   (FFmpeg, LGPL-2.1+, shared)
          libmp3lame.dll                                                (LAME, LGPL-2.0+, shared)
          soxr.dll                                                      (libsoxr, LGPL-2.1+, shared)
    lib\  import libs; opus/ogg/vorbis static libs (BSD-3, linked INTO avcodec-*.dll)
    include\

  This script is also the user relinking path required by the LGPL: point -SrcRoot at modified
  sources, rerun, and copy prefix\bin\*.dll over the DLLs shipped next to bounce.exe.

  Toolchain: MSVC (VS 2022 Build Tools), CMake + Ninja, NASM, and a minimal MSYS2 (make, diffutils,
  pkgconf) used ONLY as the POSIX shell that FFmpeg's configure script requires.

.EXAMPLE
  .\build_windows.ps1 -Root C:\MD_FastScratch\bounce_build                 # all stages
  .\build_windows.ps1 -Root C:\MD_FastScratch\bounce_build -Stages ffmpeg -Force
#>
param(
  [string]$Root = 'C:\MD_FastScratch\bounce_build',
  [string[]]$Stages = @('ogg','vorbis','opus','soxr','lame','mac','ffmpeg'),
  [int]$Jobs = 8,
  [ValidateSet('all','configure','build')][string]$FfStep = 'all',
  [switch]$Force,
  # Build FFmpeg WITHOUT its native `aac` encoder (pairs with the bounce-codec `os-aac-only` feature).
  [switch]$OsAacOnly
)
$ErrorActionPreference = 'Stop'
$Stages = @($Stages | ForEach-Object { $_ -split ',' } | Where-Object { $_ })

$Src    = Join-Path $Root 'src'
$Bld    = Join-Path $Root 'build'
$Prefix = Join-Path $Root 'prefix'
$Msys   = Join-Path $Root 'msys64'
$Nasm   = Join-Path $Root 'tools\nasm-3.01'
New-Item -ItemType Directory -Force $Bld, $Prefix, "$Prefix\bin", "$Prefix\lib", "$Prefix\include" | Out-Null

function Import-VcVars {
  if ($env:VSCMD_VER) { return }
  $vc = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat'
  if (-not (Test-Path $vc)) { throw "vcvars64.bat not found: $vc" }
  cmd /c "`"$vc`" >nul && set" | ForEach-Object {
    if ($_ -match '^([^=]+)=(.*)$') { Set-Item -Path "env:$($Matches[1])" -Value $Matches[2] }
  }
  Write-Host "MSVC env: VS $env:VSCMD_VER, tools $env:VCToolsVersion"
}

function Invoke-Checked([string]$exe, [string[]]$argv) {
  & $exe @argv
  if ($LASTEXITCODE -ne 0) { throw "$exe failed with exit $LASTEXITCODE" }
}

function Build-CMake([string]$name, [string]$srcDir, [string[]]$extra) {
  $b = Join-Path $Bld $name
  if ($Force -and (Test-Path $b)) { Remove-Item -Recurse -Force $b }
  $common = @('-G','Ninja','-S',$srcDir,'-B',$b,
    '-DCMAKE_BUILD_TYPE=Release',
    "-DCMAKE_INSTALL_PREFIX=$Prefix",
    "-DCMAKE_PREFIX_PATH=$Prefix",
    '-DCMAKE_POLICY_VERSION_MINIMUM=3.5',
    '-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreadedDLL',
    '-DCMAKE_POLICY_DEFAULT_CMP0091=NEW')
  Invoke-Checked cmake ($common + $extra)
  Invoke-Checked cmake @('--build', $b, '--parallel', "$Jobs")
  Invoke-Checked cmake @('--install', $b)
}

Import-VcVars
$env:PATH = "$Nasm;$env:PATH"

foreach ($stage in $Stages) {
  Write-Host "===== stage: $stage ====="
  switch ($stage) {
    'ogg'    { Build-CMake 'ogg'    "$Src\libogg-1.3.6"    @('-DBUILD_SHARED_LIBS=OFF','-DINSTALL_DOCS=OFF','-DBUILD_TESTING=OFF') }
    'vorbis' { Build-CMake 'vorbis' "$Src\libvorbis-1.3.7" @('-DBUILD_SHARED_LIBS=OFF','-DBUILD_TESTING=OFF') }
    'opus'   { Build-CMake 'opus'   "$Src\opus-1.6.1"      @('-DBUILD_SHARED_LIBS=OFF','-DOPUS_BUILD_SHARED_LIBRARY=OFF','-DOPUS_BUILD_TESTING=OFF','-DOPUS_BUILD_PROGRAMS=OFF','-DBUILD_TESTING=OFF') }
    'soxr'   { Build-CMake 'soxr'   "$Src\soxr-0.1.3-Source" @('-DBUILD_SHARED_LIBS=ON','-DWITH_OPENMP=OFF','-DWITH_LSR_BINDINGS=OFF','-DBUILD_TESTS=OFF','-DBUILD_EXAMPLES=OFF','-DWITH_AVFFT=OFF') }
    'mac' {
      # Monkey's Audio SDK (BSD-3-Clause since 10.18): static library, linked into bounce-codec.
      # Patch (documented in README): the SDK adds GCC-only -Wall -Wextra unconditionally, which MSVC
      # rejects (D8021). Guard it with if(NOT MSVC) in a scratch copy of the tree.
      $ms = Join-Path $Bld 'mac-src'
      if (Test-Path $ms) { Remove-Item -Recurse -Force $ms }
      Copy-Item -Recurse "$Src\mac" $ms
      $cm = Join-Path $ms 'CMakeLists.txt'
      # Second patch: drop Source/MACDll/MACDll.cpp (the SDK's own MFC-based DLL wrapper; needs afxwin.h,
      # which Build Tools does not ship, and BOUNCE does not use it: we call IAPECompress directly).
      (Get-Content $cm) | Where-Object { $_ -notmatch 'Source/MACDll/MACDll\.cpp' } | ForEach-Object {
        if ($_ -match '^\s*add_compile_options\(-Wall -Wextra\)') { "if(NOT MSVC)`n  $($_.Trim())`nendif()" } else { $_ }
      } | Set-Content -Encoding ascii $cm
      Build-CMake 'mac' $ms @('-DBUILD_SHARED=OFF','-DBUILD_UTIL=OFF')
      $lib = Get-ChildItem (Join-Path $Bld 'mac') -Recurse -Filter 'MAC.lib' | Select-Object -First 1
      if (-not $lib) { throw 'MAC.lib not produced' }
      Copy-Item $lib.FullName "$Prefix\lib\MAC.lib" -Force
      New-Item -ItemType Directory -Force "$Prefix\include\mac" | Out-Null
      Copy-Item "$Src\mac\Shared\*.h" "$Prefix\include\mac\" -Force
    }
    'lame' {
      # LAME 3.100 via its own Makefile.MSVC, built in a scratch copy so the pristine tree stays untouched.
      $lb = Join-Path $Bld 'lame'
      if ($Force -and (Test-Path $lb)) { Remove-Item -Recurse -Force $lb }
      if (-not (Test-Path $lb)) { Copy-Item -Recurse "$Src\lame-3.100" $lb }
      # Patch (documented in third_party/README.md): lame.def exports lame_init_old, which 3.100 no
      # longer defines; the DLL link fails without removing it.
      $def = Join-Path $lb 'include\lame.def'
      (Get-Content $def) | Where-Object { $_ -notmatch '^\s*lame_init_old\b' } | Set-Content -Encoding ascii $def
      Push-Location $lb
      try {
        Invoke-Checked nmake @('/nologo','-f','Makefile.MSVC','comp=msvc','asm=no','MSVCVER=Win64','MACHINE=/machine:X64','libmp3lame.dll')
      } finally { Pop-Location }
      Copy-Item "$lb\output\libmp3lame.dll" "$Prefix\bin\" -Force
      Copy-Item "$lb\output\libmp3lame.lib" "$Prefix\lib\mp3lame.lib" -Force   # FFmpeg links -lmp3lame
      New-Item -ItemType Directory -Force "$Prefix\include\lame" | Out-Null
      Copy-Item "$lb\include\lame.h" "$Prefix\include\lame\lame.h" -Force
    }
    'ffmpeg' {
      # MSYS2 ships coreutils link.exe, which shadows MSVC's link.exe inside the shell.
      $msysLink = Join-Path $Msys 'usr\bin\link.exe'
      if (Test-Path $msysLink) { Move-Item $msysLink "$msysLink.coreutils" -Force }
      $fb = Join-Path $Bld 'ffmpeg'
      if ($Force -and (Test-Path $fb)) { Remove-Item -Recurse -Force $fb }
      New-Item -ItemType Directory -Force $fb | Out-Null
      $env:MSYSTEM = 'MSYS'; $env:CHERE_INVOKING = '1'; $env:MSYS2_PATH_TYPE = 'inherit'
      $env:BOUNCE_JOBS = "$Jobs"
      $env:BOUNCE_FF_STEP = $FfStep
      $env:BOUNCE_OS_AAC_ONLY = if ($OsAacOnly) { '1' } else { '0' }
      $env:BOUNCE_PREFIX = ($Prefix -replace '\\','/')
      $env:BOUNCE_FFSRC = ($Src -replace '\\','/') + '/ffmpeg-8.1.4'
      Push-Location $fb
      try {
        Invoke-Checked "$Msys\usr\bin\bash.exe" @('-l', (($PSScriptRoot -replace '\\','/') + '/ffmpeg_configure_msvc.sh'))
      } finally { Pop-Location }
    }
    default { throw "unknown stage $stage" }
  }
}
Write-Host "===== done. DLLs in $Prefix\bin ====="
Get-ChildItem "$Prefix\bin" -Filter *.dll | ForEach-Object { "{0,-24} {1,10:N0}" -f $_.Name, $_.Length }
