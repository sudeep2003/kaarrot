#Requires -Version 5.1
[CmdletBinding()]
param([Parameter(Mandatory = $true)] [string] $OutDir)

$ErrorActionPreference = 'Stop'
$resultsFile = Join-Path $OutDir 'results.json'
if (-not (Test-Path $resultsFile)) { throw "no results.json in $OutDir" }
$r = Get-Content $resultsFile -Raw -Encoding UTF8 | ConvertFrom-Json
$envFile = Join-Path $OutDir 'env-before.json'
$envBefore = $null
if (Test-Path $envFile) { $envBefore = Get-Content $envFile -Raw -Encoding UTF8 | ConvertFrom-Json }
$guiFile = Join-Path $OutDir 'gui\gui.json'
$gui = $null
if (Test-Path $guiFile) { $gui = Get-Content $guiFile -Raw -Encoding UTF8 | ConvertFrom-Json }

$steps = @($r.steps)
$count = @{}
foreach ($s in 'PASS', 'WARN', 'FAIL', 'SKIP') { $count[$s] = @($steps | Where-Object { $_.status -eq $s }).Count }

function Format-Cell([string] $text) { return ($text -replace '\|', '\|' -replace "`r?`n", ' ') }
function Link([string] $rel) { return "[$(Split-Path $rel -Leaf)]($($rel -replace ' ', '%20'))" }

$envLine = ''
if ($envBefore) {
    $envLine = "$($envBefore.os) | locale $($envBefore.locale) | $($envBefore.ramGB) GB RAM | WebView2 $(if ($envBefore.webview2) { $envBefore.webview2 } else { 'absent' }) | VC++ runtime before install: $(if ($envBefore.vcRuntime) { $envBefore.vcRuntime } else { 'absent' })"
}

$md = New-Object System.Collections.Generic.List[string]
$md.Add("# Kaarrot fresh-machine run - $(([datetime]$r.started).ToString('yyyy-MM-dd HH:mm'))")
$md.Add('')
$md.Add("Machine: **$($r.machine)** | Mode: $($r.mode) | Installer: ``$($r.installer)``")
if ($envLine) { $md.Add(''); $md.Add($envLine) }
$md.Add('')
$md.Add("**$($count.PASS) passed | $($count.WARN) warnings | $($count.FAIL) failed | $($count.SKIP) skipped**")
$md.Add('')

$runProblems = @($steps | Where-Object { $_.status -eq 'FAIL' -and $_.area -eq 'Environment' })
if ($runProblems.Count -gt 0) {
    $md.Add('## Run problems (not Kaarrot bugs)')
    $md.Add('')
    $md.Add('The machine this run used could not do something the suite needs; the steps that depend on it were skipped. Fix this and re-run.')
    $md.Add('')
    foreach ($f in $runProblems) { $md.Add("- **$($f.title)** (``$($f.id)``) - $(Format-Cell $f.message)") }
    $md.Add('')
}

$fails = @($steps | Where-Object { $_.status -eq 'FAIL' -and $_.area -ne 'Environment' })
$md.Add('## Bug candidates')
$md.Add('')
if ($fails.Count -eq 0) {
    $md.Add('None - no step failed.')
} else {
    $md.Add('Each block below is written to paste into an issue. Check it reproduces before filing.')
    $i = 0
    foreach ($f in $fails) {
        $i++
        $md.Add('')
        $md.Add("### $i. $($f.area): $($f.title)")
        $md.Add('')
        $md.Add("- **What happened:** $(Format-Cell $f.message)")
        if ($f.expected) { $md.Add("- **Expected:** $(Format-Cell $f.expected)") }
        $md.Add("- **Step:** ``$($f.id)`` after $($f.seconds) s, on a fresh $($r.machine)")
        if (@($f.evidence).Count -gt 0) { $md.Add('- **Evidence:** ' + ((@($f.evidence) | ForEach-Object { Link $_ }) -join ', ')) }
        if ($envLine) { $md.Add("- **Environment:** $envLine") }
        $md.Add("- **Installer:** ``$($r.installer)``")
    }
}
$md.Add('')

$warns = @($steps | Where-Object { $_.status -eq 'WARN' })
if ($warns.Count -gt 0) {
    $md.Add('## Warnings')
    $md.Add('')
    foreach ($w in $warns) { $md.Add("- **$($w.area): $($w.title)** - $(Format-Cell $w.message)") }
    $md.Add('')
}

