#Requires -Version 5.1
[CmdletBinding()]
param(
    [string] $VMName = 'kaarrot-test',
    [string] $Checkpoint = 'clean',
    [string] $Installer,
    [pscredential] $Credential,
    [ValidateSet('Gui', 'Cli')] [string] $Flow = 'Gui',
    [int] $ChaosActions = 2000,
    [int] $TimeoutMinutes = 300,
    [switch] $KeepRunning
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
if (-not $Installer) {
    $Installer = (Get-ChildItem (Join-Path $repo 'target\release\bundle\nsis') -Filter '*-setup.exe' | Sort-Object LastWriteTime -Descending | Select-Object -First 1).FullName
}
if (-not $Installer -or -not (Test-Path $Installer)) { throw 'no installer; build one (npm run tauri:release) or pass -Installer' }
if (-not $Credential) { $Credential = Get-Credential -Message "The VM's local administrator (the account that signs in automatically)" }
$node = (Get-Command node -ErrorAction Stop).Source

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$run = Join-Path $repo "target\fresh-machine\vm-$stamp"
New-Item -ItemType Directory -Force -Path $run | Out-Null
Write-Host "Run folder: $run"

Write-Host "Restoring $VMName to checkpoint '$Checkpoint'..."
Stop-VM -Name $VMName -TurnOff -Force -ErrorAction SilentlyContinue
Restore-VMCheckpoint -VMName $VMName -Name $Checkpoint -Confirm:$false
Start-VM -Name $VMName
$deadline = (Get-Date).AddMinutes(5)
$s = $null
while (-not $s -and (Get-Date) -lt $deadline) {
    try { $s = New-PSSession -VMName $VMName -Credential $Credential -ErrorAction Stop } catch { Start-Sleep -Seconds 5 }
}
if (-not $s) { throw "PowerShell Direct into $VMName did not come up in 5 minutes" }

try {
    Invoke-Command -Session $s { Remove-Item C:\fm -Recurse -Force -ErrorAction SilentlyContinue; New-Item -ItemType Directory -Force C:\fm\in\guest, C:\fm\out, C:\fm\node | Out-Null }
    Copy-Item $Installer -Destination C:\fm\in -ToSession $s
    Copy-Item (Join-Path $PSScriptRoot 'guest\*') -Destination C:\fm\in\guest -ToSession $s -Recurse
    Copy-Item $node -Destination C:\fm\node -ToSession $s
    $cfg = [ordered]@{ Mode = 'Auto'; Flow = $Flow; ChaosActions = $ChaosActions; NodeExe = 'C:\fm\node\node.exe'; KeepOpen = $true }
    Invoke-Command -Session $s -ArgumentList ($cfg | ConvertTo-Json) { param($json) Set-Content C:\fm\in\run.json $json -Encoding UTF8 }

    Invoke-Command -Session $s -ArgumentList $Credential.UserName {
        param($user)
        $cmd = '-NoProfile -ExecutionPolicy Bypass -File C:\fm\in\guest\Invoke-FreshMachineSuite.ps1 -InDir C:\fm\in -OutDir C:\fm\out -ThisMachineIsDisposable'
        $action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument $cmd
        $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest
        Register-ScheduledTask -TaskName 'kaarrot-fresh-machine' -Action $action -Principal $principal -Force | Out-Null
        Start-ScheduledTask -TaskName 'kaarrot-fresh-machine'
    }

    Write-Host "Suite started in the VM ($Flow flow, $ChaosActions chaos actions)."
    $shown = 0
    $end = (Get-Date).AddMinutes($TimeoutMinutes)
    while ((Get-Date) -lt $end) {
        Start-Sleep -Seconds 15
        $state = Invoke-Command -Session $s -ArgumentList $shown {
            param($from)
            $lines = @(Get-Content C:\fm\out\progress.log -ErrorAction SilentlyContinue)
            @{ new = @($lines | Select-Object -Skip $from); count = $lines.Count; done = (Test-Path C:\fm\out\done.json) }
        }
        $state.new | ForEach-Object { Write-Host $_ }
        $shown = $state.count
        if ($state.done) { break }
    }
} finally {
    Write-Host 'Copying the results back...'
    Copy-Item -FromSession $s -Path C:\fm\out -Destination $run -Recurse -Force -ErrorAction SilentlyContinue
    Remove-PSSession $s
    if (-not $KeepRunning) { Stop-VM -Name $VMName -TurnOff -Force -ErrorAction SilentlyContinue }
}
$report = Join-Path $run 'out\report.md'
if (Test-Path $report) { Write-Host "Report: $report" } else { Write-Host 'No report (the run did not finish); see out\progress.log' -ForegroundColor Yellow }
