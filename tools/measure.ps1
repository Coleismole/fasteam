<#
.SYNOPSIS
  Read-only resource measurement for a set of processes. Same method for stock Steam and for hushwisp.

.DESCRIPTION
  RAM  : private working set (the "Memory" column in Task Manager), summed over all matched processes.
  CPU  : delta of kernel+user time over the window, as a percentage of ONE core.
  Wake : delta of per-thread context switches over the window. This is only an approximation of
         wakeups: it also counts preemptions, and it misses threads that start or end mid-window
         (their number is reported).
  Uses raw performance counters through CIM, so it also sees processes owned by SYSTEM
  (SteamService) without elevation. It never opens, suspends or changes a process.

  Processes that start or exit during the window are reported, never silently dropped.
#>
[CmdletBinding()]
param(
    [string]$NamePattern = '^(steam|steamwebhelper|SteamService|gameoverlayui|gameoverlayui64)$',
    [int[]]$ProcessIds = @(),
    [int]$Seconds = 300,
    [int]$SampleEvery = 15,
    [int]$SettleSeconds = 0,
    [string]$Label = 'unnamed',
    [string]$Note = '',
    [string]$OutFile = ''
)
$ErrorActionPreference = 'Stop'

function Get-Matched {
    Get-CimInstance Win32_PerfRawData_PerfProc_Process | Where-Object {
        $_.IDProcess -ne 0 -and $_.Name -ne '_Total' -and (
            ($ProcessIds.Count -gt 0 -and $ProcessIds -contains [int]$_.IDProcess) -or
            ($ProcessIds.Count -eq 0 -and ($_.Name -replace '#\d+$', '') -match $NamePattern))
    }
}

function Get-Switches([int[]]$Ids) {
    $map = @{}
    Get-CimInstance Win32_PerfRawData_PerfProc_Thread | Where-Object { $Ids -contains [int]$_.IDProcess } | ForEach-Object {
        $map["$($_.IDProcess):$($_.IDThread)"] = [uint32]$_.ContextSwitchesPersec
    }
    $map
}

if ($SettleSeconds -gt 0) { Start-Sleep -Seconds $SettleSeconds }
$first = @(Get-Matched)
if ($first.Count -eq 0) { throw "No process matched." }
$ids = @($first | ForEach-Object { [int]$_.IDProcess })
$sw0 = Get-Switches $ids
$t0 = Get-Date
$samples = @()
while (((Get-Date) - $t0).TotalSeconds -lt $Seconds) {
    $m = @(Get-Matched)
    $samples += [pscustomobject]@{
        t             = [math]::Round(((Get-Date) - $t0).TotalSeconds, 1)
        processes     = $m.Count
        privateWsMB   = [math]::Round((($m | Measure-Object WorkingSetPrivate -Sum).Sum) / 1MB, 1)
        commitMB      = [math]::Round((($m | Measure-Object PrivateBytes -Sum).Sum) / 1MB, 1)
    }
    Start-Sleep -Seconds $SampleEvery
}
$last = @(Get-Matched)
$sw1 = Get-Switches $ids

$threads = @()
$rows = foreach ($p in $last) {
    $a = $first | Where-Object { $_.IDProcess -eq $p.IDProcess } | Select-Object -First 1
    $cpu = $null; $csw = $null
    if ($a) {
        $dt = [double]($p.Timestamp_Sys100NS - $a.Timestamp_Sys100NS)
        if ($dt -gt 0) {
            $cpu = [math]::Round(100.0 * ([double]($p.PercentProcessorTime - $a.PercentProcessorTime)) / $dt, 3)
            $sum = 0.0
            foreach ($k in $sw1.Keys) {
                if ($k.StartsWith("$($p.IDProcess):") -and $sw0.ContainsKey($k)) {
                    $d = [double]$sw1[$k] - [double]$sw0[$k]
                    # A drop is a 32-bit wrap only if the counter was near its end; otherwise the
                    # thread id was reused by a new thread, whose whole count is new.
                    if ($d -lt 0) { if ($sw0[$k] -gt 4000000000) { $d += 4294967296.0 } else { $d = [double]$sw1[$k] } }
                    $sum += $d
                    $threads += [pscustomobject]@{ pid = [int]$p.IDProcess; tid = [int]($k.Split(':')[1]); perSec = [math]::Round($d / ($dt / 1e7), 1) }
                }
            }
            $csw = [math]::Round($sum / ($dt / 1e7), 1)
        }
    }
    [pscustomobject]@{
        pid = [int]$p.IDProcess
        name = ($p.Name -replace '#\d+$', '')
        privateWsMB = [math]::Round($p.WorkingSetPrivate / 1MB, 1)
        workingSetMB = [math]::Round($p.WorkingSet / 1MB, 1)
        commitMB = [math]::Round($p.PrivateBytes / 1MB, 1)
        threads = [int]$p.ThreadCount
        cpuPctOneCore = $cpu
        ctxSwitchesPerSec = $csw
    }
}
$lastIds = @($last | ForEach-Object { [int]$_.IDProcess })
$result = [pscustomobject]@{
    label = $Label
    note = $Note
    settleSeconds = $SettleSeconds
    startedUtc = $t0.ToUniversalTime().ToString('s') + 'Z'
    windowSeconds = [math]::Round(((Get-Date) - $t0).TotalSeconds, 1)
    totalPrivateWsMB = [math]::Round(($rows | Measure-Object privateWsMB -Sum).Sum, 1)
    peakSamplePrivateWsMB = ($samples | Measure-Object privateWsMB -Maximum).Maximum
    peakSampleCommitMB = ($samples | Measure-Object commitMB -Maximum).Maximum
    totalCommitMB = [math]::Round(($rows | Measure-Object commitMB -Sum).Sum, 1)
    totalCpuPctOneCore = [math]::Round(($rows | Measure-Object cpuPctOneCore -Sum).Sum, 3)
    totalCtxSwitchesPerSec = [math]::Round(($rows | Measure-Object ctxSwitchesPerSec -Sum).Sum, 1)
    exitedDuringWindow = @($ids | Where-Object { $lastIds -notcontains $_ }).Count
    startedDuringWindow = @($lastIds | Where-Object { $ids -notcontains $_ }).Count
    threadsNotCounted = @($sw1.Keys | Where-Object { -not $sw0.ContainsKey($_) }).Count + @($sw0.Keys | Where-Object { -not $sw1.ContainsKey($_) }).Count
    busiestThreads = @($threads | Sort-Object perSec -Descending | Select-Object -First 12)
    processes = @($rows)
    samples = @($samples)
}
$json = $result | ConvertTo-Json -Depth 5
if ($OutFile) { [IO.File]::WriteAllText($OutFile, $json) }
$rows | Sort-Object privateWsMB -Descending | Format-Table -AutoSize | Out-String -Width 200
$result | Select-Object label, windowSeconds, totalPrivateWsMB, peakSamplePrivateWsMB, totalCommitMB, threadsNotCounted, totalCpuPctOneCore, totalCtxSwitchesPerSec, exitedDuringWindow, startedDuringWindow | Format-List | Out-String
