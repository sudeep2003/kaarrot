#Requires -Version 5.1
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)] [string] $OutDir,
    [string] $StopFile,
    [int] $WhilePid,
    [string] $ProgressLog,
    [string] $Match = '^(kaarrot.*|msedgewebview2|httpd|nginx|mysqld|mariadbd|postgres|redis-server|mailpit|php-cgi|php|node|composer)$',
    [int] $IntervalSec = 5
)

$ErrorActionPreference = 'Continue'
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$csv = Join-Path $OutDir 'resources.csv'
$summaryFile = Join-Path $OutDir 'resources-summary.json'
$cores = [Environment]::ProcessorCount
$totalMB = [int]((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1MB)
'time,step,name,count,cpuPct,workingSetMB,privateMB,handles,threads' | Set-Content $csv -Encoding ASCII

$lastCpu = @{}
$lastAt = Get-Date
$step = 'start'

function Get-Step {
    if (-not $ProgressLog -or -not (Test-Path $ProgressLog)) { return $script:step }
    $tail = Get-Content $ProgressLog -Tail 5 -ErrorAction SilentlyContinue
    for ($i = $tail.Count - 1; $i -ge 0; $i--) {
        if ($tail[$i] -match '\[([\w.:-]+)\]') { return $Matches[1] }
    }
    return $script:step
}

while ($true) {
    if ($StopFile -and (Test-Path $StopFile)) { break }
    if ($WhilePid -and -not (Get-Process -Id $WhilePid -ErrorAction SilentlyContinue)) { break }
    $now = Get-Date
    $secs = [Math]::Max(0.5, ($now - $lastAt).TotalSeconds)
    $lastAt = $now
    $script:step = Get-Step
    $t = $now.ToString('HH:mm:ss')
    $seen = @{}
    foreach ($g in @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match $Match } | Group-Object ProcessName)) {
        $cpu = 0.0; $ws = 0; $priv = 0; $h = 0; $th = 0
        foreach ($p in $g.Group) {
            $seen[$p.Id] = $true
            try { $c = $p.TotalProcessorTime.TotalSeconds } catch { $c = $null }
            if ($null -ne $c) {
                if ($lastCpu.ContainsKey($p.Id)) { $cpu += [Math]::Max(0, $c - $lastCpu[$p.Id]) }
                $lastCpu[$p.Id] = $c
            }
            $ws += $p.WorkingSet64; $priv += $p.PrivateMemorySize64; $h += $p.HandleCount; $th += $p.Threads.Count
        }
        $pct = [Math]::Round(100 * $cpu / $secs / $cores, 1)
        Add-Content $csv ('{0},{1},{2},{3},{4},{5},{6},{7},{8}' -f $t, $step, $g.Name, $g.Count, $pct,
            [int]($ws / 1MB), [int]($priv / 1MB), $h, $th) -Encoding ASCII
    }
    foreach ($id in @($lastCpu.Keys)) { if (-not $seen.ContainsKey($id)) { $lastCpu.Remove($id) } }
    $os = Get-CimInstance Win32_OperatingSystem -ErrorAction SilentlyContinue
    $load = (Get-CimInstance Win32_Processor -ErrorAction SilentlyContinue | Measure-Object LoadPercentage -Average).Average
    if ($os) {
        $usedMB = $totalMB - [int]($os.FreePhysicalMemory / 1KB)
        Add-Content $csv ('{0},{1},_machine,1,{2},{3},{3},0,0' -f $t, $step, [Math]::Round([double]$load, 1), $usedMB) -Encoding ASCII
    }
    Start-Sleep -Seconds $IntervalSec
}

$rows = @(Import-Csv $csv)
$stat = {
    param($set)
    $cpu = @($set | ForEach-Object { [double]$_.cpuPct })
    $ws = @($set | ForEach-Object { [int]$_.workingSetMB })
    $pv = @($set | ForEach-Object { [int]$_.privateMB })
    [ordered]@{
        samples = $set.Count
        cpuPeakPct = ($cpu | Measure-Object -Maximum).Maximum
        cpuAvgPct = [Math]::Round(($cpu | Measure-Object -Average).Average, 1)
        workingSetPeakMB = ($ws | Measure-Object -Maximum).Maximum
        workingSetAvgMB = [int](($ws | Measure-Object -Average).Average)
        privatePeakMB = ($pv | Measure-Object -Maximum).Maximum
        maxCount = (@($set | ForEach-Object { [int]$_.count }) | Measure-Object -Maximum).Maximum
        handlesPeak = (@($set | ForEach-Object { [int]$_.handles }) | Measure-Object -Maximum).Maximum
    }
}
$summary = [ordered]@{ intervalSec = $IntervalSec; cores = $cores; totalMB = $totalMB; overall = [ordered]@{}; byStep = [ordered]@{} }
foreach ($g in ($rows | Group-Object name | Sort-Object Name)) { $summary.overall[$g.Name] = & $stat $g.Group }
foreach ($s in ($rows | Group-Object step)) {
    $summary.byStep[$s.Name] = [ordered]@{}
    foreach ($g in ($s.Group | Group-Object name | Sort-Object Name)) { $summary.byStep[$s.Name][$g.Name] = & $stat $g.Group }
}
$summary | ConvertTo-Json -Depth 5 | Set-Content $summaryFile -Encoding UTF8
