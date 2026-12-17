# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Builds libbounce_core_ffi.so (stub engine, no FFmpeg) for Android and drops it into the
# Flutter host's jniLibs (gitignored). Usage: tools/build_android_core.ps1 [-Abi x86_64|arm64-v8a] [-Jobs 8]
param([ValidateSet('x86_64', 'arm64-v8a')][string]$Abi = 'x86_64', [int]$Jobs = 8, [int]$Api = 26)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$triple = @{ 'x86_64' = 'x86_64-linux-android'; 'arm64-v8a' = 'aarch64-linux-android' }[$Abi]
$sdk = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { "$env:LOCALAPPDATA\Android\Sdk" }
$ndk = Get-ChildItem "$sdk\ndk" -Directory | Sort-Object Name | Select-Object -Last 1
if (-not $ndk) { throw "no NDK under $sdk\ndk" }
$bin = "$($ndk.FullName)\toolchains\llvm\prebuilt\windows-x86_64\bin"
$envName = 'CARGO_TARGET_' + ($triple.ToUpper() -replace '-', '_') + '_LINKER'
Set-Item "env:$envName" "$bin\$triple$Api-clang.cmd"
if (-not $env:CARGO_HOME) { $env:CARGO_HOME = 'C:\MD_FastScratch\bounce_build\cargo_home' }
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = 'C:\MD_FastScratch\bounce_build\target_android' }
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
cargo build --offline --release -j $Jobs -p bounce-ffi --no-default-features --target $triple
if ($LASTEXITCODE) { throw "cargo build failed ($LASTEXITCODE)" }
$out = "$repo\app\android\app\src\main\jniLibs\$Abi"
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item "$env:CARGO_TARGET_DIR\$triple\release\libbounce_core_ffi.so" $out -Force
Write-Host "libbounce_core_ffi.so ($Abi) -> $out"