if ($gui) {
    $md.Add('## Window')
    $md.Add('')
    if ($gui.PSObject.Properties['trustCa'] -and $gui.trustCa) {
        $t = $gui.trustCa
        $md.Add("Trust on the SSL screen: $(if ($t.trusted) { "trusted ($($t.ms) ms)" } elseif ($t.clicked) { "**clicked but not trusted** - $(Format-Cell $t.note)" } else { "not clicked - $(Format-Cell $t.note)" })")
        $md.Add('')
    }
    if ($gui.firstRun.shown) { $md.Add("First-run wizard shown$(if ($gui.firstRun.dismissed) { ', dismissed with Skip setup' } else { ', could NOT be dismissed' }) - $(Link ('gui/' + $gui.firstRun.shot))") ; $md.Add('') }
    $md.Add('| Screen | OK | Load | Note | Shot |')
    $md.Add('|---|---|---|---|---|')
    foreach ($s in @($gui.screens)) {
        $shotLink = $(if ($s.shot) { Link ('gui/' + $s.shot) } else { '' })
        $md.Add("| $($s.label) | $(if ($s.ok) { 'yes' } else { '**no**' }) | $($s.ms) ms | $(Format-Cell $s.problem) | $shotLink |")
    }
    $problems = @(@($gui.exceptions) + @($gui.console | Where-Object { $_.level -eq 'error' }) + @($gui.network))
    $consoleWarnings = @($gui.console | Where-Object { $_.level -eq 'warning' }).Count
    if ($consoleWarnings -gt 0) { $md.Add(''); $md.Add("$consoleWarnings console warnings (not listed; see ``gui/gui.json``).") }
    if ($problems.Count -gt 0) {
        $md.Add('')
        $md.Add('Errors seen in the window (deduplicated):')
        $md.Add('')
        $problems | Group-Object { "$($_.kind)|$($_.text)" } | Select-Object -First 25 | ForEach-Object {
            $e = $_.Group[0]
            $screens = ($_.Group | ForEach-Object { $_.screen } | Select-Object -Unique) -join ', '
            $md.Add("- ``$($e.kind)`` x$($_.Count) on $screens - $(Format-Cell ($e.text.Substring(0, [Math]::Min(240, $e.text.Length))))")
        }
    }
    $md.Add('')
}

$md.Add('## Metrics')
$md.Add('')
$md.Add('| Metric | Value |')
$md.Add('|---|---|')
foreach ($p in $r.metrics.PSObject.Properties) { $md.Add("| $($p.Name) | $($p.Value) |") }
$md.Add('')

foreach ($src in @(@{ dir = 'resources'; title = 'Resource use in the machine' }, @{ dir = 'host-resources'; title = 'Resource use on the host (the whole sandbox)' })) {
    $f = Join-Path $OutDir "$($src.dir)\resources-summary.json"
    if (-not (Test-Path $f)) { continue }
    $res = Get-Content $f -Raw -Encoding UTF8 | ConvertFrom-Json
    $md.Add("## $($src.title)")
    $md.Add('')
    $md.Add("Sampled every $($res.intervalSec) s; CPU is percent of all $($res.cores) cores; RAM in MB of $($res.totalMB). ``_machine`` is the whole machine (RAM used, CPU load). Raw rows: $(Link "$($src.dir)/resources.csv")")
    $md.Add('')
    $md.Add('| Process | Peak CPU % | Avg CPU % | Peak RAM (working set) | Avg RAM | Peak private | Most at once | Peak handles |')
    $md.Add('|---|---|---|---|---|---|---|---|')
    foreach ($p in $res.overall.PSObject.Properties) {
        $v = $p.Value
        $md.Add("| $($p.Name) | $($v.cpuPeakPct) | $($v.cpuAvgPct) | $($v.workingSetPeakMB) | $($v.workingSetAvgMB) | $($v.privatePeakMB) | $($v.maxCount) | $($v.handlesPeak) |")
    }
    $md.Add('')
    $md.Add('| Step | Machine CPU peak % | Machine RAM used peak | Heaviest process (peak RAM) | Busiest process (peak CPU) |')
    $md.Add('|---|---|---|---|---|')
    foreach ($s in $res.byStep.PSObject.Properties) {
        $procs = @($s.Value.PSObject.Properties | Where-Object { $_.Name -ne '_machine' })
        $m = $s.Value._machine
        $heavy = $procs | Sort-Object { [int]$_.Value.workingSetPeakMB } -Descending | Select-Object -First 1
        $busy = $procs | Sort-Object { [double]$_.Value.cpuPeakPct } -Descending | Select-Object -First 1
        $md.Add("| $($s.Name) | $(if ($m) { $m.cpuPeakPct }) | $(if ($m) { $m.workingSetPeakMB }) | $(if ($heavy) { "$($heavy.Name) $($heavy.Value.workingSetPeakMB) MB" }) | $(if ($busy) { "$($busy.Name) $($busy.Value.cpuPeakPct) %" }) |")
    }
    $md.Add('')
}

$md.Add('## Every step')
$md.Add('')
$md.Add('| Step | Area | Result | Time | Detail |')
$md.Add('|---|---|---|---|---|')
foreach ($s in $steps) {
    $detail = Format-Cell $s.message
    if ($detail.Length -gt 220) { $detail = $detail.Substring(0, 220) + '...' }
    $md.Add("| ``$($s.id)`` $($s.title) | $($s.area) | $(if ($s.status -eq 'PASS') { $s.status } else { "**$($s.status)**" }) | $($s.seconds) s | $detail |")
}
$md.Add('')
$md.Add('Files: `results.json` (this report as data), `progress.log`, `cli/` (every command and its output), `watch/` (process starts, dialogs and their screenshots), `gui/`, `logs/`, `events.json`, `dumps/`, `env-*.json`.')

$out = Join-Path $OutDir 'report.md'
$md -join "`r`n" | Set-Content -Path $out -Encoding UTF8
Write-Host "report: $out"
