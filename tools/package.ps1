<#
.SYNOPSIS
  Puts the four built programs, a readme and the licences into one zip and writes SHA256SUMS.

.DESCRIPTION
  -BinDir holds hushwisp.exe, hushwisp-ui.exe, hushwisp-web.exe and hushwisp-setup.exe, the last one built
  without a payload. What the zip holds is exactly the payload of the setup that users download: unpack
  it and name the folder in HUSHWISP_PAYLOAD. Needs cargo, because the licence list comes from the
  locked dependency tree.
  -Release is for files that will be published. It fails without a LICENSE in the repository. Without
  -Release the zip then says that there is no licence yet.
  Prints the zip path. Any problem exits 1 and leaves no zip.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$BinDir,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [switch]$Release
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$programs = 'hushwisp.exe', 'hushwisp-ui.exe', 'hushwisp-web.exe', 'hushwisp-setup.exe'
$sizeLimit = 25MB
$setupLimit = 3MB # without a payload it has less than 1 MB
$utf8 = New-Object Text.UTF8Encoding $false
# cargo writes UTF-8. Windows PowerShell would otherwise read it with the OEM code page.
[Console]::OutputEncoding = $utf8
# CI asks cargo for colours. Their control codes would end up in the licence list.
$env:CARGO_TERM_COLOR = 'never'

$readme = @'
hushwisp VERSION - early test version
===================================

A lightweight desktop client for Steam on Windows. It can sign in, show your library, install,
update, verify and uninstall games, and open Steam's web pages. Writing to friends and showing
them your state are switched off until tests have proven them. So is everything about starting
games: hushwisp does not start any yet, also not through Steam, and it does not show achievements,
DLC or launch options. This is an early test version: use it only if you accept the risks below.

READ THIS FIRST
- Unofficial. Not affiliated with, endorsed by or supported by Valve. Steam is a trademark of Valve
  Corporation.
- It may conflict with the Steam Subscriber Agreement, which bars unauthorised software that controls
  Steam. Using it could cost you access to your account.
- Quit hushwisp before you play. Cloud saves have not been tested with it. While it runs, a game
  started from its own shortcut may find our core instead of the normal Steam program and fail to
  start.
- It contains no Valve files. It loads the ones in your own Steam install, unmodified.
- It does not bypass, patch or emulate DRM, VAC or any anti-cheat, and does not modify games.
- Uninstalling a game deletes its folder. Saves, mods and Workshop content in it can be lost.
- While it runs, it stops updates that Steam starts by itself. Steam makes them when you open it.

USE
- Installed by the setup: start hushwisp from the Start menu, and remove it in the Windows settings under
  "Installed apps". Steam and your games stay as they are.
- Unpacked from the zip: keep all files in the same folder and start hushwisp.exe. To remove it, sign
  out, quit, and delete this folder and the folder "hushwisp" in %LOCALAPPDATA%. Such a copy does not
  replace itself by a newer version.
- At the first start hushwisp explains the risk and asks a few things. Nothing of Steam is loaded before
  you have agreed.
- Quit from the icon near the clock. "hushwisp.exe --quit" does the same from a command line.

YOUR DATA
- The folder "hushwisp" in %LOCALAPPDATA% holds your sign-in (encrypted for your Windows user, never
  your password), your settings, cover pictures, and logs without names, ids or games. Signing out
  deletes the sign-in and the covers.
- If you choose it, hushwisp asks github.com once a day for a new version. GitHub then sees your IP
  address and the version you have. Without that choice it asks only when you click "Look now".NOUPDATES
- Everything else hushwisp asks only Valve: its sign-in service, after you ask for that, and its picture servers
  for the covers and the friends that you scroll past. The Steam core has its own connection to Steam.
- hushwisp shows nothing about you to your friends until you choose a state in the tab Friends.
- Steam's web pages open in a window of their own with "Microsoft Edge WebView2", a part of Windows.
  You sign in there separately. These pages can load parts from other companies, a purchase leads to
  the pages of payment providers, and Microsoft checks addresses for dangerous sites (SmartScreen).
  During a payment every https host is let through. Read the host in the top line of that window
  before you type anything.
  Cookies are deleted when you close that window, unless you choose to stay signed in there. Closing it
  does not end that sign-in at Valve before it expires.
- There is no telemetry and no server of ours.
- Signing out does not remove the device "hushwisp" from your account. Steam on this PC may use the
  same sign-in: if you remove the device in Steam Guard, Steam may ask you to sign in again.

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

