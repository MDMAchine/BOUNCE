# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

<#
.SYNOPSIS
  Builds the BOUNCE Windows app into C:\MD_FastScratch\bounce_build\dist\BOUNCE (run via run_heavy.ps1).

  1. cargo build --release: bounce-ffi (engine DLL), bounce-shell (Explorer menu DLL), bounce-cli,
     bounce-licgate.
  2. Stages the native files and runs the licence gate on them (pure LGPL or the build stops).
  3. Flutter release build with analytics suppressed and no pub/network access. Uses
     `flutter build windows`; if this machine's Visual Studio lacks "C++ CMake tools for Windows",
     Flutter stops after writing its generated config, and the script then runs the SAME two CMake
     commands Flutter would (configure + build INSTALL) with the standalone CMake.
  4. Assembles dist\BOUNCE with the licences and LGPL relink notes; licence gate again on the result.
#>
[CmdletBinding()]
param(
    [string]$Scratch = 'C:\MD_FastScratch\bounce_build',
    [string]$CMake = 'C:\Program Files\CMake\bin\cmake.exe'
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
$Repo = Split-Path -Parent $PSScriptRoot
$App = Join-Path $Repo 'app'
$Cargo = Join-Path $Scratch 'cargo.cmd'
$Rel = Join-Path $Scratch 'target\release'
$Stage = Join-Path $Scratch 'native_stage'
$Dist = Join-Path $Scratch 'dist\BOUNCE'
$Flutter = 'C:\dev\flutter\bin\flutter.bat'
$env:FLUTTER_SUPPRESS_ANALYTICS = 'true'

function Step($m) { Write-Host "== $m" }
function Gate($dir) {
    & (Join-Path $Rel 'bounce-licgate.exe') $dir
    if ($LASTEXITCODE -ne 0) { throw "licence gate FAILED on $dir" }
}

Step 'cargo build --release'
& $Cargo build --release -p bounce-ffi -p bounce-shell -p bounce-cli -p bounce-licgate
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

Step "stage native files -> $Stage"
if (Test-Path $Stage) { Remove-Item -LiteralPath $Stage -Recurse -Force }
New-Item -ItemType Directory -Force $Stage | Out-Null
foreach ($f in 'bounce_core_ffi.dll', 'bounce_shell.dll', 'bounce-cli.exe') { Copy-Item (Join-Path $Rel $f) $Stage }
$codecs = Get-ChildItem $Rel -Filter *.dll | Where-Object { $_.Name -match '^(avcodec|avformat|avutil|swresample|libmp3lame|soxr)' }
if ($codecs.Count -lt 6) { throw "expected 6 codec DLLs in $Rel, found $($codecs.Count)" }
$codecs | ForEach-Object { Copy-Item $_.FullName $Stage }
Gate $Stage
$env:BOUNCE_NATIVE_DIR = $Stage

Step 'flutter build windows --release'
Push-Location $App
try {
    & $Flutter --suppress-analytics --no-version-check build windows --release --no-pub
    if ($LASTEXITCODE -ne 0) {
        if (-not (Test-Path (Join-Path $App 'windows\flutter\ephemeral\generated_config.cmake'))) { throw 'flutter build failed before writing its config' }
        Write-Host '   flutter could not use this Visual Studio (no C++ CMake tools); running its CMake steps with the standalone CMake'
        $bd = Join-Path $App 'build\windows\x64'
        & $CMake -S (Join-Path $App 'windows') -B $bd -G 'Visual Studio 17 2022' -A x64 -DFLUTTER_TARGET_PLATFORM=windows-x64
        if ($LASTEXITCODE -ne 0) { throw 'cmake configure failed' }
        & $CMake --build $bd --config Release --target INSTALL
        if ($LASTEXITCODE -ne 0) { throw 'cmake build failed' }
    }
} finally { Pop-Location }
$out = Join-Path $App 'build\windows\x64\runner\Release'
if (-not (Test-Path (Join-Path $out 'bounce.exe'))) { throw "no bounce.exe in $out" }

Step "assemble $Dist"
if (Test-Path $Dist) { Remove-Item -LiteralPath $Dist -Recurse -Force }
New-Item -ItemType Directory -Force $Dist | Out-Null
Copy-Item (Join-Path $out '*') $Dist -Recurse
Copy-Item (Join-Path $Repo 'LICENSE') $Dist
Copy-Item (Join-Path $Repo 'THIRD_PARTY_NOTICES.md') $Dist
Copy-Item (Join-Path $Repo 'LICENSES') $Dist -Recurse
Copy-Item (Join-Path $Repo 'third_party\README.md') (Join-Path $Dist 'RELINK_LGPL.md')
Gate $Dist
$files = Get-ChildItem $Dist -File
$mb = [math]::Round((Get-ChildItem $Dist -Recurse -File | Measure-Object Length -Sum).Sum / 1MB, 1)
"dist: $Dist ($mb MB): " + (($files | ForEach-Object Name) -join ', ')
