#Requires -Version 5.1
[CmdletBinding()]
param(
    [string] $Installer,
    [switch] $Build,
    [ValidateSet('Auto', 'Manual')] [string] $Mode = 'Auto',
    [ValidateSet('Gui', 'Cli')] [string] $Flow = 'Gui',
    [string] $WizardPick = '',
    [switch] $NoFeatures,
    [ValidateRange(0, 100000)] [int] $ChaosActions = 2000,
    [string[]] $Binaries = @('apache', 'php-8.4', 'mysql', 'nginx', 'redis'),
    [string] $SiteName = 'fmtest',
    [switch] $NoGui,
    [switch] $NoUninstall,
    [switch] $KeepOpen,
    [ValidateRange(4096, 32768)] [int] $MemoryMB = 8192,
    [int] $TimeoutMinutes = 240,
    [switch] $NoProxy,
    [int] $ProxyPort = 8899,
    [switch] $StageOnly
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
function Find-Sandbox {
    $inbox = Join-Path $env:windir 'System32\WindowsSandbox.exe'
    if (Test-Path $inbox) { return $inbox }
    $cmd = Get-Command 'WindowsSandbox.exe' -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmd) { return $cmd.Source }
    return $null
}
$sandboxExe = Find-Sandbox
if (-not $StageOnly -and -not $sandboxExe) {
    Write-Host 'Windows Sandbox is not turned on on this machine.' -ForegroundColor Yellow
    Write-Host 'It is a one-time change you make yourself, from an elevated PowerShell, then restart:'
    Write-Host ''
    Write-Host '    Enable-WindowsOptionalFeature -Online -FeatureName Containers-DisposableClientVM -All -NoRestart'
    Write-Host ''
    Write-Host '(Or: Settings > System > Optional features > More Windows features > Windows Sandbox.)'
    Write-Host 'Re-run with -StageOnly to prepare a run folder without it.'
    exit 2
}
$wsbCli = (Get-Command 'wsb.exe' -ErrorAction SilentlyContinue | Select-Object -First 1).Source
function Test-SandboxRunning {
    if ($wsbCli) {
        try {
            $list = (& $wsbCli list --raw 2>$null | Out-String) | ConvertFrom-Json
            return @($list.WindowsSandboxEnvironments).Count -gt 0
        } catch { }
    }
    return [bool](Get-Process -Name 'vmmemWindowsSandbox', 'vmmemSandbox' -ErrorAction SilentlyContinue)
}
function Close-LeftoverSandboxWindow {
    if (-not (Test-SandboxRunning)) {
        Get-Process -Name 'WindowsSandbox', 'WindowsSandboxRemoteSession', 'WindowsSandboxClient' -ErrorAction SilentlyContinue |
            Stop-Process -Force -ErrorAction SilentlyContinue
    }
}
if (-not $StageOnly) { Close-LeftoverSandboxWindow }
if (-not $StageOnly -and (Test-SandboxRunning)) {
    Write-Host 'A Windows Sandbox is already running; only one can run at a time. Close it and re-run.' -ForegroundColor Yellow
    exit 2
}

$gui = Join-Path $repo 'apps\kaarrot-gui'
if ($Build) {
    Write-Host 'Building the release installer (npm run tauri:release)...'
    Push-Location $gui
    try {
        & npm run tauri:release
        if ($LASTEXITCODE -ne 0) { throw "the release build failed (exit $LASTEXITCODE)" }
    } finally { Pop-Location }
}
if (-not $Installer) {
    $found = @(foreach ($d in (Join-Path $repo 'target\release\bundle\nsis'), (Join-Path $gui 'src-tauri\target\release\bundle\nsis')) {
            if (Test-Path $d) { Get-ChildItem $d -Filter '*-setup.exe' -File | Where-Object { $_.Name -notlike 'Kaarrot-CLI*' } }
        }) | Sort-Object LastWriteTime -Descending
    if (@($found).Count -eq 0) {
        Write-Host 'No installer found under target\release\bundle\nsis. Build one with -Build, or pass -Installer <path>.' -ForegroundColor Yellow
        exit 2
    }
    $Installer = @($found)[0].FullName
}
if (-not (Test-Path $Installer)) { throw "installer not found: $Installer" }
$installerItem = Get-Item $Installer
$age = (Get-Date) - $installerItem.LastWriteTime
Write-Host ("Installer: {0} ({1:N0} MB, built {2:yyyy-MM-dd HH:mm}{3})" -f $installerItem.Name, ($installerItem.Length / 1MB), $installerItem.LastWriteTime,
    $(if ($age.TotalHours -gt 24) { ' - over a day old; -Build makes a fresh one' } else { '' }))