# Microsoft's loader inside hushwisp-web.exe. The package that brings it along names only its own licence.
$loaderText = @'
Copyright (C) Microsoft Corporation. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

   * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
   * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.
   * The name of Microsoft Corporation, or the names of its contributors
may not be used to endorse or promote products derived from this
software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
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

# The library is linked statically and brings parts with their own notices. The toolchain has them all in
# one HTML page: a part about the library itself, then one entry per crate with its licence files.
# Returns the first part as text, and one object per crate.
function Read-RustNotices {
    Push-Location -LiteralPath $root # the pinned toolchain
    try {
        $sysroot = & rustc --print sysroot
        if ($LASTEXITCODE -ne 0) { throw "rustc failed with $LASTEXITCODE." }
    } finally { Pop-Location }
    $path = Join-Path $sysroot 'share/doc/rust/COPYRIGHT-library.html'
    if (-not (Test-Path -LiteralPath $path)) { throw 'The Rust toolchain has no COPYRIGHT-library.html.' }
    $plain = {
        param([string]$Html)
        $text = [Net.WebUtility]::HtmlDecode(($Html -replace '(?s)<!--.*?-->', '' -replace '</?[A-Za-z!][^>]*>', ''))
        (($text -split "`n" | ForEach-Object { $_.TrimEnd() }) -join "`n") -replace "`n{3,}", "`n`n"
    }
    $html = (Read-Text $path)
    $halves = $html -split '<h2 id="out-of-tree-dependencies">', 2
    $start = $halves[0].IndexOf('<h2 id="longer-version">')
    if ($halves.Count -ne 2 -or $start -lt 0) { throw 'COPYRIGHT-library.html has a new layout.' }
    $own = (((& $plain $halves[0].Substring($start)) -split "`n" | ForEach-Object { $_.Trim() }) -join "`n") -replace "`n{3,}", "`n`n"
    $crates = @(foreach ($entry in ($halves[1] -split '<h3>' | Select-Object -Skip 1)) {
            $name = [regex]::Match($entry, '^\W*([A-Za-z0-9_-]+-\d[^<]*)</h3>').Groups[1].Value
            $licence = [regex]::Match($entry, '<b>License:</b>([^<]*)</p>').Groups[1].Value
            $authors = [regex]::Match($entry, '<b>Authors:</b>([^<]*)</p>').Groups[1].Value
            $texts = @([regex]::Matches($entry, '(?s)<pre>(.*?)</pre>') | ForEach-Object { (& $plain $_.Groups[1].Value).Trim("`n") })
            if (-not $name -or -not $licence) { throw 'COPYRIGHT-library.html has a new layout.' }
            [pscustomobject]@{ Name = $name; Licence = (& $plain $licence).Trim(); Authors = (& $plain $authors).Trim(); Texts = $texts }
        })
    if ($crates.Count -eq 0 -or -not ($crates.Name -like 'rustc-demangle-*')) { throw 'COPYRIGHT-library.html lists too few crates.' }
    [pscustomobject]@{ Own = $own.Trim(); Crates = $crates }
}

