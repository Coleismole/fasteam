<#
.SYNOPSIS
  Writes update.txt and SHA256SUMS for the finished files of a release.

.DESCRIPTION
  -Folder holds hushwisp-<version>-setup.exe and hushwisp-<version>-x64.zip, both final: a later change
  of a byte makes them worthless. The version is that of the workspace. -Commit is what they were
  built from, -Date the day that the programs themselves name. The form of the text is fixed by
  docs/phase6/SPEC.md 4.1.
  With -WingetDir it also fills in the templates of packaging/winget and puts them there. That needs a
  LICENSE, because winget wants to know it. Not the same folder: a release holds no other files.
  Prints the text. Any problem exits 1 and leaves neither file.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Folder,
    [Parameter(Mandatory = $true)][string]$Commit,
    [string]$Date = $env:HUSHWISP_DATE,
    [string]$WingetDir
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

    $setup = "hushwisp-$version-setup.exe"
    $zip = "hushwisp-$version-x64.zip"
    foreach ($name in $setup, $zip) {
        if (-not (Test-Path -LiteralPath (Join-Path $out $name) -PathType Leaf)) { throw "$name is missing." }
    }
    $size = (Get-Item -LiteralPath (Join-Path $out $setup)).Length
    if ($size -lt 1 -or $size -gt $sizeLimit) { throw "The setup has $size bytes, the limit is $sizeLimit." }

    $hash = { param([string]$Name) (Get-FileHash -LiteralPath (Join-Path $out $Name) -Algorithm SHA256).Hash.ToLowerInvariant() }
    if (-not $Date) { $Date = [DateTime]::UtcNow.ToString('yyyy-MM-dd', [Globalization.CultureInfo]::InvariantCulture) }
    if ($Date -cnotmatch '\A[0-9]{4}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])\z') { throw 'The date must look like 2027-02-01.' }
    $text = @(
        'hushwisp-update 1'
        "version $version"
        "date $Date"
        "commit $Commit"
        "file $setup"
        "size $size"
        "sha256 $(& $hash $setup)"
        'end'
    ) -join "`n"
    [IO.File]::WriteAllText($written[0], "$text`n", $ascii)
    $sums = foreach ($name in $setup, $zip, 'update.txt') { "$(& $hash $name)  $name`n" }
    [IO.File]::WriteAllText($written[1], -join $sums, $ascii)

    if ($WingetDir) {
        $target = (New-Item -ItemType Directory -Force -Path $WingetDir).FullName
        if ($target.TrimEnd('\') -eq $out.TrimEnd('\')) { throw 'The files for winget need a folder of their own.' }
        $licence = Join-Path $root 'LICENSE'
        if (-not (Test-Path -LiteralPath $licence -PathType Leaf)) { throw 'There is no LICENSE, and winget wants to know it.' }
        $values = @{
            VERSION = $version
            DATE    = $Date
            SHA256  = (& $hash $setup).ToUpperInvariant()
            LICENCE = ([IO.File]::ReadAllLines($licence) | Where-Object { $_.Trim() } | Select-Object -First 1).Trim()
        }
        $templates = @(Get-ChildItem -LiteralPath (Join-Path $root 'packaging\winget') -Filter '*.yaml')
        if ($templates.Count -ne 3) { throw "expected three templates for winget, found $($templates.Count)" }
        foreach ($template in $templates) {
            $filled = [regex]::Replace([IO.File]::ReadAllText($template.FullName), '\{([A-Z0-9]+)\}', {
                    param($match)
                    if (-not $values.ContainsKey($match.Groups[1].Value)) { throw "$($template.Name): nobody knows $($match.Value)." }
                    $values[$match.Groups[1].Value]
                })
            $written += Join-Path $target $template.Name
            [IO.File]::WriteAllText($written[-1], $filled, (New-Object Text.UTF8Encoding $false))
        }
    }
    Write-Output $text
    exit 0
} catch {
    foreach ($file in $written) { if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file } }
    Write-Output "NO TEXT: $($_.Exception.Message)"
    exit 1
}
