<#
.SYNOPSIS
  Fails if something is in the repository that must never be there. Read-only.

.DESCRIPTION
  Checks every tracked file, and every new file that git does not ignore, for binaries, Valve files,
  account data, Steam's files about installed games, and labels that offer to start a game. Then
  checks dependency licences and the crate borders.
  Exit 0: clean. Exit 1: problems, one per line.
#>
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath (Split-Path $PSScriptRoot -Parent)
# cargo and git write UTF-8. Windows PowerShell would otherwise read it with the OEM code page.
[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
# CI asks cargo for colours. Their control codes would end up in the names we compare.
$env:CARGO_TERM_COLOR = 'never'
$problems = New-Object Collections.Generic.List[string]
$latin1 = [Text.Encoding]::GetEncoding(28591)
$target = 'x86_64-pc-windows-msvc'

function Invoke-Tool([string]$Tool, [string[]]$Arguments) {
    $out = & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Tool $($Arguments[0]) failed with $LASTEXITCODE." }
    $out
}

# ---- files ----

$allowedLicences = 'MIT', 'Apache-2.0', 'Apache-2.0 WITH LLVM-exception', 'BSD-2-Clause', 'BSD-3-Clause',
    'ISC', 'Zlib', 'BSL-1.0', '0BSD', 'CC0-1.0', 'Unlicense', 'Unicode-3.0',
    'LicenseRef-Slint-Royalty-free-2.0' # Extend only by review, never with GPL or AGPL.

$valve = Get-Content -LiteralPath 'docs/phase0/data/valve-files.json' -Raw -Encoding UTF8 | ConvertFrom-Json
$valveNames = @($valve.files | ForEach-Object { ($_.file -split '[\\/]')[-1] })
$listed = (Invoke-Tool 'git' @('ls-files', '-z', '--cached', '--others', '--exclude-standard')) -join ''
$files = @($listed.Split([char]0) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Sort-Object -Unique)
if ($files.Count -eq 0) { throw 'git listed no files.' }

# What hushwisp keeps on the PC of its user, and what the window may never offer.
$privateNames = 'session.bin', 'session.tmp', 'risk.bin', 'settings.bin', 'settings.tmp', 'update.bin', 'update.state', 'play.bin', 'play.tmp', 'play.bad'
$browserFolder = '(?i)(^|/)EBWebView(/|$)' # cookies and pages of a web view
$labelPattern = '(?i)"\s*(Play|Launch|Start game|Join game|Invite)\s*"'
# They tell which games somebody has. The made-up ones for the tests of the core may stay, and the
# four manifests of our own programs only share the ending.
$gameFiles = '^(appmanifest_.*\.acf|.*\.manifest|libraryfolders\.vdf)$'
$madeUp = '^crates/core/tests/data/|^crates/(host|ui|web|setup)/app\.manifest$'
# "Script" means anything that runs during a build or by hand.
$scriptPattern = '\.(ya?ml|ps1|psm1|sh|py|bat|cmd)$|(^|/)build\.rs$'
$steamHost = '(?i)\b(steam(powered|community|content|static|usercontent|games|cdn[a-z0-9-]*)|valvesoftware)\.(com|net|org|akamaihd|cloudflare)'
# Only these make an address of Steam. Everything else asks them for a page or a site. The test
# programs of Phase 0 are not part of the product.
$mayNameHosts = '^crates/(net|web)/src/|^spike/'
# Names that end up on the PCs of users have one place in the code: brand.rs. The product name alone
# stands in many texts and folders, so only what is unmistakable is looked for.
$brand = 'crates/ipc/src/brand.rs', 'crates/net/src/updates.rs' # the second one in a test of addresses
# Only Start in Steam makes such a link, and only from a number.
$mayLink = '^crates/(host/(src/hand_over|tests/play)|web/src/rules)\.rs$'
$brandNames = 'https://github\.com/|Coleismole\.Hushwisp'
foreach ($file in $files) {
    $name = ($file -split '/')[-1]
    if ($name -match '\.(dll|exe|dmp)$') { $problems.Add("${file}: binary file type") }
    if ($valveNames -contains $name) { $problems.Add("${file}: name of a Valve file") }
    if ($name -match $gameFiles -and $file -notmatch $madeUp) { $problems.Add("${file}: Steam's file about games of a user") }
    if ($name -like '*release*key*') { $problems.Add("${file}: name of a release key") }
    if ($privateNames -contains $name) { $problems.Add("${file}: sign-in data or settings of a user") }
    if ($file -match $browserFolder) { $problems.Add("${file}: folder of a web view") }
    $bytes = [IO.File]::ReadAllBytes((Join-Path $PWD.ProviderPath $file))
    if ($bytes.Length -ge 2 -and $bytes[0] -eq 0x4D -and $bytes[1] -eq 0x5A) { $problems.Add("${file}: Windows program") }
    # Latin-1 keeps every byte, so this also finds text inside binary files. UTF-16 loses its zeros.
    $text = $latin1.GetString($bytes)
    if ($text.StartsWith("$([char]0xFF)$([char]0xFE)") -or $text.StartsWith("$([char]0xFE)$([char]0xFF)")) {
        $text = $text.Replace("$([char]0)", '')
    }
    foreach ($match in [regex]::Matches($text, '7656119([0-9]{10})')) {
        # The all-zero one is a made-up test value.
        if ($match.Groups[1].Value -ne '0000000000') { $problems.Add("${file}: SteamID") }
    }
    if ($text -cmatch 'ey[AJ][A-Za-z0-9_-]{17,}') { $problems.Add("${file}: looks like a sign-in token") }
    if ($text -match 'BEGIN [A-Z ]*PRIVATE KEY-----') { $problems.Add("${file}: private key") }
    if ($file -match '\.slint$|(^|/)text\.rs$' -and $text -match $labelPattern) { $problems.Add("${file}: a label that offers $($Matches[0])") }
    if ($file -match $scriptPattern -and $text -match $steamHost) { $problems.Add("${file}: names a Steam host") }
    if ($file -match '\.(rs|slint)$' -and $brand -notcontains $file -and $text -match $brandNames) { $problems.Add("${file}: names $($Matches[0]), which belongs in brand.rs") }
    if ($file -match '\.(rs|slint)$' -and $file -notmatch $mayLink -and $text -match 'rungameid') { $problems.Add("${file}: a link that starts a game") }
    if ($file -match '^crates/setup/' -and $text -match '(?i)Software\\{1,2}Valve') { $problems.Add("${file}: names a registry key of Steam") }
    if ($file -match '\.rs$' -and $file -notmatch $mayNameHosts -and $text -match $steamHost) { $problems.Add("${file}: names a Steam host") }
}

# ---- licences ----

# Small SPDX reader: or := and ("OR" and)*, and := one ("AND" one)*, one := "(" or ")" | id.
function Test-Licence([string]$Expression) {
    # Old manifests write "MIT/Apache-2.0" for OR.
    $clean = $Expression -replace '/', ' OR ' -replace '\s+WITH\s+', '+WITH+'
    $state = @{ Tokens = @([regex]::Matches($clean, '[()]|[^\s()]+') | ForEach-Object { $_.Value }); At = 0 }
    $result = Read-Or $state
    if ($state.At -ne $state.Tokens.Count) { return $false }
    $result
}
function Read-Or($State) {
    $result = Read-And $State
    while ($State.At -lt $State.Tokens.Count -and $State.Tokens[$State.At] -eq 'OR') {
        $State.At++
        $right = Read-And $State
        $result = $result -or $right
    }
    $result
}
function Read-And($State) {
    $result = Read-One $State
    while ($State.At -lt $State.Tokens.Count -and $State.Tokens[$State.At] -eq 'AND') {
        $State.At++
        $right = Read-One $State
        $result = $result -and $right
    }
    $result
}
function Read-One($State) {
    if ($State.At -ge $State.Tokens.Count) { return $false }
    $token = $State.Tokens[$State.At]
    $State.At++
    if ($token -ne '(') { return $allowedLicences -ccontains ($token -replace '\+WITH\+', ' WITH ') }
    $result = Read-Or $State
    if ($State.At -ge $State.Tokens.Count -or $State.Tokens[$State.At] -ne ')') { return $false }
    $State.At++
    $result
}

# The reader decides what may be shipped, so it is checked on every run.
$samples = @{
    'MIT' = $true; 'GPL-3.0-only' = $false; '' = $false; 'MIT/Apache-2.0' = $true; 'MIT AND GPL-2.0' = $false
    'GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0' = $true; '(MIT OR GPL-2.0) AND Unicode-3.0' = $true
    'Apache-2.0 WITH LLVM-exception' = $true; 'GPL-2.0 WITH LLVM-exception' = $false; '(MIT' = $false
    'MIT OR AGPL-3.0 AND GPL-2.0' = $true; 'MIT ISC' = $false
}
foreach ($sample in $samples.Keys) {
    if ((Test-Licence $sample) -ne $samples[$sample]) { throw "licence reader is wrong for '$sample'" }
}

$format = '{p}|{l}'
$all = Invoke-Tool 'cargo' @('tree', '--locked', '--workspace', '--target', $target, '-e', 'normal,build,dev', '--prefix', 'none', '-f', $format)
$packages = @($all | ForEach-Object { $_ -replace ' \(\*\)$', '' } | Where-Object { $_ } | Sort-Object -Unique)
if ($packages.Count -lt 10) { throw 'cargo listed too few packages.' }
foreach ($line in $packages) {
    $package, $licence = $line -split '\|', 2
    # Our own crates show their folder. They have no licence until the owner picks one.
    if ($package -match '^hushwisp[a-z-]* v[^ ]+ \(') { continue }
    if (-not (Test-Licence $licence)) { $problems.Add("dependency ${package}: licence '$licence' is not allowed") }
}

# ---- crate borders ----

# The window and the web view never touch the core, the sign-in or the check of updates, the core
# never touches the network, the host draws nothing, only the web view has a browser, and the setup
# knows nothing but names. With all features, so that the builds for attended tests keep to it as well.
$borders = @(
    @('hushwisp-ui', '^(hushwisp-(core|auth|update)|webview2-com[a-z-]*) '),
    @('hushwisp-core', '^(hushwisp-(net|auth)|webview2-com[a-z-]*) '),
    @('hushwisp', '^((i-)?slint|webview2-com)[a-z-]* '),
    @('hushwisp-web', '^(hushwisp-(core|auth|update) |(i-)?slint[a-z-]* )'),
    @('hushwisp-setup', '^(hushwisp-(core|auth|net|update)|(i-)?slint[a-z-]*|webview2-com[a-z-]*) ')
)
foreach ($border in $borders) {
    $tree = Invoke-Tool 'cargo' @('tree', '--locked', '-p', $border[0], '--all-features', '--target', $target, '-e', 'normal,build', '--prefix', 'none')
    if ($tree[0] -notmatch "^$($border[0]) ") { throw "cargo listed no tree for $($border[0])." }
    $bad = @($tree | Where-Object { $_ -match $border[1] })
    if ($bad.Count -gt 0) { $problems.Add("$($border[0]) must not depend on $(($bad[0] -split ' ')[0])") }
}

if ($problems.Count -gt 0) {
    $problems | Sort-Object -Unique | ForEach-Object { Write-Output "FAIL $_" }
    exit 1
}
Write-Output "clean: $($files.Count) files, $($packages.Count) packages"
exit 0
