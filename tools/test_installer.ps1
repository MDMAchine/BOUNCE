# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

<#
.SYNOPSIS
  Teeth for the end-user setup bundle (tools\build_installer.ps1 + packaging\win\installer). Exit 0 = PASS.
  Ungated: release guards, bundle contents + packed release identity, install -> upgrade -> downgrade refused
  -> repair -> uninstall, all into a scratch root / scratch registry key / scratch shortcut dir (-SkipPackage).
  Package registration needs a trusted signing cert: reported INFORMATIONAL, never PASS.
#>
param([string]$Work = 'C:\MD_FastScratch\bounce_build\insttest')
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3
$Repo = Split-Path -Parent $PSScriptRoot
$Kit = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.22621.0\x64'
$fail = 0; $pass = 0
function Check([bool]$ok, [string]$what) { if ($ok) { "  ok    $what"; $script:pass++ } else { "  FAIL  $what"; $script:fail++ } }
function Try-Run([scriptblock]$sb) { try { & $sb *>&1 | Out-Null; $true } catch { $false } }

if (Test-Path $Work) { Remove-Item -LiteralPath $Work -Recurse -Force }
$dist = Join-Path $Work 'dist'; $out = Join-Path $Work 'out'
$root = Join-Path $Work 'root'; $lnkDir = Join-Path $Work 'startmenu'
$reg = "HKCU:\Software\MDMAchine\BOUNCE_insttest_$PID"
New-Item -ItemType Directory -Force $dist, $out | Out-Null
'stub exe' | Set-Content (Join-Path $dist 'bounce.exe'); 'stub dll' | Set-Content (Join-Path $dist 'bounce_shell.dll')
$builder = Join-Path $PSScriptRoot 'build_installer.ps1'
$pub = 'CN=BOUNCE Test Publisher, O=Test'

"== release guards"
Check (Test-Path $builder) 'tools\build_installer.ps1 exists'
Check (-not (Try-Run { & $builder -Version 1.0.0.0 -DistDir $dist -OutDir $out -Publisher 'CN=MDMAchine BOUNCE Dev' -Unsigned })) 'release refuses the dev publisher'
Check (-not (Try-Run { & $builder -Version 1.0.0.0 -DistDir $dist -OutDir $out -Publisher $pub })) 'release refuses to build without a signing cert'
Check (-not (Try-Run { & $builder -Version 1.0 -DistDir $dist -OutDir $out -Publisher $pub -Unsigned })) 'refuses a non four-part version'

"== bundles"
$z1 = Join-Path $out 'BOUNCE-Setup-1.0.0.0.zip'; $z2 = Join-Path $out 'BOUNCE-Setup-1.1.0.0.zip'
Check (Try-Run { & $builder -Version 1.0.0.0 -DistDir $dist -OutDir $out -Publisher $pub -Unsigned }) 'build 1.0.0.0 (unsigned test bundle)'
Check (Try-Run { & $builder -Version 1.1.0.0 -DistDir $dist -OutDir $out -Publisher $pub -Unsigned }) 'build 1.1.0.0'
$u1 = Join-Path $Work 'u1'; $u2 = Join-Path $Work 'u2'
if (Test-Path $z1) { Expand-Archive $z1 $u1 }; if (Test-Path $z2) { Expand-Archive $z2 $u2 }
$need = 'Install.cmd', 'install.ps1', 'uninstall.ps1', 'bundle.json', 'BOUNCE.msix', 'payload\bounce.exe', 'payload\bounce_shell.dll'
$missing = @($need | Where-Object { -not (Test-Path (Join-Path $u1 $_)) })
Check ($missing.Count -eq 0) "zip holds all $($need.Count) entries (missing: $($missing -join ', '))"
$bj = $null; if (Test-Path (Join-Path $u1 'bundle.json')) { $bj = Get-Content (Join-Path $u1 'bundle.json') -Raw | ConvertFrom-Json }
Check ($bj -and $bj.version -eq '1.0.0.0' -and $bj.package_name -eq 'MDMAchine.BOUNCE' -and $bj.publisher -eq $pub -and $bj.signed -eq $false) 'bundle.json identity/version/signed=false'
Check ($bj -and (Test-Path (Join-Path $u1 'BOUNCE.msix')) -and $bj.msix_sha256 -eq (Get-FileHash (Join-Path $u1 'BOUNCE.msix') -Algorithm SHA256).Hash) 'bundle.json sha256 matches BOUNCE.msix'
$idOk = $false
if (Test-Path (Join-Path $u2 'BOUNCE.msix')) {
    $unp = Join-Path $Work 'unpacked'
    & "$Kit\makeappx.exe" unpack /p (Join-Path $u2 'BOUNCE.msix') /d $unp /nv /o | Out-Null
    [xml]$m = Get-Content (Join-Path $unp 'AppxManifest.xml') -Raw
    $id = $m.Package.Identity
    "        packed identity: $($id.Name) | $($id.Publisher) | $($id.Version)"
    $idOk = ($id.Name -eq 'MDMAchine.BOUNCE' -and $id.Publisher -eq $pub -and $id.Version -eq '1.1.0.0')
}
Check $idOk 'packed manifest carries the release Name/Publisher/Version'

