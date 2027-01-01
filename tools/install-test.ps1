<#
.SYNOPSIS
  Installs, updates and uninstalls hushwisp for real, and checks that nothing of it is left. Only for
  the throwaway machines of GitHub.

.DESCRIPTION
  -Folder holds hushwisp-<version>-setup.exe as it would be published. Ends at once with 2 if this is not
  a machine of GitHub, or if it has Steam or hushwisp. Needs cargo: it builds two more setups from the
  same programs, one with a lower version and one with a higher version that does not start.
  These machines run everything with admin rights, and then the setup starts no hushwisp. So most steps
  run through a small program that gives the rights up, with the same code as the setup.
  Exit 0: all good. Exit 1: problems, one per line.
#>
[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$Folder)
$ErrorActionPreference = 'Stop'

# First of all, because everything below changes the real places of the user.
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    Write-Output 'This runs only on a throwaway machine of GitHub.'
    exit 2
}
$local = [Environment]::GetFolderPath('LocalApplicationData')
$programs = Join-Path $local 'Programs\hushwisp'
$data = Join-Path $local 'hushwisp'
$link = Join-Path ([Environment]::GetFolderPath('Programs')) 'hushwisp.lnk'
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\hushwisp'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
foreach ($place in $programs, $data, $link, $entry, 'HKCU:\Software\Valve', 'HKLM:\SOFTWARE\Valve', 'HKLM:\SOFTWARE\WOW6432Node\Valve') {
    if (Test-Path -LiteralPath $place) { Write-Output "This machine is not clean: $place"; exit 2 }
}

$root = Split-Path $PSScriptRoot -Parent
$work = Join-Path $env:RUNNER_TEMP 'install-test'
$problems = New-Object Collections.Generic.List[string]
$names = 'LICENSE.txt', 'README.txt', 'THIRD-PARTY.txt', 'hushwisp-setup.exe', 'hushwisp-ui.exe', 'hushwisp-web.exe', 'hushwisp.exe'
$appId = 'Coleismole.Hushwisp'

function Assert([bool]$Good, [string]$What) {
    Write-Output "$(if ($Good) { 'ok  ' } else { 'FAIL' }) $What"
    if (-not $Good) { $problems.Add($What) }
}

# Runs a program and returns its exit code. Never waits for ever.
function Invoke-Program([string]$Path, [string[]]$Arguments) {
    $options = @{ FilePath = $Path; PassThru = $true }
    if ($Arguments) { $options.ArgumentList = $Arguments }
    $process = Start-Process @options
    [void]$process.Handle # otherwise there is no exit code later
    if (-not $process.WaitForExit(300000)) { $process.Kill(); throw "$(Split-Path $Path -Leaf) did not end." }
    $process.ExitCode
}
function Invoke-Lowered([string]$Path, [string[]]$Arguments) { Invoke-Program $lowered (@($Path) + $Arguments) }

function Get-Hosts { @(Get-CimInstance Win32_Process -Filter "Name='hushwisp.exe'" | Where-Object { $_.ExecutablePath -eq "$programs\hushwisp.exe" }) }

# A tray icon has no name that a script could ask for. So: it runs, and still does a few seconds later.
function Wait-Host {
    for ($i = 0; $i -lt 60 -and (Get-Hosts).Count -eq 0; $i++) { Start-Sleep -Milliseconds 500 }
    Start-Sleep -Seconds 3
    Get-Hosts
}

function Start-Host {
    # It passes the exit code on, so it would wait for the end of hushwisp.
    Start-Process -FilePath $lowered -ArgumentList "$programs\hushwisp.exe", '--tray'
    $hosts = @(Wait-Host)
    Assert ($hosts.Count -eq 1) 'hushwisp runs in the tray'
}

# Changes the version of a program in its resources. The marker is that of VS_FIXEDFILEINFO.
function Set-FileVersion([string]$Path, [version]$Version) {
    $latin1 = [Text.Encoding]::GetEncoding(28591)
    $bytes = [IO.File]::ReadAllBytes($Path)
    $marker = $latin1.GetString([byte[]](0xBD, 0x04, 0xEF, 0xFE, 0, 0, 1, 0))
    $text = $latin1.GetString($bytes)
    $at = $text.IndexOf($marker, [StringComparison]::Ordinal)
    if ($at -lt 0 -or $text.IndexOf($marker, $at + 1, [StringComparison]::Ordinal) -ge 0) { throw "$Path does not have exactly one version." }
    foreach ($start in ($at + 8), ($at + 16)) {
        [BitConverter]::GetBytes([uint16]$Version.Minor).CopyTo($bytes, $start)
        [BitConverter]::GetBytes([uint16]$Version.Major).CopyTo($bytes, $start + 2)
        [BitConverter]::GetBytes([uint16]0).CopyTo($bytes, $start + 4)
        [BitConverter]::GetBytes([uint16]$Version.Build).CopyTo($bytes, $start + 6)
    }
    [IO.File]::WriteAllBytes($Path, $bytes)
}

