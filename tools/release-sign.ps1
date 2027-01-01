<#
.SYNOPSIS
  For the owner only: checks the files of a draft release and signs update.txt.

.DESCRIPTION
  Run it in your own terminal, never through an agent, and only for a release that you started
  yourself. -Folder holds all files of the draft and nothing else. -Key is the secret key on your
  stick; ssh-keygen asks for its passphrase, this script never sees it.
  It compares the files with update.txt, and update.txt with your own clone: the one this script is
  in, with an up-to-date main and the tag. GitHub's tool gh must confirm that the files were built by
  release.yml from this commit. Without that nothing is signed.
  Writes update.txt.sig. Any problem exits 1 and leaves no signature.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Folder,
    [Parameter(Mandatory = $true)][string]$Key
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$repo = 'Coleismole/hushwisp'
$namespace = 'hushwisp-update'
$latin1 = [Text.Encoding]::GetEncoding(28591)
$signature = $null
$lock = $null
$temporary = @()

function Invoke-Tool([string]$Tool, [string[]]$Arguments, [string]$Problem) {
    $out = & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw $Problem }
    $out
}

try {
    # ---- the files ----
    $dir = (Resolve-Path -LiteralPath $Folder).ProviderPath
    $textPath = Join-Path $dir 'update.txt'
    if (-not (Test-Path -LiteralPath $textPath -PathType Leaf)) { throw 'update.txt is missing.' }
    # Open until the end, so that nobody can change or replace the text after it was checked.
    $lock = [IO.File]::Open($textPath, 'Open', 'Read', 'Read')
    $bytes = (New-Object IO.BinaryReader $lock).ReadBytes([int]$lock.Length)
    # Latin-1 keeps every byte, so nothing but plain ASCII fits the pattern.
    $text = $latin1.GetString($bytes)
    $number = '(?:0|[1-9][0-9]{0,4})'
    $form = "\Ahushwisp-update 1\nversion ($number\.$number\.$number)\ndate ([0-9]{4}-(?:0[1-9]|1[0-2])-(?:0[1-9]|[12][0-9]|3[01]))\n" +
        'commit ([0-9a-f]{40})\nfile (\S+)\nsize ([1-9][0-9]{0,7})\nsha256 ([0-9a-f]{64})\nend\n\z'
    if ($text -cnotmatch $form) { throw 'update.txt does not have the right form.' }
    $version, $date, $commit, $setup, $size, $sha256 = $Matches[1..6]
    $tag = "v$version"
    if ($setup -cne "hushwisp-$version-setup.exe") { throw 'update.txt names a wrong file.' }
    if (@($version -split '\.' | Where-Object { [int]$_ -gt 65535 }).Count -gt 0) { throw 'A number of the version is above 65535.' }
    if ([long]$size -gt 25MB) { throw 'The setup is too large.' }

    $zip = "hushwisp-$version-x64.zip"
    $expected = @($setup, $zip, 'SHA256SUMS', 'update.txt' | Sort-Object)
    $found = @(Get-ChildItem -LiteralPath $dir -Force | ForEach-Object { $_.Name } | Sort-Object)
    if (($found -join '|') -cne ($expected -join '|')) { throw "The folder must hold exactly these files: $($expected -join ', ')" }
    if ((Get-Item -LiteralPath (Join-Path $dir $setup)).Length -ne [long]$size) { throw 'The setup has another size than update.txt says.' }
    $sums = foreach ($name in $setup, $zip, 'update.txt') {
        $hash = (Get-FileHash -LiteralPath (Join-Path $dir $name) -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($name -eq $setup -and $hash -cne $sha256) { throw 'The setup has another hash than update.txt says.' }
        "$hash  $name`n"
    }
    if ($latin1.GetString([IO.File]::ReadAllBytes((Join-Path $dir 'SHA256SUMS'))) -cne (-join $sums)) { throw 'SHA256SUMS does not fit the files.' }

    # ---- the key ----
    $keyPath = (Resolve-Path -LiteralPath $Key).ProviderPath
    if (-not (Test-Path -LiteralPath $keyPath -PathType Leaf)) { throw 'The key is not a file.' }
    for ($at = Split-Path $keyPath -Parent; $at; $at = Split-Path $at -Parent) {
        if (Test-Path -LiteralPath (Join-Path $at '.git')) {
            throw 'The key lies inside a git repository. Take it out, and think about whether it is still secret.'
        }
    }

    # ---- the commit, in the owner's own clone ----
    $tagged = Invoke-Tool 'git' @('-C', $root, 'rev-parse', '--verify', '--quiet', "refs/tags/$tag^{commit}") "Your clone has no tag $tag."
    if ($tagged -cne $commit) { throw "update.txt was made from another commit than $tag in your clone." }
    [void](Invoke-Tool 'git' @('-C', $root, 'merge-base', '--is-ancestor', $commit, 'refs/heads/main') "$tag is not on main in your clone. Is main up to date?")
    # Only the main key. After a change of keys the older copies know it as their reserve key, but not
    # the new reserve key: signed with that one, they would refuse the version for good.
    $source = Invoke-Tool 'git' @('-C', $root, 'show', "${commit}:crates/update/src/keys.rs") 'The commit has no keys.rs.'
    $code = @($source | Where-Object { $_ -notmatch '^\s*//' }) -join "`n"
    $main = [regex]::Matches($code, '\bconst MAIN\b[^;]*from_ssh\(\s*"([A-Za-z0-9+/=]+)"')
    if ($main.Count -ne 1) { throw 'This version has no main key built in.' }

    # ---- what GitHub says ----
    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) { throw 'The tool gh is missing. Without it nothing shows where the files come from.' }
    $releases = Invoke-Tool 'gh' @('release', 'list', '--repo', $repo, '--exclude-drafts', '--limit', '1000', '--json', 'tagName', '--jq', '.[].tagName') 'gh could not list the releases.'
    $last = @($releases | Where-Object { $_ -cmatch '^v[0-9]+\.[0-9]+\.[0-9]+$' } | ForEach-Object { [version]$_.Substring(1) } | Sort-Object)[-1]
    if ($last -and [version]$version -le $last) { throw "Version $version is not above $last, which is already published." }
    foreach ($name in $setup, $zip, 'update.txt') {
        [void](Invoke-Tool 'gh' @('attestation', 'verify', (Join-Path $dir $name), '--repo', $repo,
                '--signer-workflow', "$repo/.github/workflows/release.yml", '--source-ref', "refs/tags/$tag",
                '--source-digest', $commit, '--deny-self-hosted-runners') "gh found no proof that $name was built from $commit.")
    }

    # ---- sign ----
    Write-Host ''
    Write-Host "Version  $version, the last one was $(if ($last) { $last } else { 'none' })"
    Write-Host "Date     $date"
    Write-Host "Commit   $commit"
    Write-Host "SHA-256  $sha256"
    Write-Host ''
    Write-Host 'With your signature this file can reach every PC with hushwisp. Press Ctrl+C if you did not start this release.'
    $sshKeygen = Join-Path $env:SystemRoot 'System32\OpenSSH\ssh-keygen.exe'
    $signature = "$textPath.sig"
    & $sshKeygen -Y sign -n $namespace -f $keyPath $textPath
    if ($LASTEXITCODE -ne 0) { throw 'ssh-keygen did not sign.' }

    # ---- and look at the result, with the bytes that were checked above ----
    $temporary = [IO.Path]::GetTempFileName(), [IO.Path]::GetTempFileName()
    [IO.File]::WriteAllText($temporary[0], "hushwisp namespaces=`"$namespace`" ecdsa-sha2-nistp256 $($main[0].Groups[1].Value)`n", $latin1)
    [IO.File]::WriteAllBytes($temporary[1], $bytes)
    # Start-Process, because a pipe of PowerShell would change the line ends of the text.
    $arguments = "-Y verify -f `"$($temporary[0])`" -I hushwisp -n $namespace -s `"$signature`""
    $check = Start-Process -FilePath $sshKeygen -ArgumentList $arguments -RedirectStandardInput $temporary[1] -NoNewWindow -Wait -PassThru
    if ($check.ExitCode -ne 0) { throw 'The signature is not one of the MAIN key of this version. Was it the right key file? Copies from before a change of keys would refuse any other key for good.' }
    $signature = $null
    Write-Output "SIGNED $version. Upload update.txt.sig to the draft."
    $code = 0
} catch {
    if ($signature -and (Test-Path -LiteralPath $signature)) { Remove-Item -LiteralPath $signature }
    Write-Output "NOT SIGNED: $($_.Exception.Message)"
    $code = 1
} finally {
    if ($lock) { $lock.Dispose() }
    foreach ($file in $temporary) { Remove-Item -LiteralPath $file }
}
exit $code
