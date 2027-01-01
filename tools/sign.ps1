<#
.SYNOPSIS
  Signs programs with a certificate from the user or machine store. Without one it does nothing.

.DESCRIPTION
  The thumbprint comes from -Thumbprint or HUSHWISP_SIGN_THUMBPRINT. If both are empty the script
  prints UNSIGNED and exits 0, so the same build works before a certificate exists.
  Exit 1 means that a file is missing or was not signed correctly.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string[]]$Files,
    [string]$Thumbprint = $env:HUSHWISP_SIGN_THUMBPRINT,
    [switch]$NoTimestamp
)
$ErrorActionPreference = 'Stop'
$timestampServer = 'http://timestamp.digicert.com'

function Get-SignTool {
    $root = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    $found = Get-ChildItem -Path $root -Directory -Filter '10.*' -ErrorAction SilentlyContinue |
        Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName 'x64\signtool.exe' } |
        Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (-not $found) { throw 'signtool.exe was not found under the Windows SDK.' }
    $found
}

function Get-Certificate([string]$Id) {
    foreach ($store in 'CurrentUser', 'LocalMachine') {
        $path = "Cert:\$store\My\$Id"
        if (Test-Path -LiteralPath $path) {
            return @{ Certificate = Get-Item -LiteralPath $path; Machine = $store -eq 'LocalMachine' }
        }
    }
    throw 'The certificate is not in a personal store.'
}

function Assert-Signed([string]$File, [string]$Id, [bool]$SelfSigned) {
    $signature = Get-AuthenticodeSignature -LiteralPath $File
    $name = Split-Path $File -Leaf
    if (-not $signature.SignerCertificate -or $signature.SignerCertificate.Thumbprint -ne $Id) {
        throw "${name}: not signed by the given certificate."
    }
    # Nobody trusts a self-signed test certificate, which Windows reports as UnknownError. A changed
    # file is HashMismatch and always fails.
    $accepted = if ($SelfSigned) { 'Valid', 'UnknownError', 'NotTrusted' } else { , 'Valid' }
    if ($accepted -notcontains [string]$signature.Status) {
        throw "${name}: signature status is $($signature.Status)."
    }
}

try {
    $paths = @(foreach ($file in $Files) { (Resolve-Path -LiteralPath $file).ProviderPath })
    $id = ([string]$Thumbprint -replace '\s', '').ToUpperInvariant()
    if (-not $id) {
        Write-Output 'UNSIGNED'
        exit 0
    }
    if ($id -notmatch '^[0-9A-F]{40}$') { throw 'The thumbprint must have 40 hex digits.' }
    $tool = Get-SignTool
    $found = Get-Certificate $id
    $selfSigned = $found.Certificate.Subject -eq $found.Certificate.Issuer

    $arguments = @('sign', '/fd', 'SHA256', '/sha1', $id)
    if ($found.Machine) { $arguments += '/sm' }
    if (-not $NoTimestamp) { $arguments += @('/tr', $timestampServer, '/td', 'SHA256') }
    & $tool @arguments @paths
    if ($LASTEXITCODE -ne 0) { throw "signtool sign failed with $LASTEXITCODE." }
    foreach ($path in $paths) { Assert-Signed $path $id $selfSigned }
    if (-not $selfSigned) {
        $verify = @('verify', '/pa')
        if (-not $NoTimestamp) { $verify += '/tw' }
        & $tool @verify @paths
        if ($LASTEXITCODE -ne 0) { throw "signtool verify failed with $LASTEXITCODE." }
    }
    Write-Output "SIGNED $($paths.Count) files"
    exit 0
} catch {
    Write-Output "SIGNING FAILED: $($_.Exception.Message)"
    exit 1
}