# Panic locations and debug paths can hold the folder of the person who built the program.
function Assert-NoUserPath([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $latin1 = [Text.Encoding]::GetEncoding(28591)
    # Dropping the zeros turns UTF-16 into the same letters.
    foreach ($text in $latin1.GetString($bytes), $latin1.GetString($bytes).Replace("$([char]0)", '')) {
        if ($text -match '(?i)[a-z]:[\\/]+Users[\\/]+[^\\/]') {
            throw "$(Split-Path $Path -Leaf) holds a path below a user folder. Build it with the release profile of this repository."
        }
    }
}

function New-ThirdPartyText {
    $target = 'x86_64-pc-windows-msvc'
    # "normal" without proc macros is what ends up inside the programs.
    $tree = Invoke-Cargo @('tree', '--locked', '-p', 'hushwisp', '-p', 'hushwisp-ui', '-p', 'hushwisp-web', '-p', 'hushwisp-setup', '--target', $target,
        '-e', 'normal,no-proc-macro', '--prefix', 'none', '-f', '{p}|{l}')
    $lines = @($tree | ForEach-Object { $_ -replace ' \(\*\)$', '' } |
            Where-Object { $_ -and $_ -notmatch '^hushwisp[a-z-]* v[^ ]+ \(' } | Sort-Object -Unique)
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
            $text = "(No licence file in the package. This text was generated from its metadata.)`n`nMIT License`n`nCopyright (c) $holder`n`n$($mitText -replace "`r", '')"
        } else {
            $text = $donors[$row.Licence]
            if (-not $text) { throw "$($row.Key): no text for licence '$($row.Licence)'." }
        }
        $row.Used = @(& $addText $text)
    }
    if (-not ($lines -match '^webview2-com-sys ')) { throw 'webview2-com-sys is gone. Is the loader of WebView2 still inside?' }
    $loader = & $addText ($loaderText -replace "`r", '')
    $rust = Read-RustNotices
    $rustTexts = @((& $addText $rust.Own), (& $addText "MIT License`n`nCopyright (c) The Rust Project Contributors`n`n$($mitText -replace "`r", '')"))

    $out = New-Object Collections.Generic.List[string]
    $out.Add('Third-party software inside hushwisp.exe, hushwisp-ui.exe, hushwisp-web.exe and hushwisp-setup.exe')
    $out.Add('')
    $out.Add('Where a licence says "OR", any one of the choices applies. The numbers name the texts below.')
    $out.Add('')
    $out.Add("Rust standard library | MIT OR Apache-2.0, parts differ, see its first text | text $($rustTexts -join ', ')")
    $out.Add("Microsoft WebView2 loader, in hushwisp-web.exe | BSD-3-Clause | text $loader")
    foreach ($row in $rows) { $out.Add("$($row.Key) | $($row.Licence) | text $($row.Used -join ', ')") }
    $out.Add('')
    $out.Add('Packages that the Rust project lists for its standard library, with their authors. Not all of them')
    $out.Add('are inside these programs.')
    $out.Add('')
    foreach ($crate in $rust.Crates) {
        $used = @($crate.Texts | ForEach-Object { & $addText $_ })
        $out.Add("$($crate.Name) | $($crate.Licence) | $($crate.Authors) | text $(if ($used.Count -gt 0) { $used -join ', ' } else { 'none listed' })")
    }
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
    foreach ($source in $sources) {
        $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($source)
        $file = "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart).$($info.FilePrivatePart)"
        $product = "$($info.ProductMajorPart).$($info.ProductMinorPart).$($info.ProductBuildPart).$($info.ProductPrivatePart)"
        if ($file -ne "$version.0" -or $product -ne "$version.0") {
            throw "$(Split-Path $source -Leaf): version $file / $product, expected $version.0."
        }
        Assert-NoUserPath $source
    }
    if ((Get-Item -LiteralPath $sources[3]).Length -gt $setupLimit) {
        throw 'hushwisp-setup.exe has a payload already. Build it again without HUSHWISP_PAYLOAD.'
    }
    $keys = [IO.File]::ReadAllText((Join-Path $root 'crates\update\src\keys.rs'))
    if ($keys -notmatch '(?m)^const TRIED: bool = (true|false);') { throw 'keys.rs does not say whether updates are on.' }
    $noUpdates = if ($Matches[1] -eq 'false') { "`n  Updates are not switched on in this version yet: it never asks, and has no `"Look now`"." } else { '' }
    $licence = Join-Path $root 'LICENSE'
    $ownLicence = if (Test-Path -LiteralPath $licence -PathType Leaf) { Read-Text $licence }
    elseif ($Release) { throw 'There is no LICENSE. Without one nobody may pass hushwisp on, so there is no release.' }
    else { 'There is no licence yet. Nobody may pass this build on.' }

    $out = (New-Item -ItemType Directory -Force -Path $OutDir).FullName
    $stage = (New-Item -ItemType Directory -Path (Join-Path $out "stage-$([guid]::NewGuid().ToString('N'))")).FullName
    foreach ($source in $sources) { Copy-Item -LiteralPath $source -Destination $stage }
    $crlf = { param([string]$Text) $Text -replace "`r", '' -replace "`n", "`r`n" }
    [IO.File]::WriteAllText((Join-Path $stage 'README.txt'), (& $crlf ($readme.Replace('VERSION', $version).Replace('NOUPDATES', $noUpdates) + "`n")), $utf8)
    [IO.File]::WriteAllText((Join-Path $stage 'THIRD-PARTY.txt'), (& $crlf (New-ThirdPartyText)), $utf8)
    [IO.File]::WriteAllText((Join-Path $stage 'LICENSE.txt'), (& $crlf "$ownLicence`n"), $utf8)

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $path = Join-Path $out "hushwisp-$version-x64.zip"
    if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    $zip = $path
    [IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip, [IO.Compression.CompressionLevel]::Optimal, $false)

    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try { $names = @($archive.Entries | ForEach-Object { $_.FullName } | Sort-Object) } finally { $archive.Dispose() }
    $expected = @($programs + 'README.txt', 'THIRD-PARTY.txt', 'LICENSE.txt' | Sort-Object)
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