if (-not (Test-Path (Join-Path $gui 'src-tauri\windows\redist\vc_redist.x64.exe')) -and -not $Build) {
    Write-Host 'Note: no bundled VC++ runtime was staged for builds; if this installer is not a release build, Apache and PHP will fail on a fresh machine (the suite reports it).' -ForegroundColor DarkYellow
}

$nodeDir = $null
if (-not $NoGui) {
    $node = Get-Command node -ErrorAction SilentlyContinue
    if ($node) {
        $major = [int]((& $node.Source --version).TrimStart('v').Split('.')[0])
        if ($major -ge 22) { $nodeDir = Split-Path $node.Source }
        else { Write-Host "Node $major is too old for the window tour (needs 22+); it will be skipped." -ForegroundColor DarkYellow }
    } else {
        Write-Host 'Node not found; the window tour will be skipped.' -ForegroundColor DarkYellow
    }
}

$proxyRule = 'Kaarrot fresh-machine proxy (sandbox only)'
$switchIp = $null
if (-not $NoProxy) {
    $switchIp = Get-NetIPAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue |
        Where-Object { $_.InterfaceAlias -like 'vEthernet (Default Switch*' } | Select-Object -First 1
    if (-not $switchIp) {
        Write-Host 'No Hyper-V Default Switch address on this machine; the sandbox gets no proxy.' -ForegroundColor DarkYellow
    } elseif (-not (Get-NetFirewallRule -DisplayName $proxyRule -ErrorAction SilentlyContinue)) {
        Write-Host "No firewall rule '$proxyRule' yet: if this machine's VPN blocks the sandbox's DNS, downloads will be skipped. Start-SandboxProxy.ps1 shows the one-time rule." -ForegroundColor DarkYellow
    }
}

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$run = Join-Path $repo "target\fresh-machine\$stamp"
$inDir = Join-Path $run 'in'
$outDir = Join-Path $run 'out'
New-Item -ItemType Directory -Force -Path (Join-Path $inDir 'guest'), $outDir | Out-Null
Copy-Item $Installer $inDir
Get-ChildItem (Split-Path $Installer) -Filter 'Kaarrot-CLI*-setup.exe' -File -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1 | Copy-Item -Destination $inDir
Copy-Item (Join-Path $PSScriptRoot 'guest\*') (Join-Path $inDir 'guest') -Recurse

$gIn = 'C:\fm\in'
$gOut = 'C:\fm\out'
$gNode = 'C:\fm\node'

