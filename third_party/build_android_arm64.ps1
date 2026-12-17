<#
  Cross-compile BOUNCE's native audio stack for Android arm64-v8a (aarch64-linux-android) on a Windows host.

  Libs: FFmpeg 8.1.4 (pure LGPL-2.1+, shared .so), lame 3.100, opus 1.6.1, libogg 1.3.6, libvorbis 1.3.7,
  soxr 0.1.3 (static PIC, linked into the FFmpeg .so set) and the Monkey's Audio SDK 13.61 (libMAC.so).
  Toolchain: Android NDK 27.0.12077973 clang. Sources: the archives pinned in third_party/SOURCES.lock,
  read offline from <Root>\dl and SHA-256 checked before extraction (no network access).

  CMake + Ninja (NDK android.toolchain.cmake) builds ogg, vorbis, opus, soxr and MAC. lame (autotools only)
  and FFmpeg (configure) are built by ffmpeg_configure_android.sh under the MSYS2 bash in <Root>\msys64.

  NEVER add --enable-gpl, --enable-nonfree or --enable-version3: the bounce-licgate gate at the end fails.

  Usage:  powershell -File third_party\build_android_arm64.ps1 [-Jobs 8] [-Only ffmpeg,lame] [-Api 24]
  The outer call re-runs itself under ~/.claude/hooks/run_heavy.ps1 (below-normal priority, -Threads = Jobs,
  lock 'bounce_android_build'). Each lib is built independently: a failure is reported, the rest continue.
