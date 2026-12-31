<#
.SYNOPSIS
  Runs tools/release-sign.ps1 with stand-ins for git and gh, so without a tag and without GitHub.
#>
param(
    [string]$Script, [string]$Folder, [string]$Key,
    [string]$Commit, [string]$Main, [string]$Reserve,
    # A file that GitHub knows no proof for.
    [string]$Unproven = 'none',
    # Tries to change update.txt after it was checked.
    [switch]$Swap
)

function git {
    $global:LASTEXITCODE = 0
    if ($args -contains 'rev-parse') { $Commit }
    if ($args -contains 'show') {
        "/// const MAIN: PublicKey = PublicKey::from_ssh(`"$Reserve`").expect(`"an example`");"
        'const MAIN: PublicKey ='
        "    PublicKey::from_ssh(`"$Main`").expect(`"the main key`");"
        "const RESERVE: PublicKey = PublicKey::from_ssh(`"$Reserve`").expect(`"the reserve key`");"
        'pub const KEYS: &[PublicKey] = &[MAIN, RESERVE];'
    }
}

function gh {
    $global:LASTEXITCODE = 0
    if ($args -notcontains 'attestation') { return }
    if ($Swap) {
        $path = Join-Path $Folder 'update.txt'
        $changed = [IO.File]::ReadAllText($path) -replace 'sha256 .*', "sha256 $('e' * 64)"
        try { [IO.File]::WriteAllText($path, $changed); Write-Host 'CHANGED' } catch { Write-Host 'LOCKED' }
    }
    if ((Split-Path $args[2] -Leaf) -eq $Unproven) { $global:LASTEXITCODE = 1 }
}

& $Script -Folder $Folder -Key $Key
exit $LASTEXITCODE
