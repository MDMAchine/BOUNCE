# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

<#
.SYNOPSIS
  BOUNCE uninstaller (per user). Copied into the install root by install.ps1 and wired to Add/Remove Programs.
  Removes the sparse package first (Explorer's COM surrogate then releases bounce_shell.dll), then the
  shortcut, the Add/Remove Programs entry and the install root. User data and settings are not touched.
#>
[CmdletBinding()]
param(
    [string]$InstallRoot,              # default: this script's folder (set below; $PSScriptRoot is empty in param defaults on PS 5.1)
    [string]$RegKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MDMAchine.BOUNCE',
    [string]$ShortcutDir = (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'),
    [switch]$Quiet,
    [switch]$SkipPackage
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
if (-not $InstallRoot) { $InstallRoot = $PSScriptRoot }
Set-Location $env:TEMP   # never hold the folder we are deleting

$name = 'MDMAchine.BOUNCE'
$bundle = Join-Path $InstallRoot 'bundle.json'
if (Test-Path $bundle) { $name = (Get-Content $bundle -Raw | ConvertFrom-Json).package_name }

if (-not $SkipPackage) {
    Get-AppxPackage -Name $name -ErrorAction SilentlyContinue | ForEach-Object {
        Remove-AppxPackage -Package $_.PackageFullName
        if (-not $Quiet) { Write-Host "BOUNCE uninstall: removed package $($_.PackageFullName)" }
    }
}
$lnk = Join-Path $ShortcutDir 'BOUNCE.lnk'
if (Test-Path $lnk) { Remove-Item -LiteralPath $lnk -Force }
if (Test-Path $RegKey) { Remove-Item -LiteralPath $RegKey -Recurse -Force }

# Only delete a folder that really is a BOUNCE install root (guards against a bad -InstallRoot).
$isRoot = (Test-Path (Join-Path $InstallRoot 'uninstall.ps1')) -and (Test-Path $bundle)
if ($isRoot) {
    $left = @()
    for ($i = 0; $i -lt 5; $i++) {
        try { Remove-Item -LiteralPath $InstallRoot -Recurse -Force; $left = @(); break }
        catch { $left = @($_); Start-Sleep -Milliseconds 400 }
    }
    if ($left.Count) { Write-Host "BOUNCE uninstall: some files are in use and remain in $InstallRoot (close Explorer/BOUNCE and delete it)" -ForegroundColor Yellow; exit 1 }
} elseif (-not $Quiet) { Write-Host "BOUNCE uninstall: $InstallRoot is not a BOUNCE install root; files left alone" }
if (-not $Quiet) { Write-Host 'BOUNCE uninstall: done' }
exit 0
