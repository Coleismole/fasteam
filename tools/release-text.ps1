<#
.SYNOPSIS
  Writes update.txt and SHA256SUMS for the finished files of a release.

.DESCRIPTION
  -Folder holds fasteam-<version>-setup.exe and fasteam-<version>-x64.zip, both final: a later change
  of a byte makes them worthless. The version is that of the workspace. -Commit is what they were
  built from. The form of the text is fixed by docs/phase6/SPEC.md 4.1.
  Prints the text. Any problem exits 1 and leaves neither file.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Folder,
    [Parameter(Mandatory = $true)][string]$Commit
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$ascii = New-Object Text.ASCIIEncoding
$sizeLimit = 25MB
$written = @()

try {
    $out = (Resolve-Path -LiteralPath $Folder).ProviderPath
    $written = 'update.txt', 'SHA256SUMS' | ForEach-Object { Join-Path $out $_ }
    if ($Commit -cnotmatch '\A[0-9a-f]{40}\z') { throw 'The commit must have 40 hex digits in lower case.' }
    $manifest = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'))
    if ($manifest -notmatch '(?ms)^\[workspace\.package\][^\[]*?^version\s*=\s*"(\d+\.\d+\.\d+)"') { throw 'No workspace version in Cargo.toml.' }
    $version = $Matches[1]

    $setup = "fasteam-$version-setup.exe"
    $zip = "fasteam-$version-x64.zip"
    foreach ($name in $setup, $zip) {
        if (-not (Test-Path -LiteralPath (Join-Path $out $name) -PathType Leaf)) { throw "$name is missing." }
    }
    $size = (Get-Item -LiteralPath (Join-Path $out $setup)).Length
    if ($size -lt 1 -or $size -gt $sizeLimit) { throw "The setup has $size bytes, the limit is $sizeLimit." }

    $hash = { param([string]$Name) (Get-FileHash -LiteralPath (Join-Path $out $Name) -Algorithm SHA256).Hash.ToLowerInvariant() }
    $date = [DateTime]::UtcNow.ToString('yyyy-MM-dd', [Globalization.CultureInfo]::InvariantCulture)
    $text = @(
        'fasteam-update 1'
        "version $version"
        "date $date"
        "commit $Commit"
        "file $setup"
        "size $size"
        "sha256 $(& $hash $setup)"
        'end'
    ) -join "`n"
    [IO.File]::WriteAllText($written[0], "$text`n", $ascii)
    $sums = foreach ($name in $setup, $zip, 'update.txt') { "$(& $hash $name)  $name`n" }
    [IO.File]::WriteAllText($written[1], -join $sums, $ascii)
    Write-Output $text
    exit 0
} catch {
    foreach ($file in $written) { if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file } }
    Write-Output "NO TEXT: $($_.Exception.Message)"
    exit 1
}
