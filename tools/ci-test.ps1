<#
.SYNOPSIS
  Runs cargo test for CI and shows what failed.

.DESCRIPTION
  Some tests of the host and of the setup wait for other processes, and GitHub's machines can be very
  slow for a moment. So a test program that fails is run once more, alone. If it fails again, the step
  fails. If not, a warning names it. Job logs need a GitHub account, annotations do not: both stand there.
  -Options is passed to cargo test, as one text.
#>
[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$Options, [string]$Features = '')

function Invoke-Test([string]$What) {
    # Alone, the core does not know the features of the host by their name.
    $own = if ($What -match '^-p hushwisp-core\b' -and $What -notmatch '-p hushwisp(\s|$)') { $Features -replace 'hushwisp/', 'hushwisp-core/' } else { $Features }
    cmd /c "cargo test --locked --no-fail-fast $What $own 2>&1" | Tee-Object -Variable lines | Out-Host
    [pscustomobject]@{ Code = $LASTEXITCODE; Lines = $lines }
}
function Get-Reasons($Lines) {
    $found = @($Lines | Select-String -CaseSensitive -Pattern '^test .*FAILED|panicked at|error: test failed' -Context 0, 120 |
            ForEach-Object { $_.Line; $_.Context.PostContext } | Where-Object { $_ -notmatch '\.\.\. ok' } | Select-Object -Unique)
    ($found | Select-Object -First 300) -join '%0A'
}

$first = Invoke-Test $Options
if ($first.Code -eq 0) { exit 0 }
$again = @($first.Lines | Select-String -Pattern 'to rerun pass `([^`]+)`' | ForEach-Object { $_.Matches[0].Groups[1].Value } | Select-Object -Unique)
# It did not compile, or so much failed that this is no matter of time.
if ($again.Count -eq 0 -or $again.Count -gt 3) {
    Write-Output "::error title=Failed tests::$(Get-Reasons $first.Lines)"
    exit 1
}
$bad = $false
foreach ($program in $again) {
    $second = Invoke-Test $program
    if ($second.Code -eq 0) { continue }
    $bad = $true
    Write-Output "::error title=Failed twice::$program%0A$(Get-Reasons $second.Lines)%0A--- the first time%0A$(Get-Reasons $first.Lines)"
}
if ($bad) { exit 1 }
Write-Output "::warning title=Passed only when run again::$($again -join '%0A')%0A$(Get-Reasons $first.Lines)"
exit 0
