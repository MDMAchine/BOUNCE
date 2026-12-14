# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

<#
.SYNOPSIS
  Local-only self-signed signing cert for BOUNCE's Win11 sparse package (Slice 2).

.DESCRIPTION
  Windows 11 only shows a packaged IExplorerCommand in the top-level context menu when the sparse
  package is signed by a certificate the machine trusts. This script manages one dev certificate:

    -Install  (elevated)  Creates the cert in YOUR CurrentUser\My store (private key, non-exportable)
                          if it is not already there, and trusts its public half in
                          LocalMachine\TrustedPeople (NOT Root: it cannot act as a CA).
                          Idempotent: re-running reuses the existing cert and repairs missing trust.
    -Remove   (elevated)  Removes the BOUNCE dev package for this user if installed, then every
                          cert that matches BOTH the exact subject and the BOUNCE friendly name
                          from CurrentUser\My and LocalMachine\TrustedPeople. Nothing else is touched.
    -Status   (any)       Read-only report. Exit 0 = ready to sign and install, 1 = not ready.

  The cert is for this machine only. Public releases need a real code-signing cert (HELD_FOR_ALEX).

.EXAMPLE
  # From an elevated PowerShell (same Windows account you build with):
  & C:\Projects\BOUNCE\tools\dev_cert_setup.ps1 -Install
  & C:\Projects\BOUNCE\tools\dev_cert_setup.ps1 -Status
  & C:\Projects\BOUNCE\tools\dev_cert_setup.ps1 -Remove
#>
[CmdletBinding(DefaultParameterSetName = 'Status')]
param(
    [Parameter(ParameterSetName = 'Install', Mandatory)] [switch]$Install,
    [Parameter(ParameterSetName = 'Remove', Mandatory)]  [switch]$Remove,
    [Parameter(ParameterSetName = 'Status')]             [switch]$Status
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3

# Must equal the Publisher attribute of packaging\win\AppxManifest.xml exactly.
$Subject      = 'CN=MDMAchine BOUNCE Dev'
$FriendlyName = 'BOUNCE dev package signing (local only)'
$PackageName  = 'MDMAchine.BOUNCE.Dev'
$CerOut       = 'C:\MD_FastScratch\bounce_build\cert\bounce_dev.cer'

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    (New-Object Security.Principal.WindowsPrincipal $id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-OurCerts([string]$store) {
    @(Get-ChildItem $store -ErrorAction SilentlyContinue |
        Where-Object { $_.Subject -eq $Subject -and $_.FriendlyName -eq $FriendlyName })
}

function Get-SigningCert {
    # A usable signing cert: ours, has its private key, not expired.
    @(Get-OurCerts 'Cert:\CurrentUser\My' |
        Where-Object { $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date).AddDays(7) } |
        Sort-Object NotAfter -Descending) | Select-Object -First 1
}

function Show-Status {
    $sign = Get-SigningCert
    $trusted = Get-OurCerts 'Cert:\LocalMachine\TrustedPeople'
    $pkg = Get-AppxPackage -Name $PackageName -ErrorAction SilentlyContinue
    if ($sign) {
        Write-Host "signing cert : $($sign.Thumbprint)  (CurrentUser\My, expires $($sign.NotAfter.ToString('yyyy-MM-dd')))"
    } else {
        Write-Host "signing cert : none"
    }
    $isTrusted = [bool]($sign -and ($trusted | Where-Object Thumbprint -eq $sign.Thumbprint))
    Write-Host "trusted      : $(if ($isTrusted) { 'yes (LocalMachine\TrustedPeople)' } else { 'no' })"
    Write-Host "dev package  : $(if ($pkg) { "$($pkg.PackageFullName)" } else { 'not installed' })"
    if ($sign -and $isTrusted) { Write-Host "READY: packaging scripts can sign and install."; return $true }
    Write-Host "NOT READY: run this script with -Install from an elevated PowerShell."
    return $false
}

switch ($PSCmdlet.ParameterSetName) {
    'Status' {
        if (Show-Status) { exit 0 } else { exit 1 }
    }
    'Install' {
        if (-not (Test-Admin)) { throw 'Run -Install from an elevated PowerShell (LocalMachine\TrustedPeople needs admin).' }
        $cert = Get-SigningCert
        if ($cert) {
            "reusing existing cert $($cert.Thumbprint)"
        } else {
            $cert = New-SelfSignedCertificate -Type Custom -Subject $Subject -FriendlyName $FriendlyName `
                -KeyUsage DigitalSignature -KeyAlgorithm RSA -KeyLength 3072 -HashAlgorithm SHA256 `
                -KeyExportPolicy NonExportable -CertStoreLocation 'Cert:\CurrentUser\My' `
                -NotAfter (Get-Date).AddYears(2) `
                -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
            "created cert $($cert.Thumbprint)"
        }
        New-Item -ItemType Directory -Force (Split-Path $CerOut) | Out-Null
        Export-Certificate -Cert $cert -FilePath $CerOut -Type CERT | Out-Null
        if (-not (Get-OurCerts 'Cert:\LocalMachine\TrustedPeople' | Where-Object Thumbprint -eq $cert.Thumbprint)) {
            Import-Certificate -FilePath $CerOut -CertStoreLocation 'Cert:\LocalMachine\TrustedPeople' | Out-Null
            # Import does not carry the friendly name; set it so -Remove can match it exactly.
            $t = Get-Item "Cert:\LocalMachine\TrustedPeople\$($cert.Thumbprint)"
            $t.FriendlyName = $FriendlyName
            "trusted $($cert.Thumbprint) in LocalMachine\TrustedPeople"
        } else {
            "already trusted in LocalMachine\TrustedPeople"
        }
        [void](Show-Status)
    }
    'Remove' {
        if (-not (Test-Admin)) { throw 'Run -Remove from an elevated PowerShell (LocalMachine\TrustedPeople needs admin).' }
        $pkg = Get-AppxPackage -Name $PackageName -ErrorAction SilentlyContinue
        if ($pkg) { Remove-AppxPackage -Package $pkg.PackageFullName; "removed package $($pkg.PackageFullName)" }
        foreach ($store in 'Cert:\LocalMachine\TrustedPeople', 'Cert:\CurrentUser\My') {
            foreach ($c in (Get-OurCerts $store)) {
                Remove-Item -LiteralPath "$store\$($c.Thumbprint)" -DeleteKey -ErrorAction SilentlyContinue
                if (Test-Path "$store\$($c.Thumbprint)") { Remove-Item -LiteralPath "$store\$($c.Thumbprint)" }
                "removed $($c.Thumbprint) from $store"
            }
        }
        if (Test-Path $CerOut) { Remove-Item -LiteralPath $CerOut; "removed $CerOut" }
        [void](Show-Status)
    }
}
