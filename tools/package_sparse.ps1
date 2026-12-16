# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

<#
.SYNOPSIS
  Builds (and optionally signs / installs / uninstalls) BOUNCE's sparse MSIX package, which registers
  the Win11 top-level Explorer menu from bounce_shell.dll in an external install directory.

.EXAMPLE
  tools\package_sparse.ps1 -ExternalDir C:\path\to\BOUNCE            # build only (no cert needed)
  tools\package_sparse.ps1 -ExternalDir C:\path\to\BOUNCE -Sign -Install
  tools\package_sparse.ps1 -Uninstall
  Release identity + signing (used by toolsuild_installer.ps1):
  tools\package_sparse.ps1 -ExternalDir X -PackageName MDMAchine.BOUNCE -Publisher 'CN=...' -PfxPath cert.pfx -Sign
#>
[CmdletBinding()]
param(
    [string]$ExternalDir,
    [string]$OutDir = 'C:\MD_FastScratch\bounce_build\package',
    [string]$Version = '0.1.0.0',
    [string]$PackageName = 'MDMAchine.BOUNCE.Dev',
    [string]$Publisher = 'CN=MDMAchine BOUNCE Dev',
    [string]$MsixName = 'BOUNCE.Dev.msix',
    [string]$PfxPath,                 # release signing: a .pfx (password via $env:BOUNCE_PFX_PASSWORD)
    [string]$CertThumbprint,          # release signing: a cert in CurrentUser\My (e.g. a token/HSM cert)
    [string]$TimestampUrl = 'http://timestamp.digicert.com',
    [switch]$Sign,
    [switch]$Install,
    [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
$Repo = Split-Path -Parent $PSScriptRoot
$Kit = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.22621.0\x64'

if ($Uninstall) {
    $p = Get-AppxPackage -Name $PackageName -ErrorAction SilentlyContinue
    if ($p) { Remove-AppxPackage -Package $p.PackageFullName; "removed $($p.PackageFullName)" } else { 'not installed' }
    return
}
if (-not $ExternalDir) { throw '-ExternalDir is required (the folder that holds bounce.exe and bounce_shell.dll)' }
$ExternalDir = (Resolve-Path $ExternalDir).Path

# Single sources of truth: the DLL's extension list and menu CLSID.
function Get-ProductExts {
    $src = Get-Content (Join-Path $Repo 'shell\win\src\reg.rs') -Raw
    $m = [regex]::Match($src, 'PRODUCT_EXTS:\s*&\[&str\]\s*=\s*&\[(?<body>[^\]]*)\]')
    if (-not $m.Success) { throw 'PRODUCT_EXTS not found in reg.rs' }
    @([regex]::Matches($m.Groups['body'].Value, '"(\.[A-Za-z0-9]+)"') | ForEach-Object { $_.Groups[1].Value })
}
function Get-MenuClsid {
    $src = Get-Content (Join-Path $Repo 'shell\win\src\com.rs') -Raw
    $m = [regex]::Match($src, 'CLSID_BOUNCE_MENU:\s*Guid\s*=\s*Guid::new\(0x(?<a>[0-9A-Fa-f_]+),\s*0x(?<b>[0-9A-Fa-f]+),\s*0x(?<c>[0-9A-Fa-f]+),\s*\[(?<d>[^\]]+)\]')
    if (-not $m.Success) { throw 'CLSID_BOUNCE_MENU not found in com.rs' }
    $d = @([regex]::Matches($m.Groups['d'].Value, '0x([0-9A-Fa-f]{2})') | ForEach-Object { $_.Groups[1].Value })
    ('{0}-{1}-{2}-{3}-{4}' -f $m.Groups['a'].Value.Replace('_', ''), $m.Groups['b'].Value, $m.Groups['c'].Value, ($d[0..1] -join ''), ($d[2..7] -join '')).ToUpper()
}

function New-Logo([string]$path, [int]$size) {
    Add-Type -AssemblyName System.Drawing
    $bmp = New-Object System.Drawing.Bitmap $size, $size
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.TextRenderingHint = 'AntiAliasGridFit'
    $g.Clear([System.Drawing.Color]::FromArgb(255, 18, 20, 23))
    $font = New-Object System.Drawing.Font('Segoe UI Semibold', [single]($size * 0.55), [System.Drawing.FontStyle]::Bold, [System.Drawing.GraphicsUnit]::Pixel)
    $brush = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 232, 163, 61))
    $fmt = New-Object System.Drawing.StringFormat
    $fmt.Alignment = 'Center'; $fmt.LineAlignment = 'Center'
    $g.DrawString('B', $font, $brush, (New-Object System.Drawing.RectangleF 0, 0, $size, $size), $fmt)
    $g.Dispose()
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

$clsid = Get-MenuClsid
$exts = Get-ProductExts
$items = ($exts | ForEach-Object {
        "            <desktop5:ItemType Type=`"$_`"><desktop5:Verb Id=`"BOUNCE`" Clsid=`"$clsid`" /></desktop5:ItemType>"
    }) -join "`r`n"
$template = Get-Content (Join-Path $Repo 'packaging\win\AppxManifest.template.xml') -Raw
if ($template -notmatch [regex]::Escape($clsid)) { throw "manifest template COM class id does not match CLSID_BOUNCE_MENU $clsid" }
if ($Version -notmatch '^\d+\.\d+\.\d+\.\d+$') { throw "-Version must be four numeric parts (got '$Version')" }
if ($PackageName -notmatch '^[A-Za-z0-9.\-]{3,50}$') { throw "invalid -PackageName '$PackageName'" }
$pubXml = [System.Security.SecurityElement]::Escape($Publisher)
$manifest = $template.Replace('@@EXT_ITEMS@@', $items).Replace('@@VERSION@@', $Version).Replace('@@NAME@@', $PackageName).Replace('@@PUBLISHER@@', $pubXml)

$stage = Join-Path $OutDir 'stage'
if (Test-Path $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
New-Item -ItemType Directory -Force (Join-Path $stage 'Images') | Out-Null
Set-Content -LiteralPath (Join-Path $stage 'AppxManifest.xml') -Value $manifest -Encoding UTF8
New-Logo (Join-Path $stage 'Images\StoreLogo.png') 50
New-Logo (Join-Path $stage 'Images\Square44x44Logo.png') 44
New-Logo (Join-Path $stage 'Images\Square150x150Logo.png') 150

$msix = Join-Path $OutDir $MsixName
# /nv: a sparse package deliberately omits the files its manifest names (they live in ExternalDir), so
# only semantic file-presence validation is skipped; the manifest is still schema-validated.
& "$Kit\makeappx.exe" pack /d $stage /p $msix /nv /o | Out-Host
if ($LASTEXITCODE -ne 0) { throw "makeappx failed ($LASTEXITCODE)" }
"package: $msix ($((Get-Item $msix).Length) bytes, $($exts.Count) file types, CLSID $clsid)"

if ($Sign) {
    if ($PfxPath) {
        # Release: the .pfx subject must equal the manifest Publisher or Add-AppxPackage rejects the package.
        $pw = $env:BOUNCE_PFX_PASSWORD
        $pfx = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2 (Resolve-Path $PfxPath).Path, $pw
        if ($pfx.Subject -ne $Publisher) { throw "pfx subject '$($pfx.Subject)' != manifest Publisher '$Publisher'" }
        $args_ = @('sign', '/fd', 'SHA256', '/f', (Resolve-Path $PfxPath).Path)
        if ($pw) { $args_ += @('/p', $pw) }
    } else {
        $cert = if ($CertThumbprint) { Get-Item "Cert:\CurrentUser\My\$CertThumbprint" -ErrorAction SilentlyContinue }
                else { Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq $Publisher -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date) } |
                       Sort-Object NotAfter -Descending | Select-Object -First 1 }
        if (-not $cert) { throw "no signing cert for '$Publisher' (dev: Alex runs tools\dev_cert_setup.ps1 -Install, elevated, first)" }
        if ($cert.Subject -ne $Publisher) { throw "cert subject '$($cert.Subject)' != manifest Publisher '$Publisher'" }
        $args_ = @('sign', '/fd', 'SHA256', '/sha1', $cert.Thumbprint, '/s', 'My')
    }
    # Timestamp release signatures so the package stays installable after the cert expires (dev: skipped).
    if ($Publisher -ne 'CN=MDMAchine BOUNCE Dev' -and $TimestampUrl) { $args_ += @('/tr', $TimestampUrl, '/td', 'SHA256') }
    & "$Kit\signtool.exe" @args_ $msix | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "signtool failed ($LASTEXITCODE)" }
    "signed for $Publisher"
}

if ($Install) {
    Add-AppxPackage -Path $msix -ExternalLocation $ExternalDir
    $p = Get-AppxPackage -Name $PackageName
    if (-not $p) { throw 'Add-AppxPackage reported success but the package is not registered' }
    "installed $($p.PackageFullName) -> $ExternalDir"
}