# Builds a setup of another version from a folder with its programs, in a copy of the source.
function New-Setup([string]$Source, [string]$Payload, [version]$Version) {
    $manifest = Join-Path $Source 'Cargo.toml'
    $old = [IO.File]::ReadAllText($manifest)
    $new = [regex]::Replace($old, '(?ms)(^\[workspace\.package\][^\[]*?^version\s*=\s*)"[^"]+"', "`${1}`"$Version`"")
    if ($new -ceq $old) { throw 'No workspace version in Cargo.toml.' }
    [IO.File]::WriteAllText($manifest, $new)
    $env:HUSHWISP_PAYLOAD = $Payload
    $env:CARGO_TARGET_DIR = Join-Path $work 'target'
    Push-Location -LiteralPath $Source
    try {
        # Not --locked: the versions of our own crates in Cargo.lock change with it.
        & cargo build --release -p hushwisp-setup | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with $LASTEXITCODE." }
    } finally {
        Pop-Location
        Remove-Item Env:HUSHWISP_PAYLOAD, Env:CARGO_TARGET_DIR
    }
    $setup = Join-Path $work "hushwisp-$Version-setup.exe"
    Copy-Item -LiteralPath (Join-Path $work 'target\release\hushwisp-setup.exe') -Destination $setup
    $setup
}

# ---- what is on the machine ----

# Places in which Windows itself notes every program that was started or uninstalled.
$notes = 'AppCompatFlags|MuiCache|UserAssist|FeatureUsage|\\Explorer\\|\\Search\\|\\Notifications\\|CloudStore'
function Get-Registry {
    $all = @{}
    $keys = @(Get-Item -LiteralPath 'HKCU:\Software') + @(Get-ChildItem -LiteralPath 'HKCU:\Software' -Recurse -ErrorAction SilentlyContinue)
    foreach ($key in $keys) {
        $all[$key.Name] = ''
        foreach ($name in $key.GetValueNames()) { $all["$($key.Name) : $name"] = "$($key.GetValue($name, $null, 'DoNotExpandEnvironmentNames'))" }
    }
    $all
}
function Get-Files {
    $all = @{}
    # Everything in the folders that programs use, but only the first level of the big ones.
    $profileFolder = [Environment]::GetFolderPath('UserProfile')
    $flat = $profileFolder, $local, (Join-Path $local 'Programs'), [Environment]::GetFolderPath('ApplicationData'), [IO.Path]::GetTempPath()
    $deep = [Environment]::GetFolderPath('StartMenu'), [Environment]::GetFolderPath('DesktopDirectory'), [Environment]::GetFolderPath('CommonStartMenu')
    foreach ($item in @($flat | ForEach-Object { Get-ChildItem -LiteralPath $_ -Force -ErrorAction SilentlyContinue }) +
        @($deep | ForEach-Object { Get-ChildItem -LiteralPath $_ -Force -Recurse -ErrorAction SilentlyContinue })) { $all[$item.FullName] = '' }
    $all
}
function Get-Machine {
    @{
        Registry = Get-Registry
        Files    = Get-Files
        Services = @(Get-Service | ForEach-Object { $_.Name })
        Tasks    = @(Get-ScheduledTask | ForEach-Object { "$($_.TaskPath)$($_.TaskName)" })
    }
}

# Our own traces fail the test, and so does any change in the places that a setup uses. What else
# changed is only shown, as Windows is never quite still.
function Compare-Machine($Before, $After, [string]$When) {
    $strict = '\\CurrentVersion\\(Run|RunOnce|Uninstall)(\\| |$)|^HKEY_CURRENT_USER\\Software\\[^\\]+$|^HKEY_CURRENT_USER\\Software\\Classes\\[^\\]+$'
    $ours = '(?i)hushwisp|coleismole'
    $changes = @(foreach ($kind in 'Registry', 'Files') {
            foreach ($name in @($Before[$kind].Keys) + @($After[$kind].Keys) | Sort-Object -Unique) {
                $was = $Before[$kind][$name]
                $is = $After[$kind][$name]
                if ($was -ceq $is) { continue }
                [pscustomobject]@{ Kind = $kind; Name = $name; Text = "$name $is" }
            }
        })
    $bad = @(foreach ($change in $changes) {
            if ($change.Kind -eq 'Registry') {
                if ($change.Name -match $notes) { continue }
                # Keys of Windows itself, which a fresh machine does not have yet. They stay, empty.
                if ($change.Name -match '\\CurrentVersion\\(Run|Uninstall)$') { continue }
                if ($change.Text -match $ours -or $change.Name -match $strict) { $change.Name }
            } elseif ($change.Name -match '\\Temp\\') {
                # The setup that moved itself may stay.
                if ($change.Name -match $ours -and $change.Name -notmatch '\\hushwisp-setup-\d+\.old$') { $change.Name }
            } elseif ($change.Name -ne "$local\Programs") { $change.Name } # a folder of Windows, which may be new
        })
    foreach ($kind in 'Services', 'Tasks') {
        $bad += @(Compare-Object @($Before[$kind]) @($After[$kind]) | ForEach-Object { $_.InputObject } | Where-Object { $_ -match $ours })
    }
    $changes | Where-Object { $bad -notcontains $_.Name } | Select-Object -First 40 | ForEach-Object { Write-Output "     changed, not ours: $($_.Name)" }
    $bad | ForEach-Object { Write-Output "     left or changed: $_" }
    Assert ($bad.Count -eq 0) "$When, nothing of ours is left and nothing else has changed"
}

function Assert-Installed([version]$Version) {
    $found = @(Get-ChildItem -LiteralPath $programs -Force -ErrorAction SilentlyContinue | ForEach-Object { $_.Name } | Sort-Object)
    Assert (($found -join '|') -eq (($names | Sort-Object) -join '|')) "exactly the seven files: $($found -join ', ')"
    $values = Get-ItemProperty -LiteralPath $entry -ErrorAction SilentlyContinue
    Assert ($values.DisplayVersion -eq "$Version" -and $values.InstallLocation -eq $programs) "the entry in Installed apps names $Version"
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo("$programs\hushwisp.exe")
    Assert ("$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart)" -eq "$Version") "hushwisp.exe is $Version"
    Assert (Test-Path -LiteralPath $link) 'there is a Start menu entry'
    $item = (New-Object -ComObject Shell.Application).Namespace((Split-Path $link)).ParseName((Split-Path $link -Leaf))
    Assert ($item -and $item.ExtendedProperty('System.AppUserModel.ID') -eq $appId) 'with the app id'
    Assert ($item -and $item.GetLink.Path -eq "$programs\hushwisp.exe") 'that leads to hushwisp.exe'
    Assert ($null -eq (Get-ItemProperty -LiteralPath $run -ErrorAction SilentlyContinue).hushwisp) 'it does not start with Windows'
}

try {
    [void](New-Item -ItemType Directory -Path $work)
    $setups = @(Get-ChildItem -LiteralPath $Folder -Filter 'hushwisp-*-setup.exe')
    if ($setups.Count -ne 1 -or $setups[0].Name -notmatch '^hushwisp-(\d+\.\d+\.\d+)-setup\.exe$') { throw "expected one setup in $Folder" }
    $setup = $setups[0].FullName
    $version = [version]$Matches[1]

    # Before the notes, so that nothing of the building counts as a change.
    Push-Location -LiteralPath $root
    try {
        & cargo build --release --locked -p hushwisp-setup --example lowered | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with $LASTEXITCODE." }
        $source = Join-Path $work 'source'
        [void](New-Item -ItemType Directory -Path $source)
        & git archive --format=tar -o "$work\source.tar" HEAD
        if ($LASTEXITCODE -ne 0) { throw 'git archive failed.' }
        & "$env:SystemRoot\System32\tar.exe" -xf "$work\source.tar" -C $source
        if ($LASTEXITCODE -ne 0) { throw 'tar failed.' }
    } finally { Pop-Location }
    $lowered = Join-Path $root 'target\release\examples\lowered.exe'

    $before = Get-Machine

    Write-Output '--- as an administrator'
    $start = Get-Date
    Assert ((Invoke-Program $setup '--quiet') -eq 0) 'installs'
    Write-Output "     $([int]((Get-Date) - $start).TotalMilliseconds) ms"
    Assert-Installed $version
    Assert ((Get-Hosts).Count -eq 0) 'nothing was started'
    $good = Join-Path $work 'good'
    Copy-Item -LiteralPath $programs -Destination $good -Recurse
    Assert ((Invoke-Program "$programs\hushwisp-setup.exe" '--uninstall', '--quiet', '--delete-data') -eq 0) 'uninstalls'
    Compare-Machine $before (Get-Machine) 'after the first round'

    # The same programs, called older. And a newer one that only looks healthy.
    $low = [version]'0.0.1'
    $lower = Join-Path $work 'lower'
    Copy-Item -LiteralPath $good -Destination $lower -Recurse
    Set-FileVersion "$lower\hushwisp.exe" $low
    $lowSetup = New-Setup $source $lower $low
    $high = [version]"$($version.Major + 1).0.0"
    $broken = Join-Path $work 'broken'
    Copy-Item -LiteralPath $good -Destination $broken -Recurse
    $code = 'fn main() { std::process::exit(if std::env::args().any(|a| a == "--version") { 0 } else { 5 }) }'
    [IO.File]::WriteAllText("$work\broken.rs", $code)
    Push-Location -LiteralPath $root # the pinned toolchain
    try { & rustc -C target-feature=+crt-static -o "$work\broken.exe" "$work\broken.rs" | Out-Host } finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { throw 'rustc failed.' }
    Copy-Item -LiteralPath "$work\broken.exe" -Destination "$broken\hushwisp.exe" -Force
    $highSetup = New-Setup $source $broken $high
    $before = Get-Machine

    Write-Output '--- as a normal user'
    Assert ((Invoke-Lowered $lowSetup '--quiet') -eq 0) 'installs the older version'
    Assert-Installed $low
    Start-Host
    Assert ((Invoke-Lowered "$programs\hushwisp.exe" '--quit') -eq 0) 'quits'
    Assert ((Get-Hosts).Count -eq 0) 'and is gone'

    Assert ((Invoke-Lowered $setup '--quiet') -eq 0) 'updates while nothing runs'
    Assert-Installed $version
    Assert ((Get-Hosts).Count -eq 0) 'nothing was started'

    Start-Host
    $old = (Get-Hosts)[0].ProcessId
    $start = Get-Date
    Assert ((Invoke-Lowered $setup '--quiet') -eq 0) 'installs again while hushwisp runs'
    Write-Output "     $([int]((Get-Date) - $start).TotalMilliseconds) ms"
    $hosts = @(Wait-Host)
    Assert ($hosts.Count -eq 1 -and $hosts[0].ProcessId -ne $old) 'a new one runs'
    Assert ($hosts.Count -eq 1 -and $hosts[0].CommandLine -match ' --tray( |$)') 'in the tray'

    Assert ((Invoke-Lowered $highSetup '--quiet') -eq 1) 'a version that does not start is refused'
    Assert-Installed $version
    Assert (@(Wait-Host).Count -eq 1) 'the old one runs again'
    # It has read the result and deleted it at its start.
    $line = "update\.result good=false not_started=true from=$([regex]::Escape("$version")) to=$([regex]::Escape("$high"))\s*$"
    Assert (@(@(Get-Content -LiteralPath "$data\logs\host.log") -match $line).Count -eq 1) 'and knows why'
    Assert (-not (Test-Path -LiteralPath "$data\update\result")) 'and says it only once'
    Assert ((Invoke-Lowered $lowSetup '--quiet') -eq 5) 'an older version is refused'
    Assert-Installed $version

    # As "Installed apps" and winget do it.
    $line = (Get-ItemProperty -LiteralPath $entry).QuietUninstallString
    Assert ($line -eq "`"$programs\hushwisp-setup.exe`" --uninstall --quiet") 'the line for a quiet uninstall'
    Assert ((Invoke-Lowered "$programs\hushwisp-setup.exe" '--uninstall', '--quiet', '--delete-data') -eq 0) 'uninstalls while hushwisp runs'
    Assert ((Get-Hosts).Count -eq 0) 'nothing runs any more'
    Compare-Machine $before (Get-Machine) 'after the second round'
} catch {
    Write-Output $_.ScriptStackTrace
    $problems.Add("the test stopped: $($_.Exception.Message)")
}
# The log has no names and no paths, so it can be shown.
if ($problems.Count -gt 0 -and (Test-Path -LiteralPath "$data\logs\setup.log")) { Get-Content -LiteralPath "$data\logs\setup.log" -Tail 60 }
if ($problems.Count -gt 0) {
    $problems | ForEach-Object { Write-Output "FAIL $_" }
    Write-Output "::error title=Install test::$($problems -join '%0A')"
    exit 1
}
Write-Output 'All good.'
exit 0
