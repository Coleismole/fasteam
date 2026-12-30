<#
.SYNOPSIS
  Puts the two built programs, a readme and the licences into one zip and writes SHA256SUMS.

.DESCRIPTION
  -BinDir holds fasteam.exe and fasteam-ui.exe. The zip name says "unsigned" unless both carry a
  valid signature. Needs cargo, because the licence list comes from the locked dependency tree.
  Prints the zip path. Any problem exits 1 and leaves no zip.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$BinDir,
    [Parameter(Mandatory = $true)][string]$OutDir
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$programs = 'fasteam.exe', 'fasteam-ui.exe'
$sizeLimit = 25MB
$utf8 = New-Object Text.UTF8Encoding $false
# cargo writes UTF-8. Windows PowerShell would otherwise read it with the OEM code page.
[Console]::OutputEncoding = $utf8

$readme = @'
fasteam VERSION - development build
===================================

A lightweight desktop client for Steam on Windows. This is a test version without sign-in, library,
downloads or launching. It is meant for developers only.

READ THIS FIRST
- Unofficial. Not affiliated with, endorsed by or supported by Valve. Steam is a trademark of Valve
  Corporation.
- It may conflict with the Steam Subscriber Agreement, which bars unauthorised software that controls
  Steam. Using it could cost you access to your account.
- While fasteam runs, a Steam game started from its own shortcut may find our signed-out core instead
  of the normal Steam program and fail to start. Quit fasteam before you play.
- It contains no Valve files. It loads the ones in your own Steam install, unmodified.
- It does not bypass, patch or emulate DRM, VAC or any anti-cheat, and does not modify games.

USE
- Keep both programs in the same folder and start fasteam.exe. Quit from the icon near the clock.
- "fasteam.exe --quit" does the same from a command line.
- To remove it, quit and delete this folder and the folder "fasteam" in %LOCALAPPDATA%, which holds
  the logs.

Licences of the parts used are in THIRD-PARTY.txt.
'@

$mitText = @'
Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense,
and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial
portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT
LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
'@

function Invoke-Cargo([string[]]$Arguments) {
    Push-Location -LiteralPath $root
    try {
        $out = & cargo @Arguments
        if ($LASTEXITCODE -ne 0) { throw "cargo $($Arguments[0]) failed with $LASTEXITCODE." }
        $out
    } finally { Pop-Location }
}

# Texts often differ only in line ends and spacing, so those do not count when comparing.
function Read-Text([string]$Path) {
    $text = [IO.File]::ReadAllText($Path, $utf8) -replace "`r`n?", "`n"
    ($text -split "`n" | ForEach-Object { $_.TrimEnd() }) -join "`n" | ForEach-Object { $_.Trim("`n") }
}

function Get-LicenceFiles([string]$Folder) {
    $entries = @(Get-ChildItem -LiteralPath $Folder | Where-Object {
            $_.Name -match '^(licen[cs]es?|copying|unlicense|notices?|copyright|authors)([-._ ].*)?$' -and $_.Extension -ne '.spdx' })
    foreach ($entry in $entries | Sort-Object Name) {
        if ($entry.PSIsContainer) {
            # Slint offers three licences here. We use the royalty-free one and never the GPL.
            Get-ChildItem -LiteralPath $entry.FullName -File | Sort-Object Name |
                Where-Object { $_.Name -notmatch '^(GPL|LicenseRef-Slint-Software)' }
        } else { $entry }
    }
}

