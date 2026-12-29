<#
.SYNOPSIS
  Read-only disk footprint of a stock Steam install, excluding games (steamapps).
  Logical file sizes in MB (1 MB = 1048576 bytes).
#>
[CmdletBinding()]
param([string]$SteamDir = '', [string]$OutFile = '')
$ErrorActionPreference = 'Stop'
if (-not $SteamDir) { $SteamDir = (Get-ItemProperty 'HKCU:\Software\Valve\Steam').SteamPath -replace '/', '\' }

$script:denied = 0
function Get-SizeMB([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return 0.0 }
    $errs = @()
    $sum = (Get-ChildItem -LiteralPath $Path -Recurse -File -Force -ErrorAction SilentlyContinue -ErrorVariable errs | Measure-Object Length -Sum).Sum
    $script:denied += $errs.Count
    [math]::Round([double]$sum / 1MB, 1)
}

$cache = 'appcache', 'depotcache', 'package', 'logs', 'dumps'
$user = 'userdata', 'config'
$groups = [ordered]@{ program = 0.0; cache = 0.0; userData = 0.0; webCacheLocalAppData = 0.0 }
$groups.program += [math]::Round((Get-ChildItem -LiteralPath $SteamDir -File -Force | Measure-Object Length -Sum).Sum / 1MB, 1)
$dirs = foreach ($d in Get-ChildItem -LiteralPath $SteamDir -Directory -Force | Where-Object Name -ne 'steamapps') {
    $mb = Get-SizeMB $d.FullName
    $g = if ($cache -contains $d.Name) { 'cache' } elseif ($user -contains $d.Name) { 'userData' } else { 'program' }
    $groups[$g] += $mb
    [pscustomobject]@{ dir = $d.Name; group = $g; MB = $mb }
}
$groups.webCacheLocalAppData = Get-SizeMB (Join-Path $env:LOCALAPPDATA 'Steam')
$cef = Get-SizeMB (Join-Path $SteamDir 'bin\cef')
$result = [pscustomobject]@{
    measuredUtc = (Get-Date).ToUniversalTime().ToString('s') + 'Z'
    steamclient64Version = (Get-Item (Join-Path $SteamDir 'steamclient64.dll')).VersionInfo.FileVersion
    totalMB = [math]::Round(($groups.Values | Measure-Object -Sum).Sum, 1)
    groups = $groups
    ofWhichCefMB = $cef
    unreadableItems = $script:denied
    directories = @($dirs | Sort-Object MB -Descending)
}
$json = $result | ConvertTo-Json -Depth 4
if ($OutFile) { [IO.File]::WriteAllText($OutFile, $json) }
$json