"== install / upgrade / downgrade / repair / uninstall (scratch root + registry, -SkipPackage)"
$common = @{ InstallRoot = $root; RegKey = $reg; ShortcutDir = $lnkDir; SkipPackage = $true }
function Inst([string]$dir, [hashtable]$extra = @{}) {
    $p = Join-Path $dir 'install.ps1'
    if (-not (Test-Path $p)) { return 99 }
    $a = $common + $extra
    $argv = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $p)
    foreach ($k in $a.Keys) { if ($a[$k] -is [bool]) { if ($a[$k]) { $argv += "-$k" } } else { $argv += "-$k"; $argv += $a[$k] } }
    & powershell.exe @argv | Out-Null; $LASTEXITCODE
}
function Ver { if (Test-Path $reg) { (Get-ItemProperty $reg).DisplayVersion } else { '<none>' } }
$rc = Inst $u1
Check ($rc -eq 0 -and (Test-Path "$root\app-1.0.0.0\bounce.exe") -and (Ver) -eq '1.0.0.0') "fresh install 1.0.0.0 (rc=$rc, reg=$(Ver))"
Check ((Test-Path "$lnkDir\BOUNCE.lnk") -and (Test-Path "$root\uninstall.ps1")) 'Start menu shortcut + uninstaller in place'
$us = if (Test-Path $reg) { (Get-ItemProperty $reg).UninstallString } else { '' }
Check ($us -like "*$root\uninstall.ps1*") "Add/Remove Programs UninstallString -> $us"
$rc = Inst $u2
Check ($rc -eq 0 -and (Test-Path "$root\app-1.1.0.0\bounce.exe") -and -not (Test-Path "$root\app-1.0.0.0") -and (Ver) -eq '1.1.0.0') "upgrade 1.1.0.0 into a new folder, old folder swept (rc=$rc, reg=$(Ver))"
$lt = if (Test-Path "$lnkDir\BOUNCE.lnk") { (New-Object -ComObject WScript.Shell).CreateShortcut("$lnkDir\BOUNCE.lnk").TargetPath } else { '' }
Check ($lt -eq "$root\app-1.1.0.0\bounce.exe") "shortcut retargeted to 1.1.0.0 ($lt)"
$rc = Inst $u1
Check ($rc -eq 3 -and (Ver) -eq '1.1.0.0' -and (Test-Path "$root\app-1.1.0.0\bounce.exe")) "downgrade to 1.0.0.0 refused, 1.1 intact (rc=$rc, reg=$(Ver))"
$rc = Inst $u2
Check ($rc -eq 0 -and (Test-Path "$root\app-1.1.0.0\bounce.exe") -and (Ver) -eq '1.1.0.0') "same-version repair (rc=$rc)"
$rc = Inst $u1 @{ AllowDowngrade = $true }
Check ($rc -eq 0 -and (Ver) -eq '1.0.0.0' -and -not (Test-Path "$root\app-1.1.0.0")) "-AllowDowngrade goes back to 1.0.0.0 (rc=$rc, reg=$(Ver))"
$rc = 99
if (Test-Path "$root\uninstall.ps1") {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$root\uninstall.ps1" -RegKey $reg -ShortcutDir $lnkDir -SkipPackage -Quiet | Out-Null; $rc = $LASTEXITCODE
}
Check ($rc -eq 0 -and -not (Test-Path $root) -and -not (Test-Path $reg) -and -not (Test-Path "$lnkDir\BOUNCE.lnk")) "uninstall removes root, registry entry, shortcut (rc=$rc)"
$bystander = Join-Path $Work 'not_bounce'; New-Item -ItemType Directory -Force $bystander | Out-Null; 'keep' | Set-Content "$bystander\keep.txt"
if (Test-Path (Join-Path $u1 'uninstall.ps1')) { & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $u1 'uninstall.ps1') -InstallRoot $bystander -RegKey $reg -ShortcutDir $lnkDir -SkipPackage -Quiet | Out-Null }
Check ((Test-Path "$bystander\keep.txt") -and (Test-Path (Join-Path $u1 'uninstall.ps1'))) 'uninstall leaves a non-BOUNCE folder alone'

"== signed package registration"
"  INFORMATIONAL  needs a trusted cert matching the bundle Publisher (release cert, or dev: dev_cert_setup.ps1 -Install + build_installer.ps1 -Dev); not exercised"

if (Test-Path $reg) { Remove-Item -LiteralPath $reg -Recurse -Force }
Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue
"RESULT: $pass passed, $fail failed"
if ($fail) { 'FAIL'; exit 1 } else { 'PASS'; exit 0 }
