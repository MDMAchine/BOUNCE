# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

<#
.SYNOPSIS
  Builds the end-user BOUNCE setup bundle: BOUNCE-Setup-<version>.zip containing
    Install.cmd, install.ps1, uninstall.ps1, bundle.json, payload\ (the app), BOUNCE.msix (signed sparse package)
  Unzip + double-click Install.cmd: per-user install, Win11 top-level Explorer menu, Add/Remove Programs entry,
  in-place upgrade on a higher version (see packaging\win\installer\install.ps1).

  Release (default) needs the real identity + a code-signing cert whose subject equals -Publisher:
    tools\build_installer.ps1 -Version 1.0.0.0 -Publisher 'CN=...' -PfxPath C:\keys\bounce.pfx   ($env:BOUNCE_PFX_PASSWORD)
    tools\build_installer.ps1 -Version 1.0.0.0 -Publisher 'CN=...' -CertThumbprint <sha1>
  Dev (dev package identity + dev cert from tools\dev_cert_setup.ps1):
    tools\build_installer.ps1 -Version 0.1.0.0 -Dev
  Test harness only (never ship): -Unsigned produces a bundle whose package step is refused by install.ps1.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [string]$DistDir = 'C:\MD_FastScratch\bounce_build\dist\BOUNCE',
    [string]$OutDir = 'C:\MD_FastScratch\bounce_build\installer',
    [string]$PackageName = 'MDMAchine.BOUNCE',
    [string]$Publisher,
    [string]$PfxPath,
    [string]$CertThumbprint,
    [switch]$Dev,
    [switch]$Unsigned
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
$Repo = Split-Path -Parent $PSScriptRoot
$DevPublisher = 'CN=MDMAchine BOUNCE Dev'

if ($Version -notmatch '^\d+\.\d+\.\d+\.\d+$') { throw "-Version must be four numeric parts (got '$Version')" }
if ($Dev) { $PackageName = 'MDMAchine.BOUNCE.Dev'; $Publisher = $DevPublisher }
else {
    if (-not $Publisher) { throw 'release bundle: -Publisher (the code-signing cert subject) is required' }
    if ($Publisher -eq $DevPublisher) { throw 'release bundle: the dev publisher is not allowed (use -Dev for a dev bundle)' }
    if ($PackageName -like '*.Dev') { throw "release bundle: package name '$PackageName' is the dev identity" }
    if (-not $Unsigned -and -not $PfxPath -and -not $CertThumbprint) { throw 'release bundle: -PfxPath or -CertThumbprint is required (or -Unsigned for a test bundle)' }
}
foreach ($f in 'bounce.exe', 'bounce_shell.dll') {
    if (-not (Test-Path (Join-Path $DistDir $f))) { throw "$DistDir has no $f (run tools\build_app.ps1 first)" }
}

$work = Join-Path $OutDir "BOUNCE-Setup-$Version"
$zip = "$work.zip"
foreach ($p in $work, $zip) { if (Test-Path $p) { Remove-Item -LiteralPath $p -Recurse -Force } }
New-Item -ItemType Directory -Force $work | Out-Null
Copy-Item -LiteralPath $DistDir -Destination (Join-Path $work 'payload') -Recurse

$pk = @{ ExternalDir = (Join-Path $work 'payload'); OutDir = (Join-Path $OutDir "_pkg-$Version"); Version = $Version
         PackageName = $PackageName; Publisher = $Publisher; MsixName = 'BOUNCE.msix' }
if (-not $Unsigned) { $pk.Sign = $true; if ($PfxPath) { $pk.PfxPath = $PfxPath } elseif ($CertThumbprint) { $pk.CertThumbprint = $CertThumbprint } }
& (Join-Path $PSScriptRoot 'package_sparse.ps1') @pk | Out-Host
$msix = Join-Path $pk.OutDir 'BOUNCE.msix'
Move-Item -LiteralPath $msix -Destination (Join-Path $work 'BOUNCE.msix')
Remove-Item -LiteralPath $pk.OutDir -Recurse -Force

$inst = Join-Path $Repo 'packaging\win\installer'
Copy-Item (Join-Path $inst 'install.ps1'), (Join-Path $inst 'uninstall.ps1'), (Join-Path $inst 'Install.cmd') $work
[ordered]@{
    product = 'BOUNCE'; version = $Version; package_name = $PackageName; publisher = $Publisher
    signed = (-not $Unsigned); msix = 'BOUNCE.msix'
    msix_sha256 = (Get-FileHash (Join-Path $work 'BOUNCE.msix') -Algorithm SHA256).Hash
} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $work 'bundle.json') -Encoding UTF8

Compress-Archive -Path (Join-Path $work '*') -DestinationPath $zip
"setup bundle: $zip ($([int]((Get-Item $zip).Length / 1KB)) KB, $PackageName $Version, $(if ($Unsigned) { 'UNSIGNED test build' } else { "signed for $Publisher" }))"