$runCfg = [ordered]@{
    Mode        = $Mode
    Flow        = $Flow
    WizardPick  = $WizardPick
    NoFeatures  = [bool]$NoFeatures
    ChaosActions = $ChaosActions
    Binaries    = @($Binaries | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
    SiteName    = $SiteName
    NodeExe     = $(if ($nodeDir) { "$gNode\node.exe" } else { '' })
    NoGui       = [bool]($NoGui -or -not $nodeDir)
    NoUninstall = [bool]$NoUninstall
    KeepOpen    = [bool]($KeepOpen -or $Mode -eq 'Manual')
    ProxyHost   = $(if ($switchIp) { $switchIp.IPAddress } else { '' })
    ProxyPort   = $(if ($switchIp) { $ProxyPort } else { 0 })
    installer   = $installerItem.Name
    staged      = (Get-Date).ToString('o')
    commit      = $(try { (& git -C $repo rev-parse --short HEAD 2>$null) } catch { '' })
}
$runCfg | ConvertTo-Json | Set-Content (Join-Path $inDir 'run.json') -Encoding UTF8

function X([string] $s) { return [Security.SecurityElement]::Escape($s) }
$maps = @(
    @{ host = $inDir; guest = $gIn; ro = 'true' },
    @{ host = $outDir; guest = $gOut; ro = 'false' }
)
if ($nodeDir) { $maps += @{ host = $nodeDir; guest = $gNode; ro = 'true' } }
$mapXml = ($maps | ForEach-Object {
        "    <MappedFolder><HostFolder>$(X $_.host)</HostFolder><SandboxFolder>$(X $_.guest)</SandboxFolder><ReadOnly>$($_.ro)</ReadOnly></MappedFolder>"
    }) -join "`r`n"
$logon = "powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Minimized -File $gIn\guest\Invoke-FreshMachineSuite.ps1 -InDir $gIn -OutDir $gOut"
$wsb = @"
<Configuration>
  <MemoryInMB>$MemoryMB</MemoryInMB>
  <Networking>Enable</Networking>
  <vGPU>Default</vGPU>
  <ClipboardRedirection>$(if ($Mode -eq 'Manual') { 'Enable' } else { 'Disable' })</ClipboardRedirection>
  <AudioInput>Disable</AudioInput>
  <VideoInput>Disable</VideoInput>
  <PrinterRedirection>Disable</PrinterRedirection>
  <MappedFolders>
$mapXml
  </MappedFolders>
  <LogonCommand>
    <Command>$(X $logon)</Command>
  </LogonCommand>
</Configuration>
"@
$wsbFile = Join-Path $run 'kaarrot-fresh-machine.wsb'
[IO.File]::WriteAllText($wsbFile, $wsb, (New-Object Text.UTF8Encoding $false))

Write-Host "Run folder: $run"
if ($StageOnly) {
    Write-Host "Staged only. Start it yourself by opening $wsbFile"
    exit 0
}

$proxyStop = Join-Path $run 'proxy.stop'
if ($switchIp) {
    $proxyArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden',
        '-File', "`"$(Join-Path $PSScriptRoot 'Start-SandboxProxy.ps1')`"",
        '-ListenAddress', $switchIp.IPAddress, '-PrefixLength', $switchIp.PrefixLength, '-Port', $ProxyPort,
        '-LogFile', "`"$(Join-Path $outDir 'proxy.log')`"", '-StopFile', "`"$proxyStop`"")
    Start-Process powershell.exe -ArgumentList $proxyArgs -WindowStyle Hidden | Out-Null
    $listening = $false
    for ($i = 0; $i -lt 20 -and -not $listening; $i++) {
        Start-Sleep -Milliseconds 500
        $listening = [bool](Get-NetTCPConnection -LocalPort $ProxyPort -State Listen -ErrorAction SilentlyContinue)
    }
    if ($listening) { Write-Host "Proxy for the sandbox: $($switchIp.IPAddress):$ProxyPort (log: out\proxy.log)" }
    else { Write-Host 'The proxy for the sandbox did not start; see out\proxy.log.' -ForegroundColor DarkYellow }
}

