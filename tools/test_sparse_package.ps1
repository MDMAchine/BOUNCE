# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

<#
.SYNOPSIS
  Slice 2b teeth for the sparse package. Exit 0 = PASS, 1 = FAIL.
  Ungated: makeappx schema validation + a consistency check of the PACKED manifest against its sources
  of truth (cert subject in dev_cert_setup.ps1, CLSID_BOUNCE_MENU in com.rs, PRODUCT_EXTS in reg.rs).
  Gated on the dev cert (tools\dev_cert_setup.ps1 -Status): sign, install, verify, uninstall, verify
  gone. Without the cert that half is reported INFORMATIONAL, never PASS.
#>
param([string]$Work = 'C:\MD_FastScratch\bounce_build\pkgtest')

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
$Repo = Split-Path -Parent $PSScriptRoot
$Kit = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.22621.0\x64'
$fail = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "  ok    $what" } else { "  FAIL  $what"; $script:fail++ }
}

if (Test-Path $Work) { Remove-Item -LiteralPath $Work -Recurse -Force }
$ext = Join-Path $Work 'ext'; $out = Join-Path $Work 'out'; $unpacked = Join-Path $Work 'unpacked'
New-Item -ItemType Directory -Force $ext, $out | Out-Null
$dll = Get-ChildItem 'C:\MD_FastScratch\bounce_build\target\debug' -Filter bounce_shell.dll | Select-Object -First 1
if (-not $dll) { throw 'build bounce-shell first' }
Copy-Item $dll.FullName $ext

"== build"
& (Join-Path $PSScriptRoot 'package_sparse.ps1') -ExternalDir $ext -OutDir $out
$msix = Join-Path $out 'BOUNCE.Dev.msix'
Check (Test-Path $msix) 'makeappx produced the package (manifest passed schema validation)'

"== packed manifest vs sources of truth"
& "$Kit\makeappx.exe" unpack /p $msix /d $unpacked /nv /o | Out-Null
[xml]$m = Get-Content (Join-Path $unpacked 'AppxManifest.xml') -Raw
$ns = New-Object System.Xml.XmlNamespaceManager $m.NameTable
$ns.AddNamespace('f', 'http://schemas.microsoft.com/appx/manifest/foundation/windows10')
$ns.AddNamespace('com', 'http://schemas.microsoft.com/appx/manifest/com/windows10')
$ns.AddNamespace('d5', 'http://schemas.microsoft.com/appx/manifest/desktop/windows10/5')
$ns.AddNamespace('u10', 'http://schemas.microsoft.com/appx/manifest/uap/windows10/10')

$certSubject = [regex]::Match((Get-Content (Join-Path $PSScriptRoot 'dev_cert_setup.ps1') -Raw), "\`$Subject\s*=\s*'([^']+)'").Groups[1].Value
$publisher = $m.SelectSingleNode('/f:Package/f:Identity', $ns).Publisher
Check ($publisher -eq $certSubject) "Publisher '$publisher' == dev cert subject '$certSubject'"

$com = [regex]::Match((Get-Content (Join-Path $Repo 'shell\win\src\com.rs') -Raw), 'CLSID_BOUNCE_MENU:\s*Guid\s*=\s*Guid::new\(0x([0-9A-Fa-f_]+),\s*0x([0-9A-Fa-f]+),\s*0x([0-9A-Fa-f]+),\s*\[([^\]]+)\]')
$d = @([regex]::Matches($com.Groups[4].Value, '0x([0-9A-Fa-f]{2})') | ForEach-Object { $_.Groups[1].Value })
$clsid = ('{0}-{1}-{2}-{3}-{4}' -f $com.Groups[1].Value.Replace('_', ''), $com.Groups[2].Value, $com.Groups[3].Value, ($d[0..1] -join ''), ($d[2..7] -join '')).ToUpper()
$class = $m.SelectSingleNode('//com:Class', $ns)
Check ($class.Id.ToUpper() -eq $clsid) "COM class $($class.Id) == CLSID_BOUNCE_MENU $clsid"
Check ($class.Path -eq 'bounce_shell.dll') "COM class path '$($class.Path)' == bounce_shell.dll"
$verbs = @($m.SelectNodes('//d5:Verb', $ns))
$badVerb = @($verbs | Where-Object { $_.Clsid.ToUpper() -ne $clsid }).Count
Check ($verbs.Count -gt 0 -and $badVerb -eq 0) "$($verbs.Count) menu verbs, all bound to $clsid (mismatched: $badVerb)"

$src = [regex]::Match((Get-Content (Join-Path $Repo 'shell\win\src\reg.rs') -Raw), 'PRODUCT_EXTS:\s*&\[&str\]\s*=\s*&\[([^\]]*)\]').Groups[1].Value
$want = @([regex]::Matches($src, '"(\.[A-Za-z0-9]+)"') | ForEach-Object { $_.Groups[1].Value }) | Sort-Object
$have = @($m.SelectNodes('//d5:ItemType', $ns) | ForEach-Object { $_.Type }) | Sort-Object
$diff = Compare-Object $want $have
Check ($want.Count -gt 20 -and -not $diff) "file types: manifest $($have.Count) == PRODUCT_EXTS $($want.Count)$(if ($diff) { ' diff: ' + (($diff | ForEach-Object { $_.SideIndicator + $_.InputObject }) -join ' ') })"
$ext_ok = $m.SelectSingleNode('/f:Package/f:Properties/u10:AllowExternalContent', $ns).InnerText -eq 'true'
Check $ext_ok 'AllowExternalContent = true (sparse package)'
foreach ($img in 'StoreLogo', 'Square44x44Logo', 'Square150x150Logo') {
    Check (Test-Path (Join-Path $unpacked "Images\$img.png")) "logo $img.png packed"
}

"== signed install / uninstall"
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'dev_cert_setup.ps1') -Status | Out-Null
if ($LASTEXITCODE -eq 0) {
    & (Join-Path $PSScriptRoot 'package_sparse.ps1') -ExternalDir $ext -OutDir $out -Sign -Install
    $p = Get-AppxPackage -Name 'MDMAchine.BOUNCE.Dev'
    Check ([bool]$p) 'package registered after signed install'
    if ($p) {
        $mf = Get-AppxPackageManifest -Package $p.PackageFullName
        Check ($mf.Package.Identity.Publisher -eq $certSubject) 'installed identity publisher matches'
        $sig = Get-AuthenticodeSignature $msix
        Check ($sig.SignerCertificate.Subject -eq $certSubject) "msix signer '$($sig.SignerCertificate.Subject)'"
    }
    & (Join-Path $PSScriptRoot 'package_sparse.ps1') -Uninstall
    Check (-not (Get-AppxPackage -Name 'MDMAchine.BOUNCE.Dev')) 'package gone after uninstall'
} else {
    "  INFORMATIONAL: dev cert not installed (Alex: tools\dev_cert_setup.ps1 -Install, elevated); sign/install/uninstall not exercised"
}

if ($fail) { "RESULT: FAIL ($fail)"; exit 1 } else { "RESULT: PASS"; exit 0 }
