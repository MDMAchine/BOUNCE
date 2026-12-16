# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

<#
.SYNOPSIS
  BOUNCE end-user installer (per user, no admin). Run from the unzipped setup folder (Install.cmd does that).

  Layout:   <InstallRoot>\app-<version>\   the app files (bounce.exe, bounce_shell.dll, ...)
            <InstallRoot>\uninstall.ps1, bundle.json
  Package:  the signed sparse MSIX (bundle.json "msix") is registered with -ExternalLocation pointing at the
            versioned app folder; it gives the Win11 top-level Explorer menu (IExplorerCommand in bounce_shell.dll).
  Upgrade:  a newer version goes into a NEW app-<version> folder and the package is updated to point there, so
            a bounce_shell.dll that Explorer's COM surrogate still has loaded is never overwritten. Old app-*
            folders are removed afterwards (a still-locked one is left and swept on the next install).
  Same version = repair. Older version = refused (exit 3) unless -AllowDowngrade.

  Exit codes: 0 ok, 2 bad bundle / OS, 3 downgrade refused, 4 package registration failed.
  -SkipPackage, -RegKey and -ShortcutDir exist for the test harness (tools\test_installer.ps1).
#>
[CmdletBinding()]
param(
    [string]$InstallRoot = (Join-Path $env:LOCALAPPDATA 'Programs\MDMAchine\BOUNCE'),
    [string]$RegKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MDMAchine.BOUNCE',
    [string]$ShortcutDir = (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'),
    [switch]$AllowDowngrade,
    [switch]$SkipPackage
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
$Here = $PSScriptRoot

function Fail([int]$code, [string]$msg) { Write-Host "BOUNCE setup: $msg" -ForegroundColor Red; exit $code }

$bundlePath = Join-Path $Here 'bundle.json'
if (-not (Test-Path $bundlePath)) { Fail 2 "bundle.json missing next to install.ps1" }
$b = Get-Content $bundlePath -Raw | ConvertFrom-Json
$payload = Join-Path $Here 'payload'
foreach ($f in 'bounce.exe', 'bounce_shell.dll') {
    if (-not (Test-Path (Join-Path $payload $f))) { Fail 2 "payload\$f missing: the setup folder is incomplete" }
}
$newVer = [version]$b.version
$build = [Environment]::OSVersion.Version.Build
if (-not $SkipPackage -and $build -lt 19041) { Fail 2 "Windows 10 2004 (build 19041) or newer is required (this is build $build)" }

# ---- existing install / version policy
$oldVer = $null
if (Test-Path $RegKey) {
    $dv = (Get-ItemProperty $RegKey -ErrorAction SilentlyContinue).DisplayVersion
    if ($dv) { $oldVer = [version]$dv }
}
if ($oldVer -and $newVer -lt $oldVer -and -not $AllowDowngrade) {
    Fail 3 "BOUNCE $oldVer is installed; refusing to downgrade to $newVer (rerun with -AllowDowngrade)"
}
$mode = if (-not $oldVer) { 'install' } elseif ($newVer -gt $oldVer) { 'upgrade' } elseif ($newVer -eq $oldVer) { 'repair' } else { 'downgrade' }
Write-Host "BOUNCE setup: $mode $(if ($oldVer) { "$oldVer -> " })$newVer into $InstallRoot"

# ---- files: always a fresh versioned folder (staged, then renamed into place)
New-Item -ItemType Directory -Force $InstallRoot | Out-Null
$appDir = Join-Path $InstallRoot "app-$($b.version)"
$stage = Join-Path $InstallRoot "_staging-$PID"
if (Test-Path $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
Copy-Item -LiteralPath $payload -Destination $stage -Recurse

# A repair/downgrade re-targets the same or an older folder: drop the package first so its surrogate lets go.
$pkg = $null
if (-not $SkipPackage) { $pkg = Get-AppxPackage -Name $b.package_name -ErrorAction SilentlyContinue }
if ($pkg -and $mode -in 'repair', 'downgrade') { Remove-AppxPackage -Package $pkg.PackageFullName; $pkg = $null }
if (Test-Path $appDir) {
    try { Remove-Item -LiteralPath $appDir -Recurse -Force }
    catch { Remove-Item -LiteralPath $stage -Recurse -Force; Fail 4 "$appDir is in use (close BOUNCE and Explorer windows, then retry): $_" }
}
Rename-Item -LiteralPath $stage -NewName (Split-Path $appDir -Leaf)
Copy-Item (Join-Path $Here 'uninstall.ps1'), $bundlePath $InstallRoot -Force

# ---- sparse package (Win11 top-level menu)
if (-not $SkipPackage) {
    $msix = Join-Path $Here $b.msix
    if (-not $b.signed) { Fail 4 "this bundle's package is unsigned (a test build); it cannot be registered" }
    try {
        # Same identity + higher version = in-place package update; ExternalLocation moves to the new folder.
        Add-AppxPackage -Path $msix -ExternalLocation $appDir
    } catch {
        $hint = if ("$_" -match '0x800B0109|0x800B010A|trust') { ' (the signing certificate is not trusted on this PC)' } else { '' }
        Fail 4 "package registration failed$hint`: $_"
    }
    $pkg = Get-AppxPackage -Name $b.package_name
    if (-not $pkg -or [version]$pkg.Version -ne $newVer) { Fail 4 "package $($b.package_name) $newVer is not registered after Add-AppxPackage" }
    Write-Host "BOUNCE setup: registered $($pkg.PackageFullName)"
}

# ---- Start menu shortcut + Add/Remove Programs entry
New-Item -ItemType Directory -Force $ShortcutDir | Out-Null
$wsh = New-Object -ComObject WScript.Shell
$lnk = $wsh.CreateShortcut((Join-Path $ShortcutDir 'BOUNCE.lnk'))
$lnk.TargetPath = Join-Path $appDir 'bounce.exe'
$lnk.WorkingDirectory = $appDir
$lnk.Save()

$sizeKb = [int]((Get-ChildItem $appDir -Recurse -File | Measure-Object Length -Sum).Sum / 1KB)
if (-not (Test-Path $RegKey)) { New-Item -Path $RegKey -Force | Out-Null }
$un = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$(Join-Path $InstallRoot 'uninstall.ps1')`""
$vals = [ordered]@{
    DisplayName = 'BOUNCE'; DisplayVersion = $b.version; Publisher = 'MDMAchine'
    InstallLocation = $InstallRoot; DisplayIcon = (Join-Path $appDir 'bounce.exe')
    UninstallString = $un; QuietUninstallString = "$un -Quiet"; PackageName = $b.package_name; AppDir = $appDir
}
foreach ($k in $vals.Keys) { Set-ItemProperty -Path $RegKey -Name $k -Value $vals[$k] }
foreach ($k in 'NoModify', 'NoRepair', 'EstimatedSize') {
    $v = if ($k -eq 'EstimatedSize') { $sizeKb } else { 1 }
    New-ItemProperty -Path $RegKey -Name $k -Value $v -PropertyType DWord -Force | Out-Null
}

# ---- sweep older app-* folders (best effort; a locked one waits for the next run)
Get-ChildItem $InstallRoot -Directory | Where-Object { ($_.Name -like 'app-*' -and $_.FullName -ne $appDir) -or $_.Name -like '_staging-*' } | ForEach-Object {
    try { Remove-Item -LiteralPath $_.FullName -Recurse -Force } catch { Write-Host "BOUNCE setup: left $($_.FullName) (in use; removed next time)" }
}
Write-Host "BOUNCE setup: done ($mode $newVer)"
exit 0