#>
param(
  [string]$Root   = 'C:\MD_FastScratch\bounce_build',
  [ValidateRange(1,8)][int]$Jobs = 8,
  [int]$Api       = 24,
  [string]$Ndk    = (Join-Path $env:LOCALAPPDATA 'Android\Sdk\ndk\27.0.12077973'),
  [string[]]$Only = @(),
  [switch]$Inner
)
$ErrorActionPreference = 'Stop'
$NdkVersion = '27.0.12077973'
$Only = @($Only | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$Libs = @('ogg','vorbis','opus','soxr','mac','lame','ffmpeg')   # dependency order

if (-not $Inner) {
  $heavy = Join-Path $env:USERPROFILE '.claude\hooks\run_heavy.ps1'
  $self  = $PSCommandPath
  $onlyArg = if ($Only.Count) { " -Only " + ($Only -join ',') } else { '' }
  $cmd = "powershell -NoProfile -ExecutionPolicy Bypass -File `"$self`" -Inner -Root `"$Root`" -Jobs $Jobs -Api $Api -Ndk `"$Ndk`"$onlyArg"
  & powershell -NoProfile -ExecutionPolicy Bypass -File $heavy -Cmd $cmd -Threads $Jobs -Lock 'bounce_android_build' -Cwd $PSScriptRoot
  exit $LASTEXITCODE
}

if (-not (Test-Path "$Ndk\source.properties")) { throw "NDK $NdkVersion not found at $Ndk" }
if ((Get-Content "$Ndk\source.properties" -Raw) -notmatch "Pkg.Revision\s*=\s*$([regex]::Escape($NdkVersion))") {
  throw "NDK at $Ndk is not $NdkVersion"
}
$Tc      = Join-Path $Ndk 'toolchains\llvm\prebuilt\windows-x86_64\bin'
$Prefix  = Join-Path $Root 'prefix_android_arm64'
$Work    = Join-Path $Root 'android_arm64'
$Src     = Join-Path $Work 'src'
$Bld     = Join-Path $Work 'build'
$Dl      = Join-Path $Root 'dl'
$Msys    = Join-Path $Root 'msys64'
$fwd     = { param($p) $p -replace '\\','/' }
New-Item -ItemType Directory -Force $Prefix, "$Prefix\lib", "$Prefix\include", $Src, $Bld | Out-Null

# ---- pinned archives (SOURCES.lock) ---------------------------------------------------------------
$Archive = @{
  ffmpeg='ffmpeg-8.1.4.tar.xz'; lame='lame-3.100.tar.gz'; soxr='soxr-0.1.3-Source.tar.xz'; opus='opus-1.6.1.tar.gz'
  ogg='libogg-1.3.6.tar.xz'; vorbis='libvorbis-1.3.7.tar.xz'; mac='MAC_1361_SDK.zip'
}
$Pins = @{}
foreach ($line in Get-Content (Join-Path $PSScriptRoot 'SOURCES.lock')) {
  if ($line -match '^([0-9a-f]{64})\s+(\S+)') { $Pins[$Matches[2]] = $Matches[1] }
}
function Get-Source([string]$lib) {
  $name = $Archive[$lib]; $file = Join-Path $Dl $name
  if (-not $Pins.ContainsKey($name)) { throw "$name has no SHA-256 pin in SOURCES.lock" }
  if (-not (Test-Path $file)) { throw "missing offline archive $file" }
  $h = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
  if ($h -ne $Pins[$name]) { throw "$name SHA-256 $h != pinned $($Pins[$name])" }
  $dest = Join-Path $Src $lib
  if (Test-Path $dest) { Remove-Item $dest -Recurse -Force }          # our own scratch subfolder only
  New-Item -ItemType Directory -Force $dest | Out-Null
  if ($name -like '*.zip') { Expand-Archive $file -DestinationPath $dest -Force }
  else { & "$env:SystemRoot\System32\tar.exe" -xf $file -C $dest --strip-components=1; if ($LASTEXITCODE) { throw "tar failed on $name" } }
  return $dest
}

function Invoke-Checked([string]$exe, [string[]]$argv) {
  Write-Host ">> $exe $($argv -join ' ')"
  & $exe @argv
  if ($LASTEXITCODE -ne 0) { throw "$exe exited $LASTEXITCODE" }
}

$Ninja = (Get-Command ninja -ErrorAction SilentlyContinue).Source
function Build-CMake([string]$lib, [string[]]$extra) {
  $s = Get-Source $lib; $b = Join-Path $Bld $lib
  if (Test-Path $b) { Remove-Item $b -Recurse -Force }
  $common = @('-S', $s, '-B', $b, '-G', 'Ninja',
    "-DCMAKE_TOOLCHAIN_FILE=$(& $fwd "$Ndk\build\cmake\android.toolchain.cmake")",
    '-DANDROID_ABI=arm64-v8a', "-DANDROID_PLATFORM=android-$Api",
    '-DCMAKE_BUILD_TYPE=Release', '-DCMAKE_POLICY_VERSION_MINIMUM=3.5',
    "-DCMAKE_INSTALL_PREFIX=$(& $fwd $Prefix)", "-DCMAKE_PREFIX_PATH=$(& $fwd $Prefix)",
    "-DCMAKE_FIND_ROOT_PATH=$(& $fwd $Prefix)", '-DCMAKE_INSTALL_LIBDIR=lib',
    '-DBUILD_SHARED_LIBS=OFF', '-DCMAKE_POSITION_INDEPENDENT_CODE=ON', '-DBUILD_TESTING=OFF')
  if ($Ninja) { $common += "-DCMAKE_MAKE_PROGRAM=$(& $fwd $Ninja)" }
  Invoke-Checked cmake ($common + $extra)
  Invoke-Checked cmake @('--build', $b, '--parallel', "$Jobs")
  Invoke-Checked cmake @('--install', $b)
}

function Invoke-Msys([string]$lib) {
  $s = Get-Source $lib
  $env:MSYSTEM = 'MSYS'; $env:CHERE_INVOKING = '1'
  $env:BA_LIB = $lib; $env:BA_SRC = & $fwd $s; $env:BA_BLD = & $fwd (Join-Path $Bld $lib)
  $env:BA_PREFIX = & $fwd $Prefix; $env:BA_TC = & $fwd $Tc; $env:BA_API = "$Api"; $env:BA_JOBS = "$Jobs"
  Invoke-Checked "$Msys\usr\bin\bash.exe" @('-l', ((& $fwd $PSScriptRoot) + '/ffmpeg_configure_android.sh'))
}

$Steps = [ordered]@{
  ogg    = { Build-CMake 'ogg' @('-DINSTALL_DOCS=OFF') }
  vorbis = { Build-CMake 'vorbis' @() }
  opus   = { Build-CMake 'opus' @('-DOPUS_BUILD_TESTING=OFF', '-DOPUS_BUILD_PROGRAMS=OFF') }
  soxr   = { Build-CMake 'soxr' @('-DBUILD_TESTS=OFF', '-DBUILD_EXAMPLES=OFF', '-DWITH_OPENMP=OFF', '-DWITH_LSR_BINDINGS=OFF') }
  mac    = { Build-CMake 'mac' @('-DBUILD_SHARED=ON', '-DBUILD_UTIL=OFF')
             New-Item -ItemType Directory -Force "$Prefix\include\mac" | Out-Null
             Copy-Item "$Src\mac\Shared\*.h" "$Prefix\include\mac\" -Force }
  lame   = { Invoke-Msys 'lame' }
  ffmpeg = { Invoke-Msys 'ffmpeg' }
}

$Result = [ordered]@{}
foreach ($lib in $Libs) {
  if ($Only.Count -and ($Only -notcontains $lib)) { continue }
  Write-Host "===== $lib ====="
  try { & $Steps[$lib]; $Result[$lib] = 'OK' }
  catch { $Result[$lib] = "FAIL: $($_.Exception.Message)"; Write-Warning "$lib failed: $($_.Exception.Message)" }
}

Write-Host "===== results ====="
$Result.GetEnumerator() | ForEach-Object { "{0,-8} {1}" -f $_.Key, $_.Value }
Write-Host "===== .so set in $Prefix\lib ====="
Get-ChildItem "$Prefix\lib" -Filter *.so -ErrorAction SilentlyContinue | ForEach-Object { "{0,-24} {1,12:N0}" -f $_.Name, $_.Length }

# ---- licence gate: static ELF scan (bounce-licgate, 2615d0d) --------------------------------------
$gate = 1
if (Test-Path "$Prefix\lib\libavcodec.so") {
  $cargo = if (Test-Path "$Root\cargo.cmd") { "$Root\cargo.cmd" } else { 'cargo' }
  Push-Location (Split-Path $PSScriptRoot -Parent)
  try { & $cargo run -q --release -p bounce-licgate -- "$Prefix\lib"; $gate = $LASTEXITCODE } finally { Pop-Location }
  Write-Host "LICGATE exit $gate"
} else { Write-Warning 'libavcodec.so not built; licence gate not run' }
if ($Result.Values | Where-Object { $_ -ne 'OK' }) { exit 2 }
exit $gate