function New-ThirdPartyText {
    $target = 'x86_64-pc-windows-msvc'
    # "normal" without proc macros is what ends up inside the programs.
    $tree = Invoke-Cargo @('tree', '--locked', '-p', 'fasteam', '-p', 'fasteam-ui', '--target', $target,
        '-e', 'normal,no-proc-macro', '--prefix', 'none', '-f', '{p}|{l}')
    $lines = @($tree | ForEach-Object { $_ -replace ' \(\*\)$', '' } |
            Where-Object { $_ -and $_ -notmatch '^fasteam[a-z-]* v[^ ]+ \(' } | Sort-Object -Unique)
    if ($lines.Count -lt 10) { throw 'cargo listed too few packages.' }
    $metadata = (Invoke-Cargo @('metadata', '--locked', '--format-version', '1', '--filter-platform', $target)) -join "`n" |
        ConvertFrom-Json
    $byName = @{}
    foreach ($package in $metadata.packages) { $byName["$($package.name) v$($package.version)"] = $package }

    $texts = New-Object Collections.Generic.List[string]
    $number = New-Object Collections.Hashtable ([StringComparer]::Ordinal) # text -> its number in the second part
    $addText = {
        param([string]$Text)
        if (-not $number.ContainsKey($Text)) {
            $texts.Add($Text)
            $number[$Text] = $texts.Count
        }
        $number[$Text]
    }
    $rows = New-Object Collections.Generic.List[object]
    $donors = @{}
    foreach ($line in $lines) {
        $key, $licence = $line -split '\|', 2
        $package = $byName[$key]
        if (-not $package) { throw "$key is missing in cargo metadata." }
        if ($licence -match 'LicenseRef-Slint-Royalty-free-2\.0') { $licence = 'LicenseRef-Slint-Royalty-free-2.0' }
        $used = @(foreach ($file in Get-LicenceFiles (Split-Path $package.manifest_path -Parent)) {
                $text = Read-Text $file.FullName
                if ($text -match 'Apache License\s+Version 2\.0, January 2004' -and -not $donors['Apache-2.0']) { $donors['Apache-2.0'] = $text }
                if ($text -match '^Boost Software License - Version 1\.0') { $donors['BSL-1.0'] = $text }
                & $addText $text
            })
        $rows.Add([pscustomobject]@{ Key = $key; Licence = $licence; Used = $used; Package = $package })
    }
    # Some packages name a licence but ship no text. MIT needs the authors, the others are fixed texts
    # that another package brings along.
    foreach ($row in $rows | Where-Object { $_.Used.Count -eq 0 }) {
        if ($row.Licence -match '\bMIT\b') {
            $authors = @($row.Package.authors | ForEach-Object { ($_ -replace '\s*<[^>]*>', '').Trim() } | Where-Object { $_ })
            $holder = if ($authors.Count -gt 0) { $authors -join ', ' } else { "the $($row.Package.name) authors" }
            $text = "MIT License`n`nCopyright (c) $holder`n`n$($mitText -replace "`r", '')"
        } else {
            $text = $donors[$row.Licence]
            if (-not $text) { throw "$($row.Key): no text for licence '$($row.Licence)'." }
        }
        $row.Used = @(& $addText $text)
    }
    $rust = & $addText "MIT License`n`nCopyright (c) The Rust Project Contributors`n`n$($mitText -replace "`r", '')"

    $out = New-Object Collections.Generic.List[string]
    $out.Add('Third-party software inside fasteam.exe and fasteam-ui.exe')
    $out.Add('')
    $out.Add('Where a licence says "OR", any one of the choices applies. The numbers name the texts below.')
    $out.Add('')
    $out.Add("Rust standard library | MIT OR Apache-2.0 | text $rust")
    foreach ($row in $rows) { $out.Add("$($row.Key) | $($row.Licence) | text $($row.Used -join ', ')") }
    for ($i = 0; $i -lt $texts.Count; $i++) {
        $out.Add('')
        $out.Add('=' * 80)
        $out.Add("Text $($i + 1)")
        $out.Add('=' * 80)
        $out.Add('')
        $out.Add($texts[$i])
    }
    ($out -join "`n") + "`n"
}

$stage = $null
$zip = $null
try {
    $manifest = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'))
    if ($manifest -notmatch '(?ms)^\[workspace\.package\][^\[]*?^version\s*=\s*"(\d+)\.(\d+)\.(\d+)"') { throw 'No workspace version in Cargo.toml.' }
    $version = "$($Matches[1]).$($Matches[2]).$($Matches[3])"

    $sources = @(foreach ($name in $programs) { (Resolve-Path -LiteralPath (Join-Path $BinDir $name)).ProviderPath })
    $signed = $true
    foreach ($source in $sources) {
        $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($source)
        $file = "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart).$($info.FilePrivatePart)"
        $product = "$($info.ProductMajorPart).$($info.ProductMinorPart).$($info.ProductBuildPart).$($info.ProductPrivatePart)"
        if ($file -ne "$version.0" -or $product -ne "$version.0") {
            throw "$(Split-Path $source -Leaf): version $file / $product, expected $version.0."
        }
        if ((Get-AuthenticodeSignature -LiteralPath $source).Status -ne 'Valid') { $signed = $false }
    }
    $suffix = if ($signed) { '' } else { '-unsigned' }

    $out = (New-Item -ItemType Directory -Force -Path $OutDir).FullName
    $stage = (New-Item -ItemType Directory -Path (Join-Path $out "stage-$([guid]::NewGuid().ToString('N'))")).FullName
    foreach ($source in $sources) { Copy-Item -LiteralPath $source -Destination $stage }
    $crlf = { param([string]$Text) $Text -replace "`r", '' -replace "`n", "`r`n" }
    [IO.File]::WriteAllText((Join-Path $stage 'README.txt'), (& $crlf ($readme.Replace('VERSION', $version) + "`n")), $utf8)
    [IO.File]::WriteAllText((Join-Path $stage 'THIRD-PARTY.txt'), (& $crlf (New-ThirdPartyText)), $utf8)

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $path = Join-Path $out "fasteam-$version-x64$suffix.zip"
    if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    $zip = $path
    [IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip, [IO.Compression.CompressionLevel]::Optimal, $false)

    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try { $names = @($archive.Entries | ForEach-Object { $_.FullName } | Sort-Object) } finally { $archive.Dispose() }
    $expected = @($programs + 'README.txt', 'THIRD-PARTY.txt' | Sort-Object)
    if (($names -join '|') -ne ($expected -join '|')) { throw "Unexpected zip content: $($names -join ', ')" }
    $size = (Get-Item -LiteralPath $zip).Length
    if ($size -gt $sizeLimit) { throw "The zip has $size bytes, the limit is $sizeLimit." }

    # Last, so the hash is that of the final file.
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText((Join-Path $out 'SHA256SUMS'), "$hash  $(Split-Path $zip -Leaf)`n", $utf8)
    $done = $zip
    $zip = $null
    Write-Output $done
    $code = 0
} catch {
    Write-Output "PACKAGING FAILED: $($_.Exception.Message)"
    if ($zip -and (Test-Path -LiteralPath $zip)) { Remove-Item -LiteralPath $zip }
    $code = 1
} finally {
    if ($stage) { Remove-Item -LiteralPath $stage -Recurse -Force } # always the new folder made above
}
exit $code