function Invoke-RunAndReport {
    Write-Host "Starting Windows Sandbox ($Mode mode, $Flow flow)..."
    Start-Process -FilePath $sandboxExe -ArgumentList "`"$wsbFile`""

    $progress = Join-Path $outDir 'progress.log'
    $hostStop = Join-Path $run 'host-resources.stop'
    $hostSampler = Start-Process powershell.exe -WindowStyle Hidden -PassThru -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File',
        "`"$(Join-Path $PSScriptRoot 'guest\Watch-Resources.ps1')`"", '-OutDir', "`"$(Join-Path $outDir 'host-resources')`"", '-StopFile', "`"$hostStop`"",
        '-ProgressLog', "`"$progress`"", '-Match', '"^(vmmemWindowsSandbox|WindowsSandboxRemoteSession|WindowsSandboxServer)$"', '-IntervalSec', '10')
    $done = Join-Path $outDir 'done.json'
    $deadline = (Get-Date).AddMinutes($TimeoutMinutes)
    $shown = 0
    $seenSandbox = $false
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 5
        if (Test-Path $progress) {
            $lines = @(Get-Content $progress -Encoding UTF8)
            for ($i = $shown; $i -lt $lines.Count; $i++) {
                $l = $lines[$i]
                $color = $(if ($l -match '\] FAIL') { 'Red' } elseif ($l -match '\] WARN') { 'Yellow' } elseif ($l -match '\] SKIP') { 'DarkGray' } else { 'Gray' })
                Write-Host $l -ForegroundColor $color
            }
            $shown = $lines.Count
        }
        if (Test-Path $done) { break }
        if (Test-SandboxRunning) { $seenSandbox = $true }
        elseif ($seenSandbox) { Write-Host 'The sandbox closed before the suite finished.' -ForegroundColor Red; break }
    }

    New-Item -ItemType File -Force -Path $hostStop | Out-Null
    [void]$hostSampler.WaitForExit(60000)
    $results = Join-Path $outDir 'results.json'
    $report = Join-Path $outDir 'report.md'
    if (Test-Path $results) {
        & (Join-Path $PSScriptRoot 'guest\Write-Report.ps1') -OutDir $outDir | Out-Null
    }
    if (-not (Test-Path $done)) {
        if ((Get-Date) -ge $deadline) { Write-Host "Timed out after $TimeoutMinutes minutes; the sandbox is left open so you can look." -ForegroundColor Red }
        if (Test-Path $report) { Write-Host "Partial report: $report" }
        return 4
    }

    if ($Mode -eq 'Manual') {
        Write-Host ''
        Write-Host 'Kaarrot is installed and open in the sandbox. Use it; when something goes wrong, run' -ForegroundColor Green
        Write-Host '"Capture Kaarrot bug" on the sandbox desktop. Each capture lands here:'
        Write-Host "    $(Join-Path $outDir 'bugs')"
        Write-Host 'Closing the sandbox throws the machine away.'
        if ($switchIp) {
            Write-Host 'Leave this window open while you test: it keeps the sandbox''s proxy running.'
            while (Test-SandboxRunning) { Start-Sleep -Seconds 5 }
        }
        return 0
    }

    for ($i = 0; $i -lt 12 -and (Test-SandboxRunning); $i++) { Start-Sleep -Seconds 5 }
    Close-LeftoverSandboxWindow

    $r = Get-Content $results -Raw -Encoding UTF8 | ConvertFrom-Json
    $failed = @($r.steps | Where-Object { $_.status -eq 'FAIL' })
    $warned = @($r.steps | Where-Object { $_.status -eq 'WARN' })
    Write-Host ''
    Write-Host ("{0} steps: {1} failed, {2} warnings" -f @($r.steps).Count, $failed.Count, $warned.Count) -ForegroundColor $(if ($failed.Count) { 'Red' } else { 'Green' })
    foreach ($f in $failed) { Write-Host "  FAIL $($f.id): $($f.message)" -ForegroundColor Red }
    Write-Host "Report: $report"
    if ($failed.Count -gt 0) { return 1 }
    return 0
}

try {
    $code = Invoke-RunAndReport
} finally {
    if ($switchIp) { New-Item -ItemType File -Force -Path $proxyStop | Out-Null }
}
exit $code
