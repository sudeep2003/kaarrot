#Requires -Version 5.1
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)] [string] $InDir,
    [Parameter(Mandatory = $true)] [string] $OutDir,
    [ValidateSet('Auto', 'Manual')] [string] $Mode = 'Auto',
    [ValidateSet('Gui', 'Cli')] [string] $Flow = 'Gui',
    [string] $WizardPick = '',
    [switch] $NoFeatures,
    [int] $ChaosActions = 2000,
    [string[]] $Binaries = @('apache', 'php-8.4', 'mysql', 'nginx', 'redis'),
    [string] $SiteName = 'fmtest',
    [string] $NodeExe = '',
    [string] $ProxyHost = '',
    [int] $ProxyPort = 0,
    [switch] $NoGui,
    [switch] $NoUninstall,
    [switch] $KeepOpen,
    [switch] $ThisMachineIsDisposable
)

$ErrorActionPreference = 'Stop'

$runJson = Join-Path $InDir 'run.json'
if (Test-Path $runJson) {
    $cfg = Get-Content $runJson -Raw | ConvertFrom-Json
    foreach ($name in 'Mode', 'Flow', 'WizardPick', 'ChaosActions', 'Binaries', 'SiteName', 'NodeExe', 'ProxyHost', 'ProxyPort') {
        if (-not $PSBoundParameters.ContainsKey($name) -and $cfg.PSObject.Properties[$name]) {
            Set-Variable -Name $name -Value $cfg.$name
        }
    }
    foreach ($name in 'NoGui', 'NoUninstall', 'KeepOpen', 'NoFeatures') {
        if (-not $PSBoundParameters.ContainsKey($name) -and $cfg.PSObject.Properties[$name] -and $cfg.$name) {
            Set-Variable -Name $name -Value ([switch]$true)
        }
    }
}

$Binaries = @($Binaries | ForEach-Object { "$_" -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$progressLog = Join-Path $OutDir 'progress.log'

function Write-Progress2([string] $message) {
    $line = '{0:HH:mm:ss} {1}' -f (Get-Date), $message
    Add-Content -Path $progressLog -Value $line -Encoding UTF8
    Write-Host $line
}

function Get-DisposableReason {
    if ($env:USERNAME -eq 'WDAGUtilityAccount') { return 'Windows Sandbox' }
    if ($env:GITHUB_ACTIONS -eq 'true') { return 'CI runner' }
    if ($ThisMachineIsDisposable) { return 'declared disposable (-ThisMachineIsDisposable)' }
    return $null
}

$disposable = Get-DisposableReason
if (-not $disposable) {
    Write-Progress2 'REFUSED: this machine is not recognised as disposable. The suite installs Kaarrot and changes the hosts file and certificate store; run it in Windows Sandbox, on a CI runner, or pass -ThisMachineIsDisposable on a VM you will discard.'
    exit 3
}

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$isAdmin = ([Security.Principal.WindowsPrincipal]$identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    Write-Progress2 'Not elevated; relaunching elevated (approve the prompt if one appears).'
    $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"",
        '-InDir', "`"$InDir`"", '-OutDir', "`"$OutDir`"")
    foreach ($kv in $PSBoundParameters.GetEnumerator()) {
        if ($kv.Key -in 'InDir', 'OutDir') { continue }
        if ($kv.Value -is [switch]) { if ($kv.Value) { $argList += "-$($kv.Key)" } }
        elseif ($kv.Value -is [array]) { $argList += "-$($kv.Key)"; $argList += ($kv.Value -join ',') }
        else { $argList += "-$($kv.Key)"; $argList += "`"$($kv.Value)`"" }
    }
    $p = Start-Process powershell.exe -Verb RunAs -ArgumentList $argList -Wait -PassThru
    exit $p.ExitCode
}

[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$suiteStart = Get-Date
$script:asUser = ($disposable -ne 'CI runner')
$dirs = @{}
foreach ($d in 'shots', 'cli', 'logs', 'dumps', 'watch', 'bugs') {
    $dirs[$d] = Join-Path $OutDir $d
    New-Item -ItemType Directory -Force -Path $dirs[$d] | Out-Null
}

$script:results = New-Object System.Collections.ArrayList
$script:facts = @{}
$script:metrics = [ordered]@{}

$SkipTag = '[[skip]]'
$WarnTag = '[[warn]]'
function Skip-Step([string] $reason) { throw ($SkipTag + $reason) }
function Warn-Step([string] $reason) { throw ($WarnTag + $reason) }

function Invoke-Step {
    param(
        [Parameter(Mandatory = $true)] [string] $Id,
        [Parameter(Mandatory = $true)] [string] $Area,
        [Parameter(Mandatory = $true)] [string] $Title,
        [string] $Expected = '',
        [string[]] $Needs = @(),
        [Parameter(Mandatory = $true)] [scriptblock] $Body
    )
    $script:currentEvidence = New-Object System.Collections.ArrayList
    $start = Get-Date
    $status = 'PASS'
    $message = ''
    $missing = @($Needs | Where-Object { -not $script:facts[$_] })
    if ($missing.Count -gt 0) {
        $status = 'SKIP'
        $message = 'needs: ' + ($missing -join ', ')
    } else {
        Write-Progress2 "[$Id] $Title"
        try {
            $out = & $Body
            if ($null -ne $out) { $message = ($out | Out-String).Trim() }
        } catch {
            $message = $_.Exception.Message
            if ($message.StartsWith($SkipTag)) {
                $status = 'SKIP'; $message = $message.Substring($SkipTag.Length)
            } elseif ($message.StartsWith($WarnTag)) {
                $status = 'WARN'; $message = $message.Substring($WarnTag.Length)
            } else {
                $status = 'FAIL'
                $line = $_.InvocationInfo.ScriptLineNumber
                if ($line) { $message += " (line $line)" }
            }
        }
        if ($status -eq 'FAIL') {
            $shot = Join-Path $dirs.shots ("fail-{0}.png" -f ($Id -replace '[^\w.-]', '_'))
            if (Save-Screenshot $shot) { [void]$script:currentEvidence.Add($shot) }
        }
    }
    $seconds = [math]::Round(((Get-Date) - $start).TotalSeconds, 1)
    $entry = [ordered]@{
        id       = $Id
        area     = $Area
        title    = $Title
        expected = $Expected
        status   = $status
        message  = $message
        seconds  = $seconds
        evidence = @($script:currentEvidence | ForEach-Object { Get-RelativePath $_ })
    }
    [void]$script:results.Add($entry)
    Write-Progress2 ("[{0}] {1} ({2}s){3}" -f $Id, $status, $seconds, $(if ($message) { ' - ' + ($message -split "`n")[0] } else { '' }))
    Save-Results
}

function Add-Result {
    param([string] $Id, [string] $Area, [string] $Title, [string] $Status, [string] $Message, [double] $Seconds, [string[]] $Evidence = @())
    $entry = [ordered]@{
        id       = $Id
        area     = $Area
        title    = $Title
        expected = ''
        status   = $Status
        message  = $Message
        seconds  = $Seconds
        evidence = @($Evidence | Where-Object { $_ } | ForEach-Object { Get-RelativePath $_ })
    }
    [void]$script:results.Add($entry)
    Write-Progress2 ("[{0}] {1} ({2}s){3}" -f $Id, $Status, $Seconds, $(if ($Message) { ' - ' + ($Message -split "`n")[0] } else { '' }))
    Save-Results
}

trap {
    Add-Result -Id 'suite.error' -Area 'Environment' -Title 'The test suite itself hit an error' -Status 'FAIL' `
        -Message "$($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))" -Seconds 0
    continue
}

function Add-Evidence([string] $path) { if ($path) { [void]$script:currentEvidence.Add($path) } }

function Get-RelativePath([string] $path) {
    $full = [IO.Path]::GetFullPath($path)
    $root = [IO.Path]::GetFullPath($OutDir).TrimEnd('\') + '\'
    if ($full.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) {
        return $full.Substring($root.Length) -replace '\\', '/'
    }
    return $full
}

function Save-Results {
    $doc = [ordered]@{
        suite      = 'kaarrot-fresh-machine'
        machine    = $disposable
        mode       = $Mode
        started    = $suiteStart.ToString('o')
        updated    = (Get-Date).ToString('o')
        installer  = $script:facts['installerName']
        metrics    = $script:metrics
        steps      = $script:results
    }
    $doc | ConvertTo-Json -Depth 8 | Set-Content -Path (Join-Path $OutDir 'results.json') -Encoding UTF8
}

Add-Type -Namespace FreshMachineDpi -Name Native -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][FreshMachineDpi.Native]::SetProcessDPIAware()
Add-Type -AssemblyName System.Windows.Forms, System.Drawing

function Save-Screenshot([string] $path) {
    try {
        $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
        $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
        $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
        $g.Dispose(); $bmp.Dispose()
        return $true
    } catch { return $false }
}

function Invoke-Exe {
    param([string] $Exe, [string[]] $Arguments, [string] $Name, [int] $TimeoutSec = 900)
    $stdout = Join-Path $dirs.cli "$Name.out.txt"
    $stderr = Join-Path $dirs.cli "$Name.err.txt"
    $p = Start-Process -FilePath $Exe -ArgumentList $Arguments -NoNewWindow -PassThru `
        -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    $null = $p.Handle
    if (-not $p.WaitForExit($TimeoutSec * 1000)) {
        try { $p.Kill() } catch {}
        throw "$Name timed out after $TimeoutSec s"
    }
    $text = ''
    if (Test-Path $stdout) { $text = Get-Content $stdout -Raw -Encoding UTF8 }
    $err = ''
    if (Test-Path $stderr) { $err = Get-Content $stderr -Raw -Encoding UTF8 }
    $log = Join-Path $dirs.cli "$Name.txt"
    "> $Exe $($Arguments -join ' ')`r`nexit $($p.ExitCode)`r`n--- stdout`r`n$text`r`n--- stderr`r`n$err" |
        Set-Content -Path $log -Encoding UTF8
    Remove-Item $stdout, $stderr -ErrorAction SilentlyContinue
    Add-Evidence $log
    return @{ Code = $p.ExitCode; Out = $(if ($text) { $text.Trim() } else { '' }); Err = $(if ($err) { $err.Trim() } else { '' }) }
}

function Invoke-AsUser {
    param([string] $Exe, [string[]] $Arguments, [string] $Name, [int] $TimeoutSec = 900, [hashtable] $Environment = @{}, [switch] $NoWait)
    $work = Join-Path $env:TEMP 'fm-as-user'
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    $stdout = Join-Path $work "$Name.out.txt"
    $stderr = Join-Path $work "$Name.err.txt"
    $exitFile = Join-Path $work "$Name.exit"
    Remove-Item $stdout, $stderr, $exitFile -ErrorAction SilentlyContinue
    $lines = @('@echo off')
    foreach ($k in $Environment.Keys) { $lines += "set `"$k=$($Environment[$k])`"" }
    $argLine = ($Arguments | ForEach-Object { if ($_ -match '\s') { "`"$_`"" } else { $_ } }) -join ' '
    if ($NoWait) {
        $lines += "start `"`" `"$Exe`" $argLine"
    } else {
        $lines += "`"$Exe`" $argLine > `"$stdout`" 2> `"$stderr`""
        $lines += ">`"$exitFile`" echo %ERRORLEVEL%"
    }
    $cmdFile = Join-Path $work "$Name.cmd"
    Set-Content -Path $cmdFile -Value $lines -Encoding ASCII

    $taskPath = '\fresh-machine\'
    $taskName = "$Name-" + [guid]::NewGuid().ToString('N').Substring(0, 8)
    $action = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument "/c `"$cmdFile`""
    $principal = New-ScheduledTaskPrincipal -UserId $env:USERNAME -LogonType Interactive -RunLevel Limited
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Hours 3)
    Register-ScheduledTask -TaskName $taskName -TaskPath $taskPath -Action $action -Principal $principal -Settings $settings | Out-Null
    try {
        Start-ScheduledTask -TaskName $taskName -TaskPath $taskPath
        if ($NoWait) {
            [void](Wait-Until -TimeoutSec 15 -Condition { (Get-ScheduledTask -TaskName $taskName -TaskPath $taskPath).State -ne 'Running' })
            return @{ Code = 0; Out = ''; Err = '' }
        }
        if (-not (Wait-Until -TimeoutSec $TimeoutSec -IntervalMs 300 -Condition { Test-Path $exitFile })) {
            Stop-ScheduledTask -TaskName $taskName -TaskPath $taskPath -ErrorAction SilentlyContinue
            throw "$Name timed out after $TimeoutSec s"
        }
        Start-Sleep -Milliseconds 200
    } finally {
        Unregister-ScheduledTask -TaskName $taskName -TaskPath $taskPath -Confirm:$false -ErrorAction SilentlyContinue
    }
    $code = [int]((Get-Content $exitFile -Raw).Trim())
    $text = ''
    if (Test-Path $stdout) { $text = Get-Content $stdout -Raw -Encoding UTF8 }
    $err = ''
    if (Test-Path $stderr) { $err = Get-Content $stderr -Raw -Encoding UTF8 }
    $log = Join-Path $dirs.cli "$Name.txt"
    "> (as user, not elevated) $Exe $argLine`r`nexit $code`r`n--- stdout`r`n$text`r`n--- stderr`r`n$err" |
        Set-Content -Path $log -Encoding UTF8
    Add-Evidence $log
    return @{ Code = $code; Out = $(if ($text) { $text.Trim() } else { '' }); Err = $(if ($err) { $err.Trim() } else { '' }) }
}

function Invoke-Kaarrot {
    param([string[]] $Arguments, [string] $Name, [int] $TimeoutSec = 900, [switch] $Json)
    if (-not $script:facts['cli']) { throw 'kaarrot.exe was not found' }
    $a = @()
    if ($Json) { $a += '--json' }
    $a += $Arguments
    if ($script:asUser) {
        $r = Invoke-AsUser -Exe $script:facts['cli'] -Arguments $a -Name $Name -TimeoutSec $TimeoutSec
    } else {
        $r = Invoke-Exe -Exe $script:facts['cli'] -Arguments $a -Name $Name -TimeoutSec $TimeoutSec
    }
    if ($Json -and $r.Out) {
        try { $r.Data = $r.Out | ConvertFrom-Json } catch { $r.Data = $null }
    }
    return $r
}

function Get-UninstallEntry([string] $Name = 'Kaarrot') {
    $roots = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall',
             'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall',
             'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall'
    foreach ($r in $roots) {
        if (-not (Test-Path $r)) { continue }
        foreach ($k in Get-ChildItem $r) {
            $p = Get-ItemProperty $k.PSPath -ErrorAction SilentlyContinue
            if ($p -and $p.PSObject.Properties['DisplayName'] -and $p.DisplayName -eq $Name) { return $p }
        }
    }
    return $null
}

function Get-VcRuntime {
    foreach ($view in 'SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64',
                      'SOFTWARE\WOW6432Node\Microsoft\VisualStudio\14.0\VC\Runtimes\x64') {
        $p = Get-ItemProperty "HKLM:\$view" -ErrorAction SilentlyContinue
        if ($p -and $p.Installed -eq 1) { return '{0}.{1}.{2}' -f $p.Major, $p.Minor, $p.Bld }
    }
    return $null
}

function Get-WebView2Version {
    foreach ($k in 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
                   'HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}') {
        $p = Get-ItemProperty $k -ErrorAction SilentlyContinue
        if ($p -and $p.pv -and $p.pv -ne '0.0.0.0') { return $p.pv }
    }
    return $null
}

function Get-Listeners([int[]] $Ports) {
    $rows = @()
    foreach ($c in Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue) {
        if ($Ports -contains $c.LocalPort) {
            $proc = Get-Process -Id $c.OwningProcess -ErrorAction SilentlyContinue
            $rows += [ordered]@{ port = $c.LocalPort; address = $c.LocalAddress; process = $(if ($proc) { $proc.ProcessName } else { "pid $($c.OwningProcess)" }) }
        }
    }
    return $rows
}

function Get-KaarrotCaCerts {
    $found = @()
    foreach ($store in 'Cert:\CurrentUser\Root', 'Cert:\LocalMachine\Root') {
        foreach ($c in Get-ChildItem $store -ErrorAction SilentlyContinue) {
            if ($c.Subject -match 'Kaarrot') { $found += [ordered]@{ store = $store; subject = $c.Subject; thumbprint = $c.Thumbprint } }
        }
    }
    return $found
}

function Get-ManagedHostsLines {
    $hosts = Join-Path $env:SystemRoot 'System32\drivers\etc\hosts'
    return @(Get-Content $hosts -ErrorAction SilentlyContinue | Where-Object { $_ -match '#\s*kaarrot' })
}

function Get-EnvSnapshot([string] $label) {
    $os = Get-CimInstance Win32_OperatingSystem
    $snap = [ordered]@{
        label        = $label
        time         = (Get-Date).ToString('o')
        os           = "$($os.Caption) $($os.Version) build $($os.BuildNumber)"
        locale       = (Get-Culture).Name
        user         = $env:USERNAME
        elevated     = $isAdmin
        ramGB        = [math]::Round($os.TotalVisibleMemorySize / 1MB, 1)
        freeDiskGB   = [math]::Round((Get-PSDrive C).Free / 1GB, 1)
        powershell   = $PSVersionTable.PSVersion.ToString()
        webview2     = Get-WebView2Version
        vcRuntime    = Get-VcRuntime
        uacPrompt    = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' -ErrorAction SilentlyContinue).ConsentPromptBehaviorAdmin
        listeners    = Get-Listeners @(80, 443, 3306, 5432, 6379, 8025, 1025, 8080, 8443, 9000)
        hostsManaged = Get-ManagedHostsLines
        kaarrotCa    = Get-KaarrotCaCerts
        hostsTask    = @(Get-ScheduledTask -TaskPath '\Kaarrot\' -ErrorAction SilentlyContinue | ForEach-Object { $_.TaskName })
        kaarrotProcs = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like 'kaarrot*' } | ForEach-Object { $_.ProcessName })
        dataDirs     = @()
    }
    foreach ($d in (Join-Path $env:APPDATA 'com.kaarrot.app'), (Join-Path $env:LOCALAPPDATA 'com.kaarrot.app')) {
        if (Test-Path $d) {
            $bytes = (Get-ChildItem $d -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
            $snap.dataDirs += [ordered]@{ path = $d; sizeMB = [math]::Round($bytes / 1MB, 1) }
        }
    }
    $file = Join-Path $OutDir "env-$label.json"
    $snap | ConvertTo-Json -Depth 6 | Set-Content -Path $file -Encoding UTF8
    Add-Evidence $file
    return $snap
}

function Wait-Until([scriptblock] $Condition, [int] $TimeoutSec, [int] $IntervalMs = 500) {
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        if (& $Condition) { return $true }
        Start-Sleep -Milliseconds $IntervalMs
    }
    return $false
}

function Get-CurlResult([string] $Url, [string[]] $Extra = @(), [string] $BodyFile = 'NUL') {
    $curl = Join-Path $env:SystemRoot 'System32\curl.exe'
    $a = @('-sS', '-o', $BodyFile, '-w', '%{http_code}', '--max-time', '30') + $Extra + @($Url)
    $eap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { $out = @(& $curl @a 2>&1) } finally { $ErrorActionPreference = $eap }
    $code = ($out | Where-Object { $_ -isnot [System.Management.Automation.ErrorRecord] }) -join ''
    $err = ($out | Where-Object { $_ -is [System.Management.Automation.ErrorRecord] } | ForEach-Object { $_.ToString() }) -join ' '
    return @{ Code = "$code".Trim(); Error = $err.Trim() }
}

function Get-HttpStatus([string] $Url, [switch] $Insecure, [string] $BodyFile, [string] $Proxy) {
    $curl = Join-Path $env:SystemRoot 'System32\curl.exe'
    $a = @('-s', '-o', $(if ($BodyFile) { $BodyFile } else { 'NUL' }), '-w', '%{http_code}', '--max-time', '20')
    if ($Insecure) { $a += '-k' }
    if ($Proxy) { $a += @('-x', "http://$Proxy") }
    $a += $Url
    $eap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { $code = & $curl @a 2>$null } finally { $ErrorActionPreference = $eap }
    return "$code"
}

function Start-Watcher {
    $watch = Join-Path $PSScriptRoot 'Watch-Machine.ps1'
    $stop = Join-Path $dirs.watch 'stop'
    Remove-Item $stop -ErrorAction SilentlyContinue
    $a = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', "`"$watch`"",
        '-OutDir', "`"$($dirs.watch)`"", '-StopFile', "`"$stop`"")
    if ($Mode -eq 'Auto') { $a += '-AcceptCaPrompt' }
    $p = Start-Process powershell.exe -ArgumentList $a -WindowStyle Hidden -PassThru
    $script:watcher = $p
    $ra = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', "`"$(Join-Path $PSScriptRoot 'Watch-Resources.ps1')`"",
        '-OutDir', "`"$(Join-Path $OutDir 'resources')`"", '-StopFile', "`"$stop`"", '-ProgressLog', "`"$progressLog`"")
    $script:resWatcher = Start-Process powershell.exe -ArgumentList $ra -WindowStyle Hidden -PassThru
    return "watcher pid $($p.Id), resource sampler pid $($script:resWatcher.Id)"
}

function Stop-Watcher {
    New-Item -ItemType File -Force -Path (Join-Path $dirs.watch 'stop') | Out-Null
    if ($script:watcher) { [void]$script:watcher.WaitForExit(10000) }
    if ($script:resWatcher) { [void]$script:resWatcher.WaitForExit(60000) }
}

function Read-Jsonl([string] $path) {
    if (-not (Test-Path $path)) { return @() }
    $fs = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite')
    try { $text = (New-Object IO.StreamReader($fs, [Text.Encoding]::UTF8)).ReadToEnd() } finally { $fs.Dispose() }
    return @($text -split "`r?`n" | Where-Object { $_.Trim() } | ForEach-Object { $_ | ConvertFrom-Json })
}

$guiPort = 9222
function Start-Gui {
    foreach ($hive in 'HKLM', 'HKCU') {
        $policy = "${hive}:\Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments"
        New-Item -Path $policy -Force | Out-Null
        New-ItemProperty -Path $policy -Name 'kaarrot-gui.exe' -Value "--remote-debugging-port=$guiPort" -PropertyType String -Force | Out-Null
    }
    $vars = @{ WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$guiPort" }
    if ($script:asUser) {
        [void](Invoke-AsUser -Exe $script:facts['gui'] -Arguments @() -Name 'gui-start' -Environment $vars -NoWait)
    } else {
        $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $vars.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
        [void](Start-Process -FilePath $script:facts['gui'] -PassThru)
        Remove-Item Env:\WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
    }
    [void](Wait-Until -TimeoutSec 20 -Condition { Get-Process kaarrot-gui -ErrorAction SilentlyContinue })
    return (Get-Process kaarrot-gui -ErrorAction SilentlyContinue | Select-Object -First 1)
}

function Save-GuiDiagnostics {
    $lines = @()
    $lines += 'kaarrot-gui: ' + ((Get-Process kaarrot-gui -ErrorAction SilentlyContinue | ForEach-Object { "pid $($_.Id)" }) -join ', ')
    foreach ($w in Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue) {
        $lines += "webview2 pid $($w.ProcessId) parent $($w.ParentProcessId): $($w.CommandLine)"
    }
    $wv = @(Get-Process msedgewebview2 -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
    foreach ($c in Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | Where-Object { $wv -contains $_.OwningProcess }) {
        $lines += "listening: $($c.LocalAddress):$($c.LocalPort) (pid $($c.OwningProcess))"
    }
    $lines += "GET http://127.0.0.1:$guiPort/json/version -> " + (Get-HttpStatus "http://127.0.0.1:$guiPort/json/version")
    $file = Join-Path $dirs.cli 'gui-launch-diagnostics.txt'
    $lines | Set-Content -Path $file -Encoding UTF8
    Add-Evidence $file
}

function Test-ServicePorts {
    Invoke-Step -Id 'services.ports' -Area 'Services' -Title 'Listening ports and bind addresses' -Expected 'each installed server on its port; every listener on loopback' -Needs 'services' -Body {
        $l = @(Get-Listeners @(80, 443, 3306, 6379, 8025, 1025, 8080, 8443))
        $l | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $dirs.cli 'listeners.json') -Encoding UTF8
        Add-Evidence (Join-Path $dirs.cli 'listeners.json')
        $ports = @($l | ForEach-Object { $_.port })
        $problems = @()
        if ($script:facts['bin:apache'] -and $ports -notcontains 80) { $problems += 'Apache installed but nothing on :80' }
        if ($script:facts['bin:nginx'] -and $ports -notcontains 8080) { $problems += 'Nginx installed but nothing on :8080' }
        if ($script:facts['bin:mysql'] -and $ports -notcontains 3306) { $problems += 'MySQL installed but nothing on :3306' }
        $public = @($l | Where-Object { $_.address -notin '127.0.0.1', '::1' })
        if ($public.Count -gt 0) { $problems += 'not loopback-only: ' + (($public | ForEach-Object { "$($_.port)@$($_.address) ($($_.process))" }) -join ', ') }
        if ($problems.Count -gt 0) { throw ($problems -join '; ') }
        ($l | ForEach-Object { "$($_.port) $($_.process)" }) -join ', '
    }
}

function Test-Site {
    Invoke-Step -Id 'site.hosts' -Area 'Sites' -Title 'Hosts file has the managed entry' -Needs 'site' -Body {
        $lines = Get-ManagedHostsLines
        if (-not ($lines | Where-Object { $_ -match [regex]::Escape($script:siteHost) })) { throw "no managed line for $($script:siteHost) in the hosts file" }
        ($lines -join ' | ')
    }
    Invoke-Step -Id 'site.probe' -Area 'Sites' -Title 'Put a probe page in the site folder' -Needs 'site' -Body {
        $docroot = $script:facts['siteDocroot']
        if (-not $docroot -or -not (Test-Path $docroot)) { throw "site folder not found ($docroot)" }
        Set-Content -Path (Join-Path $docroot 'fm-probe.php') -Value '<?php echo "kaarrot-fm-ok " . PHP_VERSION;' -Encoding ASCII
        $script:facts['probe'] = $true
        $docroot
    }
    foreach ($server in @(@{ id = 'site.http'; bin = 'bin:apache'; name = 'Apache'; url = "http://$($script:siteHost)/fm-probe.php" },
                          @{ id = 'site.nginx'; bin = 'bin:nginx'; name = 'Nginx'; url = "http://$($script:siteHost):8080/fm-probe.php" })) {
        Invoke-Step -Id $server.id -Area 'Sites' -Title "$($server.name) serves PHP at $($server.url)" -Expected 'HTTP 200 and the probe page' -Needs 'probe', 'services', $server.bin -Body {
            $body = Join-Path $dirs.cli ("{0}-body.txt" -f $server.id)
            $code = Get-HttpStatus $server.url -BodyFile $body
            Add-Evidence $body
            if ($code -ne '200') { throw "HTTP $code" }
            $text = Get-Content $body -Raw
            if ($text -notmatch 'kaarrot-fm-ok') { throw "unexpected body: $($text.Substring(0, [Math]::Min(200, $text.Length)))" }
            $text.Trim()
        }
    }
}

function Invoke-StressPhase {
    $kaarrot = $script:facts['cli']
    $php = $(if ($script:facts['php']) { $script:facts['php'] } else { '8.4' })
    $work = Join-Path $OutDir 'stress'
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    $hostsOk = {
        $bad = @(Get-ManagedHostsLines | Where-Object { $_ -notmatch '^127\.0\.0\.1\s+([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+test\s+#\s*kaarrot' })
        return $bad
    }

    Invoke-Step -Id 'stress.elevated-cli' -Area 'Stress' -Title 'kaarrot status from an elevated prompt reaches the user''s background service' -Expected 'answers within 30 s' -Needs 'daemon' -Body {
        $r = Invoke-Exe -Exe $kaarrot -Arguments @('--json', 'status') -Name 'status-elevated' -TimeoutSec 30
        if ($r.Code -ne 0) { throw "exit $($r.Code): $($r.Err) $($r.Out)" }
        $script:facts['elevatedCli'] = $true
        'answered'
    }

    Invoke-Step -Id 'stress.status-1000' -Area 'Stress' -Title '1000 status calls, 20 at a time' -Expected 'every call answers' -Needs 'daemon', 'elevatedCli' -Body {
        $failed = 0; $slowest = 0
        for ($batch = 0; $batch -lt 50; $batch++) {
            $sw = [Diagnostics.Stopwatch]::StartNew()
            $procs = @(1..20 | ForEach-Object {
                $o = Join-Path $work "s$_.txt"
                $p = Start-Process -FilePath $kaarrot -ArgumentList '--json', 'status' -NoNewWindow -PassThru -RedirectStandardOutput $o -RedirectStandardError "$o.err"
                $null = $p.Handle
                @{ p = $p; o = $o }
            })
            foreach ($x in $procs) {
                $done = $x.p.WaitForExit(60000)
                $answered = $done -and ((Get-Content $x.o -Raw -ErrorAction SilentlyContinue) -match '^\s*\[')
                if (-not $answered -or ($null -ne $x.p.ExitCode -and $x.p.ExitCode -ne 0)) { $failed++ }
            }
            $slowest = [Math]::Max($slowest, $sw.ElapsedMilliseconds)
        }
        $script:metrics['status1000Failed'] = $failed
        $script:metrics['status20SlowestBatchMs'] = $slowest
        if ($failed -gt 0) { throw "$failed of 1000 status calls failed (slowest batch of 20: $slowest ms)" }
        "all 1000 answered; slowest batch of 20: $slowest ms"
    }

    Invoke-Step -Id 'stress.bad-names' -Area 'Stress' -Title 'Project names that should be refused or made safe' -Expected 'a clean error or a safe .test name; the hosts file stays valid' -Needs 'services', 'elevatedCli' -Body {
        $names = @('../evil', 'CON', ('a' * 70), ('unicode-' + [char]0x00FC), 'with space', '-lead', 'UPPER', 'a.b', 'nul', ('x' * 300))
        $notes = @(); $broke = @()
        $before = @((Invoke-Kaarrot -Arguments @('site', 'ls') -Name 'bad-name-ls-before' -Json).Data | ForEach-Object { $_.id })
        foreach ($n in $names) {
            $r = Invoke-Exe -Exe $kaarrot -Arguments @('site', 'add', "`"$n`"", '--php', $php) -Name ('bad-name-' + [Math]::Abs($n.GetHashCode())) -TimeoutSec 120
            $short = $(if ($n.Length -gt 20) { $n.Substring(0, 20) + "...($($n.Length))" } else { $n })
            if ($r.Code -eq 0) {
                $notes += "'$short' accepted"
                $ls = Invoke-Kaarrot -Arguments @('site', 'ls') -Name 'bad-name-ls' -Json
                foreach ($row in @($ls.Data | Where-Object { $before -notcontains $_.id })) {
                    if ($row.domain.Split('.')[0].Length -gt 63) { $broke += "'$short' -> domain label over 63 chars: $($row.domain.Substring(0, 30))..." }
                    [void](Invoke-Kaarrot -Arguments @('site', 'rm', $row.id, '--yes') -Name 'bad-name-rm')
                }
            } else { $notes += "'$short' refused" }
        }
        $r = Invoke-Exe -Exe $kaarrot -Arguments @('site', 'add', 'fmbanana', '--php', 'banana') -Name 'bad-php' -TimeoutSec 120
        if ($r.Code -eq 0) {
            $broke += "--php banana accepted"
            [void](Invoke-Kaarrot -Arguments @('site', 'rm', 'fmbanana', '--yes') -Name 'bad-php-rm')
        }
        $bad = & $hostsOk
        if ($bad.Count) { $broke += 'invalid hosts lines: ' + ($bad -join ' | ') }
        if ($broke.Count) { throw (($broke -join '; ') + ' || ' + ($notes -join ', ')) }
        $notes -join ', '
    }

    Invoke-Step -Id 'stress.cycles' -Area 'Stress' -Title '30 create / serve / delete cycles of one project' -Expected 'every cycle serves PHP; nothing left behind' -Needs 'services', 'elevatedCli' -Body {
        $fails = @()
        for ($i = 1; $i -le 30; $i++) {
            $a = Invoke-Exe -Exe $kaarrot -Arguments @('site', 'add', 'fmcycle', '--php', $php) -Name 'cycle-add' -TimeoutSec 120
            if ($a.Code -ne 0) { $fails += "cycle ${i} add: $($a.Err)"; continue }
            $row = @((Invoke-Kaarrot -Arguments @('site', 'ls') -Name 'cycle-ls' -Json).Data | Where-Object { $_.name -eq 'fmcycle' })[0]
            $docroot = $(if (-not $row) { $null } elseif (-not $row.public_dir) { $row.root_path } elseif ([IO.Path]::IsPathRooted($row.public_dir)) { $row.public_dir } else { Join-Path $row.root_path $row.public_dir })
            if ($docroot -and (Test-Path $docroot)) { Set-Content (Join-Path $docroot 'c.php') '<?php echo "cycle-ok";' -Encoding ASCII }
            else { $fails += "cycle ${i}: site ls gives no existing folder for fmcycle ($docroot)" }
            $code = Get-HttpStatus 'http://fmcycle.test/c.php'
            if ($code -ne '200') { $fails += "cycle ${i}: HTTP $code" }
            $d = Invoke-Exe -Exe $kaarrot -Arguments @('site', 'rm', 'fmcycle', '--yes') -Name 'cycle-rm' -TimeoutSec 120
            if ($d.Code -ne 0) { $fails += "cycle ${i} rm: $($d.Err)" }
            if ($fails.Count -gt 5) { break }
        }
        $left = @(Get-ManagedHostsLines | Where-Object { $_ -match 'fmcycle' })
        if ($left.Count) { $fails += "hosts still has: $($left -join ' | ')" }
        if ($fails.Count) { throw ($fails -join '; ') }
        '30 cycles clean'
    }

    Invoke-Step -Id 'stress.parallel-restart' -Area 'Stress' -Title '5 Apache restarts at once' -Expected 'Apache ends up running and serving' -Needs 'services', 'elevatedCli' -Body {
        $procs = @(1..5 | ForEach-Object { $p = Start-Process -FilePath $kaarrot -ArgumentList 'restart', 'apache' -NoNewWindow -PassThru -RedirectStandardOutput (Join-Path $work "r$_.txt") -RedirectStandardError (Join-Path $work "r$_.err"); $null = $p.Handle; $p })
        $codes = foreach ($p in $procs) { [void]$p.WaitForExit(120000); $p.ExitCode }
        Start-Sleep -Seconds 3
        $code = Get-HttpStatus "http://$($script:siteHost)/"
        $errs = (Get-ChildItem $work -Filter 'r*.err' | ForEach-Object { Get-Content $_.FullName -Raw }) -join ' ' -replace '\s+', ' '
        if ($code -eq '000') { throw "Apache is not serving after 5 parallel restarts (exit codes $($codes -join ','); $errs)" }
        $failedRestarts = @($codes | Where-Object { $_ -ne 0 }).Count
        if ($failedRestarts) { Warn-Step "serving, but $failedRestarts of 5 restarts reported an error: $($errs.Substring(0, [Math]::Min(300, $errs.Length)))" }
        'serving; all 5 restarts succeeded'
    }

    Invoke-Step -Id 'stress.load' -Area 'Stress' -Title '1000 page requests, 25 at a time' -Expected 'every request 200' -Needs 'probe' -Body {
        $cfg = Join-Path $work 'urls.txt'
        (1..1000 | ForEach-Object { "url = `"http://$($script:siteHost)/fm-probe.php?n=$_`"`noutput = `"NUL`"" }) | Set-Content $cfg -Encoding ASCII
        $curl = Join-Path $env:SystemRoot 'System32\curl.exe'
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $eap = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        $out = & $curl -s --parallel --parallel-max 25 -K $cfg -w '%{http_code}\n' 2>$null
        $ErrorActionPreference = $eap
        $sw.Stop()
        $codes = @($out | Where-Object { $_ -match '^\d{3}$' })
        $ok = @($codes | Where-Object { $_ -eq '200' }).Count
        $script:metrics['load1000Seconds'] = [math]::Round($sw.Elapsed.TotalSeconds, 1)
        if ($ok -lt 1000) { throw "$ok of 1000 answered 200 (others: $(($codes | Where-Object { $_ -ne '200' } | Group-Object | ForEach-Object { "$($_.Name)x$($_.Count)" }) -join ', '))" }
        "$ok of 1000 x 200 in $($script:metrics['load1000Seconds']) s"
    }

    Invoke-Step -Id 'stress.kill-daemon' -Area 'Stress' -Title 'Kill the background service: sites keep serving, it comes back' -Expected 'ping restarts it; status matches reality' -Needs 'daemon' -Body {
        Get-Process kaarrotd -ErrorAction SilentlyContinue | Stop-Process -Force
        Start-Sleep -Seconds 2
        $during = Get-HttpStatus "http://$($script:siteHost)/fm-probe.php"
        $p = Invoke-Kaarrot -Arguments @('ping') -Name 'ping-after-kill' -TimeoutSec 60
        $s = Invoke-Kaarrot -Arguments @('status') -Name 'status-after-kill' -Json
        $apache = @($s.Data | Where-Object { $_.name -eq 'apache' })[0]
        $listening = [bool](Get-NetTCPConnection -LocalPort 80 -State Listen -ErrorAction SilentlyContinue)
        if ($p.Code -ne 0) { throw "the service did not come back: $($p.Err)" }
        if ($apache -and ([bool]$apache.running -ne $listening)) { throw "status says Apache running=$($apache.running) but port 80 listening=$listening" }
        "back; site answered $during while it was gone; Apache running=$($apache.running), :80 listening=$listening"
    }

    Invoke-Step -Id 'stress.kill-servers' -Area 'Stress' -Title 'Kill Apache and MySQL behind Kaarrot''s back' -Expected 'status reports them stopped (or they come back); Start all recovers' -Needs 'daemon' -Body {
        Get-Process httpd, mysqld -ErrorAction SilentlyContinue | Stop-Process -Force
        Start-Sleep -Seconds 15
        $s = Invoke-Kaarrot -Arguments @('status') -Name 'status-after-server-kill' -Json
        $lies = @()
        foreach ($name in 'apache', 'mysql') {
            $row = @($s.Data | Where-Object { $_.name -eq $name })[0]
            $port = $(if ($name -eq 'apache') { 80 } else { 3306 })
            $listening = [bool](Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue)
            if ($row -and [bool]$row.running -ne $listening) { $lies += "$name running=$($row.running) but :$port listening=$listening" }
        }
        $r = Invoke-Kaarrot -Arguments @('start-all') -Name 'start-all-after-kill' -TimeoutSec 300
        Start-Sleep -Seconds 3
        $code = Get-HttpStatus "http://$($script:siteHost)/fm-probe.php"
        if ($lies.Count) { throw "status was wrong 15 s after the kill: $($lies -join '; '); Start all exit $($r.Code), site $code" }
        if ($code -ne '200') { throw "Start all did not recover the site (HTTP $code; $($r.Err))" }
        "status was honest; Start all recovered the site"
    }

    Invoke-Step -Id 'stress.nginx-race' -Area 'Stress' -Title 'Overlapping stop, stop all, start and restart calls (Nginx, Apache, all)' -Expected 'every call returns; status still answers; the stack can be started again' -Needs 'services', 'bin:nginx' -Body {
        $calls = @(@('stop', 'nginx'), @('stop', 'nginx'), @('start', 'nginx'), @('restart', 'nginx'),
                   @('stop', 'apache'), @('stop-all'), @('start-all'), @('stop', 'apache'))
        $procs = @()
        $n = 0
        foreach ($a in $calls) {
            $n++
            $p = Start-Process -FilePath $kaarrot -ArgumentList $a -NoNewWindow -PassThru -RedirectStandardOutput (Join-Path $work "race$n.txt") -RedirectStandardError (Join-Path $work "race$n.err")
            $null = $p.Handle
            $procs += @{ p = $p; what = ($a -join ' ') }
            Start-Sleep -Milliseconds 200
        }
        $hung = @()
        foreach ($x in $procs) { if (-not $x.p.WaitForExit(60000)) { $hung += $x.what; try { $x.p.Kill() } catch {} } }
        $s = Start-Process -FilePath $kaarrot -ArgumentList '--json', 'status' -NoNewWindow -PassThru -RedirectStandardOutput (Join-Path $work 'race-status.txt') -RedirectStandardError (Join-Path $work 'race-status.err')
        $null = $s.Handle
        $statusOk = $s.WaitForExit(30000)
        if (-not $statusOk) { try { $s.Kill() } catch {} }
        $listening = [bool](Wait-Until -TimeoutSec 60 -Condition { [bool](Get-NetTCPConnection -LocalPort 8080 -State Listen -ErrorAction SilentlyContinue) })
        $notes = "calls still running after 60 s: $(if ($hung.Count) { $hung -join ', ' } else { 'none' }); status $(if ($statusOk) { 'answered' } else { 'did NOT answer in 30 s' }); Nginx on :8080 $(if ($listening) { 'listening' } else { 'NOT listening' })"
        if ($hung.Count -or -not $statusOk) {
            Get-Process kaarrotd -ErrorAction SilentlyContinue | Stop-Process -Force
            [void](Invoke-Kaarrot -Arguments @('ping') -Name 'race-recover-ping' -TimeoutSec 60)
            [void](Invoke-Kaarrot -Arguments @('start-all') -Name 'race-recover-start-all' -TimeoutSec 300)
            throw "the services lock wedged - $notes (recovered by restarting the background service)"
        }
        if (-not $listening) { throw "Nginx did not come back - $notes" }
        [void](Invoke-Kaarrot -Arguments @('start-all') -Name 'race-start-all' -TimeoutSec 300)
        $notes
    }

    Invoke-Step -Id 'stress.hosts-integrity' -Area 'Stress' -Title 'Hosts file after all of the above' -Expected 'only valid Kaarrot lines' -Body {
        $bad = & $hostsOk
        if ($bad.Count) { throw "invalid lines: $($bad -join ' | ')" }
        "$(@(Get-ManagedHostsLines).Count) managed lines, all valid"
    }
}

function Test-SiteHttps {
    Invoke-Step -Id 'site.ca' -Area 'Sites' -Title 'Local certificate authority trusted' -Needs 'site' -Body {
        $c = @(Get-KaarrotCaCerts)
        if ($c.Count -eq 0) { throw 'no Kaarrot CA in the CurrentUser or LocalMachine Root store' }
        ($c | ForEach-Object { "$($_.store): $($_.subject)" }) -join '; '
    }
    foreach ($server in @(@{ id = 'site.https'; bin = 'bin:apache'; name = 'Apache'; url = "https://$($script:siteHost)/fm-probe.php" },
                          @{ id = 'site.https-nginx'; bin = 'bin:nginx'; name = 'Nginx'; url = "https://$($script:siteHost):8443/fm-probe.php" })) {
        Invoke-Step -Id $server.id -Area 'Sites' -Title "$($server.name) serves $($server.url) with a trusted certificate" -Expected 'HTTP 200 without -k (the local CA is trusted)' -Needs 'probe', 'services', $server.bin -Body {
            $strict = Get-CurlResult $server.url
            if ($strict.Code -eq '200') { return 'trusted, 200' }
            if ($strict.Error -match '0x80092012|0x80092013|revocation') {
                $noRevoke = Get-CurlResult $server.url -Extra @('--ssl-no-revoke')
                if ($noRevoke.Code -eq '200') { return "trusted, 200 (Windows curl needs --ssl-no-revoke for a local CA: $($strict.Error))" }
            }
            $insecure = Get-CurlResult $server.url -Extra @('-k')
            if ($insecure.Code -eq '200') {
                $how = $(if ($script:facts['caTrustClicked']) { 'although Trust was clicked' } else { 'and Trust was never clicked (the window flow did not get that far)' })
                throw "serves over HTTPS but the certificate is not trusted, $how (strict: $($strict.Code) $($strict.Error); with -k: 200)"
            }
            throw "HTTPS failed (strict: $($strict.Code) $($strict.Error); with -k: $($insecure.Code) $($insecure.Error))"
        }
    }
}

Write-Progress2 "Kaarrot fresh-machine suite - $disposable, mode $Mode"

Invoke-Step -Id 'env.before' -Area 'Environment' -Title 'Record the machine before install' -Body {
    $s = Get-EnvSnapshot 'before'
    $script:facts['envBefore'] = $s
    $notes = @("$($s.os); WebView2 $($s.webview2); VC++ runtime $(if ($s.vcRuntime) { $s.vcRuntime } else { 'absent' })")
    if (@($s.listeners).Count -gt 0) { $notes += 'ports already taken: ' + (($s.listeners | ForEach-Object { "$($_.port) ($($_.process))" }) -join ', ') }
    if (-not $s.webview2) { Warn-Step ("WebView2 runtime not found - the window needs it. " + ($notes -join '; ')) }
    $notes -join '; '
}

Invoke-Step -Id 'env.webview2' -Area 'Environment' -Title 'WebView2 registration matches the runtime on disk' -Body {
    $key = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    $app = Join-Path ${env:ProgramFiles(x86)} 'Microsoft\EdgeWebView\Application'
    $pv = (Get-ItemProperty $key -ErrorAction SilentlyContinue).pv
    if (-not $pv) { Skip-Step 'no machine-wide WebView2 registration' }
    if (Test-Path (Join-Path $app "$pv\msedgewebview2.exe")) { return "registered $pv is on disk" }
    $onDisk = @(Get-ChildItem $app -Directory -ErrorAction SilentlyContinue | Where-Object { Test-Path (Join-Path $_.FullName 'msedgewebview2.exe') } |
        Sort-Object { [version]$_.Name } -Descending | ForEach-Object { $_.Name })
    if (-not $onDisk.Count) { throw "registered $pv, and no runtime folder under $app" }
    Set-ItemProperty $key -Name pv -Value $onDisk[0]
    $state = $key -replace '\\Clients\\', '\ClientState\'
    $cs = Get-ItemProperty $state -ErrorAction SilentlyContinue
    if ($cs) {
        foreach ($name in 'pv', 'EBWebView', 'UninstallString') {
            if ($cs.$name) { Set-ItemProperty $state -Name $name -Value ($cs.$name -replace [regex]::Escape($pv), $onDisk[0]) }
        }
    }
    $script:facts['envBefore'].webview2 = $onDisk[0]
    Warn-Step "run problem, not Kaarrot: registered WebView2 $pv was not on disk (the host updated it); re-pointed to $($onDisk[0])"
}

Invoke-Step -Id 'env.crash-dumps' -Area 'Environment' -Title 'Turn on crash dumps for Kaarrot processes' -Body {
    $root = 'HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps'
    foreach ($exe in 'kaarrot-gui.exe', 'kaarrotd.exe', 'kaarrot.exe', 'kaarrot-helper.exe', 'kaarrot-pool.exe') {
        $k = Join-Path $root $exe
        New-Item -Path $k -Force | Out-Null
        New-ItemProperty -Path $k -Name DumpFolder -Value $dirs.dumps -PropertyType ExpandString -Force | Out-Null
        New-ItemProperty -Path $k -Name DumpType -Value 1 -PropertyType DWord -Force | Out-Null
        New-ItemProperty -Path $k -Name DumpCount -Value 5 -PropertyType DWord -Force | Out-Null
    }
    "mini-dumps go to dumps/"
}

if ($Mode -eq 'Auto') {
    Invoke-Step -Id 'env.uac' -Area 'Environment' -Title 'Let elevation requests through without a prompt (unattended run)' -Body {
        Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' -Name ConsentPromptBehaviorAdmin -Value 0
        'ConsentPromptBehaviorAdmin = 0'
    }
}

Invoke-Step -Id 'env.watcher' -Area 'Environment' -Title 'Start the process and dialog watcher' -Body {
    $m = Start-Watcher
    $script:facts['watcher'] = $true
    $m
}

if ($script:asUser) {
    Invoke-Step -Id 'env.as-user' -Area 'Environment' -Title 'Kaarrot can be run as a normal user, not elevated' -Expected 'Medium integrity, as when started from the Start menu' -Body {
        $r = Invoke-AsUser -Exe (Join-Path $env:SystemRoot 'System32\whoami.exe') -Arguments @('/groups') -Name 'whoami-as-user' -TimeoutSec 60
        if ($r.Out -notmatch 'Medium Mandatory Level') {
            $script:asUser = $false
            Warn-Step "this machine's account has no non-administrator token (Windows Sandbox's never does), so Kaarrot runs as administrator here and elevation prompts cannot be tested; use a VM for that"
        }
        'medium integrity'
    }
}

Invoke-Step -Id 'env.network' -Area 'Environment' -Title 'Internet reachable from this machine' -Expected 'DNS and HTTPS work for the download hosts' -Body {
    $targets = 'www.apachelounge.com', 'downloads.php.net', 'dev.mysql.com', 'nginx.org', 'github.com'
    $bad = @()
    foreach ($h in $targets) {
        try { [void][Net.Dns]::GetHostAddresses($h) } catch { $bad += "$h (DNS lookup failed)"; continue }
        if ((Get-HttpStatus "https://$h/") -eq '000') { $bad += "$h (no HTTPS connection)" }
    }
    if ($bad.Count -eq $targets.Count) {
        $why = "no direct internet from inside this machine (a VPN on the host with DNS-leak protection or a kill switch blocks the sandbox's DNS)"
        if (-not $ProxyPort) { throw "$why, and no host proxy was offered, so every download will fail. Not a Kaarrot bug. Unreachable: $($bad -join '; ')" }
        $gateway = @(Get-NetRoute -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue | Sort-Object RouteMetric | ForEach-Object { $_.NextHop })
        $candidates = @(@($ProxyHost) + $gateway | Where-Object { $_ -and $_ -ne '0.0.0.0' } | Select-Object -Unique)
        $proxy = $null
        $tried = @()
        foreach ($c in $candidates) {
            $code = Get-HttpStatus 'https://github.com/' -Proxy "${c}:$ProxyPort"
            $tried += "${c}:$ProxyPort -> $code"
            if ("$code" -match '^[23]\d\d$') { $proxy = "${c}:$ProxyPort"; break }
        }
        if (-not $proxy) {
            $diag = @('--- ipconfig /all') + @(& ipconfig.exe /all) + @('--- route print -4') + @(& route.exe print -4)
            foreach ($c in $candidates) {
                $t = Test-NetConnection -ComputerName $c -Port $ProxyPort -WarningAction SilentlyContinue -ErrorAction SilentlyContinue
                $diag += "--- TCP ${c}:$ProxyPort -> reachable=$($t.TcpTestSucceeded) ping=$($t.PingSucceeded) via $($t.InterfaceAlias) from $($t.SourceAddress.IPAddress)"
            }
            $diagFile = Join-Path $dirs.cli 'network-diagnostics.txt'
            $diag | Set-Content -Path $diagFile -Encoding UTF8
            Add-Evidence $diagFile
            throw "$why, and the host's proxy could not be reached either (tried $($tried -join '; ')). Not a Kaarrot bug: check the firewall rule for the proxy on the host. Unreachable: $($bad -join '; ')"
        }
        $inet = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings'
        Set-ItemProperty $inet -Name ProxyServer -Value $proxy
        Set-ItemProperty $inet -Name ProxyOverride -Value '<local>;localhost;127.0.0.1;*.localhost;*.test'
        Set-ItemProperty $inet -Name ProxyEnable -Value 1 -Type DWord
        $script:facts['network'] = $true
        $script:facts['proxy'] = $proxy
        Warn-Step "$why; downloads go through the host's proxy at $proxy, set as Windows' proxy, which also exercises Kaarrot's proxy support"
    }
    $script:facts['network'] = $true
    if ($bad.Count -gt 0) { Warn-Step "some download hosts are unreachable: $($bad -join '; ')" }
    "$($targets.Count) download hosts reachable"
}

Invoke-Step -Id 'install.run' -Area 'Installer' -Title 'Run the installer silently' -Expected 'exit code 0' -Body {
    $installer = @(Get-ChildItem $InDir -Filter '*-setup.exe' -File | Where-Object { $_.Name -notlike 'Kaarrot-CLI*' } | Sort-Object LastWriteTime -Descending)
    if ($installer.Count -eq 0) { throw "no *-setup.exe in $InDir" }
    $exe = $installer[0].FullName
    $script:facts['appInstaller'] = $exe
    $script:facts['installerName'] = $installer[0].Name
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $exe -ArgumentList '/S' -PassThru
    $null = $p.Handle
    if (-not $p.WaitForExit(900000)) { throw 'the installer did not finish within 15 minutes' }
    $sw.Stop()
    $script:metrics['installSeconds'] = [math]::Round($sw.Elapsed.TotalSeconds, 1)
    if ($p.ExitCode -ne 0) { throw "installer exit code $($p.ExitCode)" }
    "$($installer[0].Name) installed in $($script:metrics['installSeconds']) s"
}

Invoke-Step -Id 'install.registered' -Area 'Installer' -Title 'Installed and registered with Windows' -Expected 'an Apps & features entry and the executables in its folder' -Body {
    $entry = Get-UninstallEntry
    if (-not $entry) { throw 'no "Kaarrot" uninstall entry in the registry' }
    $dir = $null
    if ($entry.PSObject.Properties['InstallLocation'] -and $entry.InstallLocation) { $dir = $entry.InstallLocation.Trim('"') }
    if (-not $dir -and $entry.UninstallString) { $dir = Split-Path ($entry.UninstallString.Trim('"') -replace '"\s.*$', '') }
    if (-not $dir -or -not (Test-Path $dir)) { throw "install folder not found ($dir)" }
    $script:facts['installDir'] = $dir
    $script:facts['uninstaller'] = ($entry.UninstallString.Trim() -replace '^"([^"]+)".*$', '$1')
    $missing = @('kaarrot-gui.exe', 'kaarrot.exe', 'kaarrotd.exe', 'kaarrot-helper.exe', 'kaarrot-pool.exe' |
        Where-Object { -not (Test-Path (Join-Path $dir $_)) })
    if ($missing.Count -gt 0) { throw "missing from ${dir}: $($missing -join ', ')" }
    $script:facts['installed'] = $true
    $script:facts['cli'] = Join-Path $dir 'kaarrot.exe'
    $script:facts['gui'] = Join-Path $dir 'kaarrot-gui.exe'
    $size = (Get-ChildItem $dir -Recurse -File | Measure-Object Length -Sum).Sum
    $script:metrics['installSizeMB'] = [math]::Round($size / 1MB, 1)
    "$dir ($($script:metrics['installSizeMB']) MB), version $($entry.DisplayVersion)"
}

Invoke-Step -Id 'install.vc-runtime' -Area 'Installer' -Title 'Visual C++ runtime present after install' -Expected 'VC++ 14.30+ (Apache and PHP need it)' -Needs 'installed' -Body {
    $v = Get-VcRuntime
    $before = $script:facts['envBefore'].vcRuntime
    if (-not $v) { throw 'the Visual C++ runtime is still missing - Apache and PHP will not start. Was the installer built with the release config (tauri:release), which bundles it?' }
    if (-not $before) { "installed by the installer: $v" } else { "already present: $v" }
}

Invoke-Step -Id 'install.hosts-task' -Area 'Installer' -Title 'Hosts-entry task registered' -Expected "\Kaarrot\Hosts entries ($env:USERNAME)" -Needs 'installed' -Body {
    $t = Get-ScheduledTask -TaskPath '\Kaarrot\' -ErrorAction SilentlyContinue | Where-Object { $_.TaskName -eq "Hosts entries ($env:USERNAME)" }
    if (-not $t) { Warn-Step 'not registered - every hosts change will ask for approval instead' }
    "registered, state $($t.State)"
}

Invoke-Step -Id 'install.path' -Area 'Installer' -Title 'kaarrot is on the user PATH' -Expected 'the install folder is listed, so a new terminal finds kaarrot' -Needs 'installed' -Body {
    $dir = $script:facts['installDir'].TrimEnd('\')
    $entries = @(([Environment]::GetEnvironmentVariable('Path', 'User') -split ';') | ForEach-Object { $_.Trim().TrimEnd('\') })
    if ($entries -notcontains $dir) { throw "$dir is not on the user PATH - typing kaarrot in a terminal will not find it" }
    $dir
}

Invoke-Step -Id 'install.shortcut' -Area 'Installer' -Title 'Start menu shortcut' -Needs 'installed' -Body {
    $lnk = @(Get-ChildItem "$env:ProgramData\Microsoft\Windows\Start Menu\Programs", "$env:APPDATA\Microsoft\Windows\Start Menu\Programs" -Recurse -Filter 'Kaarrot*.lnk' -ErrorAction SilentlyContinue)
    if ($lnk.Count -eq 0) { Warn-Step 'no Start menu shortcut found' }
    ($lnk | ForEach-Object { $_.FullName }) -join '; '
}

if ($Flow -eq 'Cli') {
    Invoke-Step -Id 'cli.version' -Area 'CLI' -Title 'kaarrot --version' -Needs 'installed' -Body {
        $r = Invoke-Kaarrot -Arguments @('--version') -Name 'version'
        if ($r.Code -ne 0) { throw "exit $($r.Code): $($r.Err)" }
        $r.Out
    }

    Invoke-Step -Id 'daemon.start' -Area 'Daemon' -Title 'Background service starts on first use' -Expected 'kaarrot ping answers' -Needs 'installed' -Body {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $r = Invoke-Kaarrot -Arguments @('ping') -Name 'ping' -TimeoutSec 60
        $sw.Stop()
        if ($r.Code -ne 0) { throw "ping failed (exit $($r.Code)): $($r.Err) $($r.Out)" }
        $script:metrics['daemonColdStartMs'] = [int]$sw.Elapsed.TotalMilliseconds
        $script:facts['daemon'] = $true
        "answered in $($script:metrics['daemonColdStartMs']) ms"
    }

    Invoke-Step -Id 'daemon.footprint' -Area 'Daemon' -Title 'Background service memory at idle' -Needs 'daemon' -Body {
        Start-Sleep -Seconds 3
        $p = Get-Process kaarrotd -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $p) { throw 'kaarrotd is not running after ping' }
        $script:metrics['daemonIdleMB'] = [math]::Round($p.WorkingSet64 / 1MB, 1)
        "$($script:metrics['daemonIdleMB']) MB working set"
    }

    Invoke-Step -Id 'doctor.fresh' -Area 'Doctor' -Title 'Doctor on a fresh install' -Needs 'daemon' -Body {
        $r = Invoke-Kaarrot -Arguments @('doctor') -Name 'doctor-fresh' -Json -TimeoutSec 120
        if (-not $r.Data) { throw "doctor printed no JSON (exit $($r.Code)): $($r.Err)" }
        $fails = @($r.Data | Where-Object { $_.severity -eq 'fail' })
        $warns = @($r.Data | Where-Object { $_.severity -eq 'warn' })
        "$(@($r.Data).Count) checks: $($fails.Count) fail, $($warns.Count) warn (before any binaries)"
    }

    $script:availableIds = @()
    Invoke-Step -Id 'binary.available' -Area 'Binaries' -Title 'List installable binaries' -Needs 'daemon' -Body {
        $r = Invoke-Kaarrot -Arguments @('binary', 'available') -Name 'binary-available' -Json -TimeoutSec 120
        if ($r.Code -ne 0 -or -not $r.Data) { throw "exit $($r.Code): $($r.Err)" }
        $ids = @()
        foreach ($b in @($r.Data)) {
            foreach ($field in 'name', 'id') {
                if ($b.PSObject.Properties[$field] -and $b.$field) { $ids += [string]$b.$field; break }
            }
        }
        $script:availableIds = $ids
        "$($ids.Count) available: $($ids -join ', ')"
    }

    $script:installedBinaries = @()
    foreach ($bin in $Binaries) {
        Invoke-Step -Id "binary.install.$bin" -Area 'Binaries' -Title "Download and install $bin" -Expected 'downloaded, verified, installed' -Needs 'daemon', 'network' -Body {
            if ($script:availableIds.Count -gt 0 -and $script:availableIds -notcontains $bin) { Skip-Step "$bin is not in the available list" }
            $sw = [Diagnostics.Stopwatch]::StartNew()
            $r = Invoke-Kaarrot -Arguments @('binary', 'install', $bin) -Name "binary-install-$bin" -TimeoutSec 1800
            $sw.Stop()
            if ($r.Code -ne 0) { throw "exit $($r.Code): $($r.Err) $($r.Out)" }
            $script:installedBinaries += $bin
            $script:facts["bin:$bin"] = $true
            $script:metrics[('install_{0}_s' -f $bin)] = [math]::Round($sw.Elapsed.TotalSeconds, 1)
            "$([math]::Round($sw.Elapsed.TotalSeconds, 1)) s"
        }
    }
    $phpBin = @($script:installedBinaries | Where-Object { $_ -like 'php-*' } | Select-Object -First 1)
    if ($phpBin.Count -gt 0) { $script:facts['php'] = $phpBin[0].Substring(4) }
    if (($script:facts['bin:apache'] -or $script:facts['bin:nginx']) -and $script:facts['php']) { $script:facts['webstack'] = $true }

    Invoke-Step -Id 'services.start-all' -Area 'Services' -Title 'Start every service' -Expected 'each installed service reports running' -Needs 'daemon', 'webstack' -Body {
        $r = Invoke-Kaarrot -Arguments @('start-all') -Name 'start-all' -TimeoutSec 300
        $s = Invoke-Kaarrot -Arguments @('status') -Name 'status-after-start' -Json -TimeoutSec 60
        if (-not $s.Data) { throw "status printed no JSON; start-all exit $($r.Code): $($r.Err)" }
        $rows = @($s.Data)
        $notRunning = @()
        foreach ($row in $rows) {
            if (($script:installedBinaries -contains $row.name) -and -not $row.running) {
                $notRunning += $(if ($row.conflict) { "$($row.name) (port held by another program)" } else { $row.name })
            }
        }
        $script:facts['services'] = $true
        if ($r.Code -ne 0 -or $notRunning.Count -gt 0) { throw "start-all exit $($r.Code); not running: $($notRunning -join ', ') $($r.Err)" }
        "$($rows.Count) services listed, all installed ones running"
    }

    Test-ServicePorts

    $script:siteHost = "$SiteName.test"
    Invoke-Step -Id 'site.add' -Area 'Sites' -Title "Create $($script:siteHost) with HTTPS" -Expected 'created; hosts entry written with no prompt' -Needs 'services', 'php' -Body {
        $r = Invoke-Kaarrot -Arguments @('site', 'add', $SiteName, '--php', $script:facts['php'], '--ssl') -Name 'site-add' -TimeoutSec 300
        if ($r.Code -ne 0) { throw "exit $($r.Code): $($r.Err) $($r.Out)" }
        $script:facts['site'] = $true
        $ls = Invoke-Kaarrot -Arguments @('site', 'ls') -Name 'site-ls' -Json
        $row = @($ls.Data | Where-Object { $_.name -eq $SiteName }) | Select-Object -First 1
        if ($row) {
            $script:facts['siteDocroot'] = $(if (-not $row.public_dir) { $row.root_path } elseif ([IO.Path]::IsPathRooted($row.public_dir)) { $row.public_dir } else { Join-Path $row.root_path $row.public_dir })
        }
        $r.Out
    }

    Test-Site

    Invoke-Step -Id 'db.create' -Area 'Database' -Title 'Create and list a database' -Needs 'services', 'bin:mysql' -Body {
        $r = Invoke-Kaarrot -Arguments @('db', 'create', 'fm_probe') -Name 'db-create' -TimeoutSec 120
        if ($r.Code -ne 0) { throw "create exit $($r.Code): $($r.Err)" }
        $ls = Invoke-Kaarrot -Arguments @('db', 'ls') -Name 'db-ls' -TimeoutSec 60
        if ($ls.Out -notmatch 'fm_probe') { throw 'fm_probe not in db ls' }
        'fm_probe created'
    }

}

if ($Mode -eq 'Auto' -and -not $NoGui) {
    Invoke-Step -Id 'gui.launch' -Area 'GUI' -Title 'Window opens' -Expected 'a visible Kaarrot window within 30 s' -Needs 'installed' -Body {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $proc = Start-Gui
        if (-not $proc) { throw 'kaarrot-gui.exe did not start' }
        $shown = Wait-Until -TimeoutSec 30 -Condition {
            @(Get-Process kaarrot-gui -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero }).Count -gt 0
        }
        $sw.Stop()
        if (-not $shown) {
            if (-not (Get-Process kaarrot-gui -ErrorAction SilentlyContinue)) { throw 'the window process exited before showing a window' }
            throw 'kaarrot-gui.exe is running but showed no window within 30 s'
        }
        $script:metrics['guiWindowMs'] = [int]$sw.Elapsed.TotalMilliseconds
        $script:facts['guiWindow'] = $true
        "window up in $($script:metrics['guiWindowMs']) ms"
    }

    if ($Flow -eq 'Gui') {
        Invoke-Step -Id 'daemon.by-gui' -Area 'Daemon' -Title 'The window starts the background service' -Expected 'kaarrotd running within 30 s of the window opening' -Needs 'guiWindow' -Body {
            if (-not (Wait-Until -TimeoutSec 30 -Condition { Get-Process kaarrotd -ErrorAction SilentlyContinue })) { throw 'kaarrotd is not running 30 s after the window opened' }
            $script:facts['daemon'] = $true
            Start-Sleep -Seconds 3
            $d = Get-Process kaarrotd -ErrorAction SilentlyContinue | Select-Object -First 1
            $script:metrics['daemonIdleMB'] = [math]::Round($d.WorkingSet64 / 1MB, 1)
            "running, $($script:metrics['daemonIdleMB']) MB"
        }
    }

    Invoke-Step -Id 'env.devtools' -Area 'Environment' -Title 'The tour can attach to the window' -Expected 'the DevTools port answers' -Needs 'guiWindow' -Body {
        $ok = Wait-Until -TimeoutSec 60 -Condition {
            try {
                $j = Invoke-RestMethod -UseBasicParsing "http://127.0.0.1:$guiPort/json" -TimeoutSec 2
                return @($j | Where-Object { $_.type -eq 'page' }).Count -gt 0
            } catch { return $false }
        }
        if (-not $ok) {
            Save-GuiDiagnostics
            throw 'the window is up but its DevTools port never answered, so the tour cannot drive it (see cli/gui-launch-diagnostics.txt)'
        }
        $script:facts['guiUp'] = $true
        'attached'
    }

    Invoke-Step -Id 'gui.fits' -Area 'GUI' -Title 'Window fits the screen' -Expected 'the whole window inside the work area' -Needs 'guiWindow' -Body {
        Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
        $p = Get-Process kaarrot-gui -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero } | Select-Object -First 1
        if (-not $p) { Skip-Step 'no window to measure' }
        $r = [System.Windows.Automation.AutomationElement]::FromHandle($p.MainWindowHandle).Current.BoundingRectangle
        $wa = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
        $msg = "window $([int]$r.Width)x$([int]$r.Height) at $([int]$r.X),$([int]$r.Y); work area $($wa.Width)x$($wa.Height)"
        if ($r.X -lt $wa.Left -or $r.Y -lt $wa.Top -or ($r.X + $r.Width) -gt ($wa.Right + 1) -or ($r.Y + $r.Height) -gt ($wa.Bottom + 1)) {
            Warn-Step "$msg - part of the window is off screen at this screen size"
        }
        $msg
    }

    if ($Flow -eq 'Gui') {
        $script:siteHost = "$SiteName.test"
        $flowOut = Join-Path $OutDir 'gui'
        Invoke-Step -Id 'gui.flow' -Area 'GUI' -Title 'First use in the window: setup wizard, Trust, Start all, New project' -Needs 'guiUp' -Body {
            $node = $NodeExe
            if (-not $node -or -not (Test-Path $node)) { Skip-Step 'no node.exe mapped into the machine (the host launcher maps its own)' }
            $a = @("`"$(Join-Path $PSScriptRoot 'gui-flow.mjs')`"", "`"$flowOut`"", $guiPort, "--project=$SiteName")
            if ($WizardPick) { $a += "--pick=$WizardPick" }
            $r = Invoke-Exe -Exe $node -Arguments $a -Name 'gui-flow' -TimeoutSec 5400
            $file = Join-Path $flowOut 'gui-flow.json'
            if (-not (Test-Path $file)) { throw "the flow wrote no gui-flow.json (exit $($r.Code)): $($r.Err)" }
            Add-Evidence $file
            $script:flowRun = Get-Content $file -Raw -Encoding UTF8 | ConvertFrom-Json
            "$(@($script:flowRun.steps).Count) steps, each listed as gui.flow.*"
        }
        if ($script:flowRun) {
            $areas = @{ 'launch' = 'GUI'; 'services.start' = 'Services'; 'project.create' = 'Sites' }
            foreach ($st in @($script:flowRun.steps)) {
                $area = $(if ($areas.ContainsKey($st.id)) { $areas[$st.id] } else { 'Setup wizard' })
                Add-Result -Id "gui.flow.$($st.id)" -Area $area -Title $st.title -Status $st.status -Message $st.message `
                    -Seconds ([math]::Round($st.ms / 1000, 1)) -Evidence @($st.shots | Where-Object { $_ } | ForEach-Object { Join-Path $flowOut $_ })
            }
            $done = @{}
            foreach ($st in @($script:flowRun.steps)) { $done[$st.id] = ($st.status -eq 'PASS' -or $st.status -eq 'WARN') }
            if ($script:flowRun.wizard -and $script:flowRun.wizard.components) {
                foreach ($c in $script:flowRun.wizard.components.PSObject.Properties) {
                    if ($c.Value.state -eq 'installed') {
                        $script:facts["bin:$($c.Name)"] = $true
                        if ($c.Name -like 'php-*' -and -not $script:facts['php']) { $script:facts['php'] = $c.Name.Substring(4) }
                        $script:metrics[('wizard_{0}_s' -f $c.Name)] = $c.Value.seconds
                    }
                }
            }
            if ($done['wizard.trust']) { $script:facts['caTrustClicked'] = $true }
            if ($done['services.start']) { $script:facts['services'] = $true }
            if ($done['project.create'] -and $script:flowRun.project) {
                $script:facts['site'] = $true
                if ($script:flowRun.project.domain) { $script:siteHost = $script:flowRun.project.domain }
                $folder = $script:flowRun.project.folder
                if ($folder) {
                    $script:facts['siteDocroot'] = $(if (Test-Path (Join-Path $folder 'public')) { Join-Path $folder 'public' } else { $folder })
                }
                if ($script:flowRun.project.seconds) { $script:metrics['projectCreateSeconds'] = $script:flowRun.project.seconds }
            }
        }
        Test-ServicePorts
        Test-Site
    }

    Invoke-Step -Id 'gui.tour' -Area 'GUI' -Title 'Visit every screen, and trust the CA from the SSL screen' -Expected 'each screen renders; no uncaught errors; Trust succeeds' -Needs 'guiUp' -Body {
        $node = $NodeExe
        if (-not $node -or -not (Test-Path $node)) { Skip-Step 'no node.exe mapped into the machine (the host launcher maps its own)' }
        $guiOut = Join-Path $OutDir 'gui'
        $r = Invoke-Exe -Exe $node -Arguments @("`"$(Join-Path $PSScriptRoot 'gui-tour.mjs')`"", "`"$guiOut`"", $guiPort, '--trust-ca') -Name 'gui-tour' -TimeoutSec 600
        $summary = Join-Path $guiOut 'gui.json'
        if (-not (Test-Path $summary)) { throw "the tour wrote no gui.json (exit $($r.Code)): $($r.Err)" }
        Add-Evidence $summary
        $g = Get-Content $summary -Raw | ConvertFrom-Json
        foreach ($s in @($g.screens)) { if ($s.shot) { Add-Evidence (Join-Path $guiOut $s.shot) } }
        if ($g.trustCa -and $g.trustCa.clicked) { $script:facts['caTrustClicked'] = $true }
        $broken = @($g.screens | Where-Object { -not $_.ok })
        $exceptions = @($g.exceptions)
        $consoleErrors = @($g.console | Where-Object { $_.level -eq 'error' })
        if ($broken.Count -gt 0 -or $exceptions.Count -gt 0) {
            throw ("screens with problems: " + (($broken | ForEach-Object { "$($_.id) ($($_.problem))" }) -join ', ') + "; uncaught exceptions: $($exceptions.Count)")
        }
        $trust = ''
        if ($g.trustCa) { $trust = "; Trust: $(if ($g.trustCa.trusted) { 'trusted' } else { 'NOT trusted - ' + $g.trustCa.note })" }
        if ($g.trustCa -and -not $g.trustCa.trusted) { throw "$(@($g.screens).Count) screens ok$trust" }
        if ($consoleErrors.Count -gt 0) { Warn-Step "$(@($g.screens).Count) screens ok; $($consoleErrors.Count) console errors (see gui/gui.json)$trust" }
        "$(@($g.screens).Count) screens ok$trust"
    }

    if ($Flow -eq 'Gui' -and -not $NoFeatures) {
        foreach ($bin in 'php-8.3', 'node-22') {
            Invoke-Step -Id "binary.extra.$bin" -Area 'Binaries' -Title "Add $bin beside the wizard's choice" -Expected 'installed' -Needs 'daemon', 'network' -Body {
                $r = Invoke-Kaarrot -Arguments @('binary', 'install', $bin) -Name "binary-extra-$bin" -TimeoutSec 1800
                if ($r.Code -ne 0) { throw "exit $($r.Code): $($r.Err) $($r.Out)" }
                'installed'
            }
        }
        $featOut = Join-Path $OutDir 'gui'
        Invoke-Step -Id 'gui.features' -Area 'GUI' -Title 'Every feature in the window: a project of every kind, services, PHP, Node, databases, SSL, mail, debug, watcher, logs, doctor, settings' -Needs 'guiUp', 'site' -Body {
            $node = $NodeExe
            if (-not $node -or -not (Test-Path $node)) { Skip-Step 'no node.exe mapped into the machine' }
            $folder = Split-Path $script:facts['siteDocroot']
            if ((Split-Path $script:facts['siteDocroot'] -Leaf) -eq 'public') { $folder = Split-Path $folder }
            $a = @("`"$(Join-Path $PSScriptRoot 'gui-features.mjs')`"", "`"$featOut`"", $guiPort, "`"--root=$folder`"", "--base=$SiteName")
            $r = Invoke-Exe -Exe $node -Arguments $a -Name 'gui-features' -TimeoutSec 10800
            $file = Join-Path $featOut 'gui-features.json'
            if (-not (Test-Path $file)) { throw "the feature tour wrote no gui-features.json (exit $($r.Code)): $($r.Err)" }
            Add-Evidence $file
            $script:features = Get-Content $file -Raw -Encoding UTF8 | ConvertFrom-Json
            "$(@($script:features.steps).Count) steps, each listed as feat.*; $(@($script:features.projects).Count) projects to check from outside"
        }
        if ($script:features) {
            foreach ($st in @($script:features.steps)) {
                Add-Result -Id "feat.$($st.id)" -Area $st.section -Title $st.title -Status $st.status -Message $st.message `
                    -Seconds ([math]::Round($st.ms / 1000, 1)) -Evidence @($st.shots | Where-Object { $_ } | ForEach-Object { Join-Path $featOut $_ })
            }
            foreach ($p in @($script:features.projects)) {
                $scheme = $(if ($p.ssl) { 'https' } else { 'http' })
                $url = "${scheme}://$($p.domain)/"
                Invoke-Step -Id "site.app.$($p.name)" -Area 'Sites' -Title "$($p.template) project answers at $url" -Expected "HTTP 200 (after redirects) and a page that says $($p.marker)" -Body {
                    $body = Join-Path $dirs.cli "app-$($p.name).html"
                    $res = Get-CurlResult $url -Extra @('-L', '--max-redirs', '5', '--ssl-no-revoke') -BodyFile $body
                    Add-Evidence $body
                    if ($res.Code -ne '200') { throw "HTTP $($res.Code) $($res.Error)" }
                    $text = Get-Content $body -Raw -ErrorAction SilentlyContinue
                    if ($text -notmatch [regex]::Escape($p.marker)) { throw "HTTP 200, but the page does not mention $($p.marker): $(($text -replace '\s+', ' ').Substring(0, [Math]::Min(200, $text.Length)))" }
                    "HTTP 200, $($p.marker) page"
                }
            }
        }
    }

    if ($Flow -eq 'Gui' -and -not $NoFeatures) {
        Invoke-Step -Id 'gui.chaos' -Area 'Chaos' -Title "$ChaosActions random user actions in the window" -Expected 'no crash, error screen or uncaught error' -Needs 'guiUp' -Body {
            $node = $NodeExe
            if (-not $node -or -not (Test-Path $node)) { Skip-Step 'no node.exe' }
            $r = Invoke-Exe -Exe $node -Arguments @("`"$(Join-Path $PSScriptRoot 'gui-chaos.mjs')`"", "`"$(Join-Path $OutDir 'gui')`"", $guiPort, "--actions=$ChaosActions") -Name 'gui-chaos' -TimeoutSec 14400
            $file = Join-Path $OutDir 'gui\gui-chaos.json'
            if (-not (Test-Path $file)) { throw "no gui-chaos.json (exit $($r.Code)): $($r.Err)" }
            Add-Evidence $file
            $c = Get-Content $file -Raw | ConvertFrom-Json
            if (@($c.problems).Count) { throw "$(@($c.problems).Count) problems in $($c.actions) actions (seed $($c.seed)); first: $($c.problems[0].issues -join ' | ')" }
            if (@($c.stuck).Count) { Warn-Step "$($c.actions) actions, no crash (seed $($c.seed)); $(@($c.stuck).Count) dialogs would not close: $((@($c.stuck) | ForEach-Object { $_.title } | Select-Object -Unique) -join ', ')" }
            "$($c.actions) actions in $($c.seconds) s, no problems (seed $($c.seed)); $($c.consoleErrors) console errors"
        }
        Invoke-Step -Id 'stress.start-all' -Area 'Stress' -Title 'Start all from the command line before the stress phase' -Expected 'returns within 5 minutes' -Needs 'daemon' -Body {
            $sw = [Diagnostics.Stopwatch]::StartNew()
            $r = Invoke-Kaarrot -Arguments @('start-all') -Name 'start-all-before-stress' -TimeoutSec 300
            if ($r.Code -ne 0) { Warn-Step "exit $($r.Code) after $([int]$sw.Elapsed.TotalSeconds) s: $($r.Err) $($r.Out)" }
            "done in $([int]$sw.Elapsed.TotalSeconds) s"
        }
        Invoke-StressPhase
    }

    Test-SiteHttps

    Add-Type -Namespace FreshMachineWin -Name Wins -MemberDefinition @'
public delegate bool EnumProc(System.IntPtr h, System.IntPtr l);
[DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, System.IntPtr l);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint pid);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(System.IntPtr h, System.Text.StringBuilder s, int max);
[DllImport("user32.dll")] public static extern bool GetWindowRect(System.IntPtr h, int[] r);
public static System.Collections.Generic.List<string> Visible(uint[] pids) {
    var found = new System.Collections.Generic.List<string>();
    EnumWindows((h, l) => {
        uint pid; GetWindowThreadProcessId(h, out pid);
        if (System.Array.IndexOf(pids, pid) < 0 || !IsWindowVisible(h)) return true;
        var s = new System.Text.StringBuilder(256); GetWindowTextW(h, s, 256);
        var r = new int[4]; GetWindowRect(h, r);
        found.Add(s.ToString() + "|" + (r[2] - r[0]) + "x" + (r[3] - r[1]));
        return true;
    }, System.IntPtr.Zero);
    return found;
}
'@
    function Get-GuiWindows {
        $pids = [uint32[]]@(Get-Process kaarrot-gui -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
        if (-not $pids.Count) { return @() }
        @([FreshMachineWin.Wins]::Visible($pids))
    }
    function Test-GuiShown {
        foreach ($w in Get-GuiWindows) {
            $title, $size = $w -split '\|'
            $width, $height = $size -split 'x'
            if ($title -eq 'Kaarrot' -and [int]$width -gt 300 -and [int]$height -gt 200) { return $true }
        }
        return $false
    }

    Invoke-Step -Id 'gui.close' -Area 'GUI' -Title 'Close the window: it hides to the tray' -Expected 'window hidden, Kaarrot still running in the tray' -Needs 'installed' -Body {
        $p = Get-Process kaarrot-gui -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero } | Select-Object -First 1
        if (-not $p) { Skip-Step 'no window open' }
        [void]$p.CloseMainWindow()
        $hidden = Wait-Until -TimeoutSec 10 -Condition { -not (Test-GuiShown) }
        $alive = [bool](Get-Process -Id $p.Id -ErrorAction SilentlyContinue)
        if ($Flow -ne 'Gui') { Get-Process kaarrot-gui -ErrorAction SilentlyContinue | Stop-Process -Force }
        if (-not $hidden) { throw "the window stayed on screen after Close (visible windows: $((Get-GuiWindows) -join '; '))" }
        if (-not $alive) { throw 'closing the window quit Kaarrot instead of hiding it to the tray' }
        if ($alive) { $script:facts['inTray'] = $true }
        'hidden to the tray, still running'
    }

    if ($Flow -eq 'Gui') {
        $script:trayReady = $false
        try { . (Join-Path $PSScriptRoot 'Tray.ps1'); $script:trayReady = $true } catch { Write-Progress2 "tray helpers did not load: $($_.Exception.Message)" }
        $hideWindow = {
            $w = Get-Process kaarrot-gui -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero } | Select-Object -First 1
            if ($w) { [void]$w.CloseMainWindow() }
            [void](Wait-Until -TimeoutSec 10 -Condition { -not (Test-GuiShown) })
        }
        $shownAgain = { Wait-Until -TimeoutSec 15 -Condition { (Test-GuiShown) } }

        Invoke-Step -Id 'tray.icon' -Area 'Tray' -Title 'Kaarrot has an icon in the notification area' -Expected 'an icon named Kaarrot, on the taskbar or under Show hidden icons' -Needs 'inTray' -Body {
            if (-not $script:trayReady) { throw 'the UI Automation helpers did not load' }
            $f = Find-TrayIcon 'Kaarrot'
            Close-TrayMenu
            if (-not $f) { throw 'no Kaarrot icon on the taskbar or under Show hidden icons, so a hidden window cannot be brought back' }
            $script:facts['trayIcon'] = $true
            "found ($($f.Where)): '$($f.Icon.Current.Name)'"
        }

        Invoke-Step -Id 'tray.left-click' -Area 'Tray' -Title 'Left-click the tray icon: the hidden window comes back' -Expected 'the same window visible again' -Needs 'trayIcon' -Body {
            $f = Find-TrayIcon 'Kaarrot'
            if (-not $f) { throw 'the icon went away' }
            Invoke-MouseClick $f.Icon
            $back = & $shownAgain
            Close-TrayMenu
            if (-not $back) { throw 'left-clicking the icon did not bring the window back' }
            & $hideWindow
            'the window came back; hidden again'
        }

        Invoke-Step -Id 'tray.menu' -Area 'Tray' -Title 'Right-click the tray icon: the menu has every item; Open projects shows the window' -Expected 'Show Kaarrot, Start all services, Open projects, Quit Kaarrot, Quit and stop services' -Needs 'trayIcon' -Body {
            $m = Open-TrayMenu 'Kaarrot'
            $names = @($m.Items | ForEach-Object { $_.Current.Name })
            $missing = @('Show Kaarrot', 'Start all services', 'Open projects', 'Quit Kaarrot', 'Quit and stop services' | Where-Object { $names -notcontains $_ })
            if ($missing.Count) { Close-TrayMenu; throw "the menu lacks: $($missing -join ', ') (it has: $($names -join ', '))" }
            Select-TrayMenuItem $m 'Open projects'
            $back = & $shownAgain
            if (-not $back) { throw 'Open projects did not bring the window back' }
            & $hideWindow
            "items: $($names -join ', '); Open projects showed the window"
        }

        Invoke-Step -Id 'tray.start-all' -Area 'Tray' -Title 'Tray > Start all services brings a stopped Apache back' -Expected 'Apache listening on :80 again within 90 s' -Needs 'trayIcon', 'services' -Body {
            [void](Invoke-Kaarrot -Arguments @('stop', 'apache') -Name 'tray-stop-apache' -TimeoutSec 120)
            $down = Wait-Until -TimeoutSec 30 -Condition { -not (Get-NetTCPConnection -LocalPort 80 -State Listen -ErrorAction SilentlyContinue) }
            if (-not $down) { Skip-Step 'could not stop Apache first, so Start all would prove nothing' }
            $m = Open-TrayMenu 'Kaarrot'
            Select-TrayMenuItem $m 'Start all services'
            $up = Wait-Until -TimeoutSec 90 -Condition { [bool](Get-NetTCPConnection -LocalPort 80 -State Listen -ErrorAction SilentlyContinue) }
            $shown = (Test-GuiShown)
            & $hideWindow
            if (-not $up) { throw 'Apache was not listening on :80 90 s after Tray > Start all services' }
            "Apache back on :80; the window $(if ($shown) { 'showed' } else { 'did NOT show' }) as well"
        }

        Invoke-Step -Id 'gui.reopen' -Area 'GUI' -Title 'Open Kaarrot again from Start: the same window comes back' -Expected 'one kaarrot-gui process, its window visible again' -Needs 'inTray' -Body {
            $first = @(Get-Process kaarrot-gui -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
            [void](Start-Gui)
            $shown = Wait-Until -TimeoutSec 15 -Condition { (Test-GuiShown) }
            [void](Wait-Until -TimeoutSec 15 -Condition { @(Get-Process kaarrot-gui -ErrorAction SilentlyContinue).Count -eq 1 })
            $now = @(Get-Process kaarrot-gui -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
            if (-not $shown) { throw "the window did not come back (processes before: $($first -join ','), after: $($now -join ','))" }
            if ($now.Count -ne 1) { throw "$($now.Count) kaarrot-gui processes after reopening: a second instance stayed" }
            $script:facts['reopened'] = $true
            'the same window is back, still one process'
        }

        Invoke-Step -Id 'gui.quit' -Area 'GUI' -Title 'Tray > Quit and stop services: everything stops' -Expected 'no Kaarrot window, background service or server left running' -Needs 'reopened' -Body {
            $via = 'the tray menu'
            if ($script:facts['trayIcon']) {
                $m = Open-TrayMenu 'Kaarrot'
                Select-TrayMenuItem $m 'Quit and stop services'
            } else {
                $via = "the window's tray popover"
                $node = $NodeExe
                if (-not $node -or -not (Test-Path $node)) { Skip-Step 'no tray icon and no node.exe mapped into the machine' }
                [void](Invoke-Exe -Exe $node -Arguments @("`"$(Join-Path $PSScriptRoot 'gui-features.mjs')`"", "`"$(Join-Path $OutDir 'gui')`"", $guiPort, '--only=quit') -Name 'gui-quit' -TimeoutSec 120)
            }
            $pattern = '^(kaarrot-gui|kaarrotd|kaarrot-pool|httpd|nginx|mysqld|mariadbd|redis-server|php-cgi)$'
            $gone = Wait-Until -TimeoutSec 60 -Condition {
                $script:left = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match $pattern } | ForEach-Object { $_.ProcessName } | Select-Object -Unique)
                return $script:left.Count -eq 0
            }
            if (-not $gone) { throw "still running a minute after Quit and stop services: $($script:left -join ', ')" }
            "the window, the background service and every server stopped (via $via)"
        }
    }

    Get-Process kaarrot-gui -ErrorAction SilentlyContinue | Stop-Process -Force
    foreach ($hive in 'HKLM', 'HKCU') {
        Remove-ItemProperty "${hive}:\Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments" -Name 'kaarrot-gui.exe' -ErrorAction SilentlyContinue
    }
}

if ($Mode -eq 'Manual') {
    Invoke-Step -Id 'manual.handover' -Area 'Manual' -Title 'Hand the machine to the tester' -Needs 'installed' -Body {
        $capture = Join-Path $PSScriptRoot 'Capture-KaarrotBug.ps1'
        $shell = New-Object -ComObject WScript.Shell
        $lnk = $shell.CreateShortcut((Join-Path ([Environment]::GetFolderPath('Desktop')) 'Capture Kaarrot bug.lnk'))
        $lnk.TargetPath = 'powershell.exe'
        $lnk.Arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$capture`" -OutDir `"$($dirs.bugs)`""
        $lnk.IconLocation = "$($script:facts['gui']),0"
        $lnk.WindowStyle = 7
        $lnk.Save()
        [void](Start-Gui)
        "Kaarrot is open; bugs captured from the desktop shortcut land in bugs/ on the host"
    }
    Stop-Watcher
    Write-Progress2 'Manual mode: suite finished; the machine is yours.'
    @{ finished = (Get-Date).ToString('o'); mode = 'Manual' } | ConvertTo-Json | Set-Content (Join-Path $OutDir 'done.json') -Encoding UTF8
    exit 0
}

if (-not ($Mode -eq 'Auto' -and -not $NoGui)) { Test-SiteHttps }

if ($Flow -eq 'Cli') {
    Invoke-Step -Id 'doctor.after' -Area 'Doctor' -Title 'Doctor after setup' -Expected 'no failing checks' -Needs 'services' -Body {
        $r = Invoke-Kaarrot -Arguments @('doctor') -Name 'doctor-after' -Json -TimeoutSec 120
        if (-not $r.Data) { throw "doctor printed no JSON (exit $($r.Code)): $($r.Err)" }
        $fails = @($r.Data | Where-Object { $_.severity -eq 'fail' })
        $warns = @($r.Data | Where-Object { $_.severity -eq 'warn' })
        if ($fails.Count -gt 0) { throw ('failing: ' + (($fails | ForEach-Object { "$($_.code): $($_.title)" }) -join '; ')) }
        if ($warns.Count -gt 0) { Warn-Step ('warnings: ' + (($warns | ForEach-Object { "$($_.code): $($_.title)" }) -join '; ')) }
        "$(@($r.Data).Count) checks, all ok"
    }
}

if ($Flow -eq 'Cli') {
    Invoke-Step -Id 'daemon.stop' -Area 'Daemon' -Title 'Stop the background service' -Expected 'every Kaarrot and service process gone' -Needs 'daemon' -Body {
        $r = Invoke-Kaarrot -Arguments @('daemon', 'stop') -Name 'daemon-stop' -TimeoutSec 90
        if ($r.Code -ne 0) { throw "exit $($r.Code): $($r.Err)" }
        $gone = Wait-Until -TimeoutSec 20 -Condition {
            $script:left = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match '^(kaarrotd|kaarrot-pool|httpd|nginx|mysqld|mariadbd|redis-server|mailpit|php-cgi)$' } | ForEach-Object { $_.ProcessName })
            return $script:left.Count -eq 0
        }
        if (-not $gone) { throw "still running after stop: $($script:left -join ', ')" }
        'all stopped'
    }
}

if (-not $NoUninstall) {
    Invoke-Step -Id 'uninstall.run' -Area 'Uninstaller' -Title 'Uninstall silently' -Expected 'registry entry and install folder gone' -Needs 'installed' -Body {
        $u = $script:facts['uninstaller']
        if (-not $u -or -not (Test-Path $u)) { throw "uninstaller not found ($u)" }
        $sw = [Diagnostics.Stopwatch]::StartNew()
        Start-Process -FilePath $u -ArgumentList '/S' | Out-Null
        $done = Wait-Until -TimeoutSec 240 -IntervalMs 1000 -Condition { -not (Get-UninstallEntry) }
        $sw.Stop()
        $script:metrics['uninstallSeconds'] = [math]::Round($sw.Elapsed.TotalSeconds, 1)
        if (-not $done) { throw 'the uninstall entry is still there after 4 minutes' }
        [void](Wait-Until -TimeoutSec 30 -Condition { -not (Test-Path (Join-Path $script:facts['installDir'] 'kaarrot.exe')) })
        $script:facts['uninstalled'] = $true
        "$($script:metrics['uninstallSeconds']) s"
    }

    Invoke-Step -Id 'uninstall.clean' -Area 'Uninstaller' -Title 'Nothing left behind outside the data folder' -Expected 'no files, processes, hosts lines, CA trust, task or PATH entry' -Needs 'uninstalled' -Body {
        $after = Get-EnvSnapshot 'after-uninstall'
        $left = @()
        if (Test-Path $script:facts['installDir']) {
            $files = @(Get-ChildItem $script:facts['installDir'] -Recurse -File -ErrorAction SilentlyContinue)
            if ($files.Count -gt 0) { $left += "$($files.Count) files in $($script:facts['installDir'])" }
        }
        if (@($after.kaarrotProcs).Count -gt 0) { $left += 'processes: ' + ($after.kaarrotProcs -join ', ') }
        $servers = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match '^(httpd|nginx|mysqld|mariadbd|postgres|redis-server|php-cgi)$' } | ForEach-Object { $_.ProcessName } | Select-Object -Unique)
        if ($servers.Count -gt 0) { $left += 'servers still running: ' + ($servers -join ', ') }
        if (@($after.hostsManaged).Count -gt 0) { $left += 'hosts lines: ' + ($after.hostsManaged -join ' | ') }
        if (@($after.kaarrotCa).Count -gt 0) { $left += 'CA still trusted: ' + (($after.kaarrotCa | ForEach-Object { $_.store }) -join ', ') }
        if (@($after.hostsTask).Count -gt 0) { $left += 'scheduled task: ' + ($after.hostsTask -join ', ') }
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        if ($userPath -match 'kaarrot') { $left += 'user PATH still has a Kaarrot entry' }
        $lnk = @(Get-ChildItem "$env:ProgramData\Microsoft\Windows\Start Menu\Programs", "$env:APPDATA\Microsoft\Windows\Start Menu\Programs" -Recurse -Filter 'Kaarrot*.lnk' -ErrorAction SilentlyContinue)
        if ($lnk.Count -gt 0) { $left += 'shortcuts: ' + (($lnk | ForEach-Object { $_.Name }) -join ', ') }
        if ($left.Count -gt 0) { throw ($left -join '; ') }
        $kept = ($after.dataDirs | ForEach-Object { "$($_.path) ($($_.sizeMB) MB)" }) -join '; '
        "clean; data kept by design: $(if ($kept) { $kept } else { 'none' })"
    }
}

$cliSetup = @(Get-ChildItem $InDir -Filter 'Kaarrot-CLI*-setup.exe' -File | Sort-Object LastWriteTime -Descending | Select-Object -First 1)
if ($cliSetup.Count -and -not $NoUninstall) {
    $cliName = 'Kaarrot CLI'
    $runSetup = {
        param([string] $exe, [int] $expect = 0)
        $p = Start-Process -FilePath $exe -ArgumentList '/S' -PassThru
        $null = $p.Handle
        if (-not $p.WaitForExit(600000)) { throw "$(Split-Path $exe -Leaf) did not finish within 10 minutes" }
        if ($p.ExitCode -ne $expect) { throw "$(Split-Path $exe -Leaf) exit code $($p.ExitCode), expected $expect" }
    }
    $userPathDirs = { @(([Environment]::GetEnvironmentVariable('Path', 'User') -split ';') | ForEach-Object { $_.Trim().TrimEnd('\') } | Where-Object { $_ }) }

    Invoke-Step -Id 'cli.install' -Area 'CLI setup' -Title 'Install the CLI-only setup silently' -Expected 'registered, four programs in its folder, folder on PATH' -Needs 'uninstalled' -Body {
        & $runSetup $cliSetup[0].FullName
        $entry = Get-UninstallEntry $cliName
        if (-not $entry) { throw "no `"$cliName`" uninstall entry in the registry" }
        $dir = $entry.InstallLocation.Trim('"').TrimEnd('\')
        $missing = @('kaarrot.exe', 'kaarrotd.exe', 'kaarrot-helper.exe', 'kaarrot-pool.exe', 'uninstall.exe' | Where-Object { -not (Test-Path (Join-Path $dir $_)) })
        if ($missing.Count) { throw "missing from ${dir}: $($missing -join ', ')" }
        if (Test-Path (Join-Path $dir 'kaarrot-gui.exe')) { throw 'the CLI setup installed the desktop app' }
        if ((& $userPathDirs) -notcontains $dir) { throw "$dir is not on the user PATH" }
        if (-not (Get-VcRuntime)) { throw 'the Visual C++ runtime is missing after the CLI setup' }
        $script:facts['cliDir'] = $dir
        "$dir, version $($entry.DisplayVersion)"
    }

    Invoke-Step -Id 'cli.runs' -Area 'CLI setup' -Title 'kaarrot runs from the CLI install and starts its background service' -Expected 'a version, and an answer from the service' -Needs 'cliDir' -Body {
        $exe = Join-Path $script:facts['cliDir'] 'kaarrot.exe'
        $version = (& $exe --version 2>&1 | Out-String).Trim()
        if ($LASTEXITCODE -ne 0) { throw "kaarrot --version exit code ${LASTEXITCODE}: $version" }
        $list = (& $exe binary ls 2>&1 | Out-String).Trim()
        if ($LASTEXITCODE -ne 0) { throw "kaarrot binary ls exit code ${LASTEXITCODE}: $list" }
        $from = @(Get-Process kaarrotd -ErrorAction SilentlyContinue | ForEach-Object { $_.Path })
        if ($from.Count -eq 0) { throw 'no background service is running after a command that needs it' }
        if ($from | Where-Object { $_ -notlike "$($script:facts['cliDir'])\*" }) { throw "the background service runs from elsewhere: $($from -join ', ')" }
        "$version; service running from the CLI folder"
    }

    Invoke-Step -Id 'cli.uninstall' -Area 'CLI setup' -Title 'Uninstall the CLI setup: nothing left behind' -Expected 'no entry, folder, process, task or PATH entry' -Needs 'cliDir' -Body {
        Start-Process -FilePath (Join-Path $script:facts['cliDir'] 'uninstall.exe') -ArgumentList '/S' | Out-Null
        if (-not (Wait-Until -TimeoutSec 240 -IntervalMs 1000 -Condition { -not (Get-UninstallEntry $cliName) })) { throw 'the uninstall entry is still there after 4 minutes' }
        [void](Wait-Until -TimeoutSec 30 -Condition { -not (Test-Path $script:facts['cliDir']) })
        $left = @()
        if (Test-Path $script:facts['cliDir']) { $left += "folder $($script:facts['cliDir'])" }
        $procs = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like 'kaarrot*' } | ForEach-Object { $_.ProcessName })
        if ($procs.Count) { $left += 'processes: ' + ($procs -join ', ') }
        if ((& $userPathDirs) -match 'kaarrot') { $left += 'user PATH still has a Kaarrot entry' }
        if (@(Get-ScheduledTask -TaskPath '\Kaarrot\' -ErrorAction SilentlyContinue).Count) { $left += 'scheduled task' }
        if ($left.Count) { throw ($left -join '; ') }
        $script:facts['cliRemoved'] = $true
        'clean'
    }

    Invoke-Step -Id 'cli.replaced-by-app' -Area 'CLI setup' -Title 'Installing the app over a CLI install replaces it' -Expected 'the CLI install is gone, the app is installed, one Kaarrot folder on PATH' -Needs 'cliRemoved', 'appInstaller' -Body {
        & $runSetup $cliSetup[0].FullName
        if (-not (Get-UninstallEntry $cliName)) { throw 'the CLI setup did not install a second time' }
        & $runSetup $script:facts['appInstaller']
        $app = Get-UninstallEntry
        if (-not $app) { throw 'the app is not installed' }
        if (Get-UninstallEntry $cliName) { throw 'the CLI install is still registered next to the app' }
        if (Test-Path $script:facts['cliDir']) { throw "the CLI folder is still there: $($script:facts['cliDir'])" }
        $onPath = @((& $userPathDirs) | Where-Object { $_ -match 'kaarrot' })
        if ($onPath.Count -ne 1) { throw "expected one Kaarrot folder on PATH, found: $($onPath -join '; ')" }
        $script:facts['appOverCli'] = ($app.UninstallString.Trim() -replace '^"([^"]+)".*$', '$1')
        "app installed, CLI install removed; PATH: $($onPath[0])"
    }

    Invoke-Step -Id 'cli.refused-with-app' -Area 'CLI setup' -Title 'The CLI setup refuses to install next to the app' -Expected 'exit code 3 and no CLI install' -Needs 'appOverCli' -Body {
        & $runSetup $cliSetup[0].FullName 3
        if (Get-UninstallEntry $cliName) { throw 'the CLI setup installed next to the app' }
        'refused'
    }

    Invoke-Step -Id 'cli.app-removed' -Area 'CLI setup' -Title 'Uninstall the app again' -Expected 'no entry, process or PATH entry' -Needs 'appOverCli' -Body {
        Start-Process -FilePath $script:facts['appOverCli'] -ArgumentList '/S' | Out-Null
        if (-not (Wait-Until -TimeoutSec 240 -IntervalMs 1000 -Condition { -not (Get-UninstallEntry) })) { throw 'the uninstall entry is still there after 4 minutes' }
        [void](Wait-Until -TimeoutSec 30 -Condition { -not (Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like 'kaarrot*' }) })
        $procs = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like 'kaarrot*' } | ForEach-Object { $_.ProcessName })
        if ($procs.Count) { throw 'processes: ' + ($procs -join ', ') }
        if ((& $userPathDirs) -match 'kaarrot') { throw 'user PATH still has a Kaarrot entry' }
        'clean'
    }
}

Stop-Watcher

Invoke-Step -Id 'collect.logs' -Area 'Evidence' -Title 'Collect Kaarrot logs' -Body {
    $n = 0
    foreach ($root in (Join-Path $env:APPDATA 'com.kaarrot.app'), (Join-Path $env:LOCALAPPDATA 'com.kaarrot.app')) {
        if (-not (Test-Path $root)) { continue }
        Get-ChildItem $root -Recurse -File -Include '*.log', '*.log.*' -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -notmatch '\\(ca|certs?|keys?|secrets?|EBWebView)\\' -and $_.Length -lt 50MB } |
            ForEach-Object {
                $rel = $_.FullName.Substring($root.Length).TrimStart('\') -replace '\\', '__'
                Copy-Item $_.FullName (Join-Path $dirs.logs $rel) -ErrorAction SilentlyContinue
                $n++
            }
    }
    "$n log files"
}

Invoke-Step -Id 'collect.events' -Area 'Evidence' -Title 'Application crashes and errors from the event log' -Expected 'no crash of a Kaarrot or service process' -Body {
    $events = @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Level = 1, 2, 3; StartTime = $suiteStart } -ErrorAction SilentlyContinue)
    $rows = @($events | ForEach-Object {
        [ordered]@{ time = $_.TimeCreated.ToString('o'); level = $_.LevelDisplayName; provider = $_.ProviderName; id = $_.Id; message = ($_.Message -split "`n" | Select-Object -First 6) -join ' ' }
    })
    $file = Join-Path $OutDir 'events.json'
    ConvertTo-Json -InputObject $rows -Depth 4 | Set-Content $file -Encoding UTF8
    Add-Evidence $file
    $crashProviders = @('Application Error', 'Windows Error Reporting', 'Application Hang', 'SideBySide')
    $crashes = @($rows | Where-Object { ($crashProviders -contains $_.provider) -and ($_.message -match 'kaarrot|httpd|nginx|mysqld|mariadbd|php-cgi|redis|mailpit|WebView2') })
    $dumps = @(Get-ChildItem $dirs.dumps -File -ErrorAction SilentlyContinue)
    if ($crashes.Count -gt 0 -or $dumps.Count -gt 0) {
        throw "$($crashes.Count) crash/hang events, $($dumps.Count) dumps: " + (($crashes | Select-Object -First 3 | ForEach-Object { $_.message.Substring(0, [Math]::Min(160, $_.message.Length)) }) -join ' || ')
    }
    "$($rows.Count) warnings/errors logged, none from Kaarrot"
}

Invoke-Step -Id 'collect.dialogs' -Area 'Evidence' -Title 'Dialogs and elevation requests seen during the run' -Expected 'no error dialogs; elevation asked for at most once' -Body {
    $dialogs = Read-Jsonl (Join-Path $dirs.watch 'dialogs.jsonl')
    $starts = Read-Jsonl (Join-Path $dirs.watch 'processes.jsonl')
    foreach ($d in $dialogs) { if ($d.shot) { Add-Evidence (Join-Path $dirs.watch $d.shot) } }
    $errorDialogs = @($dialogs | Where-Object { $_.kind -eq 'error' })
    $elevations = @($starts | Where-Object { $_.name -eq 'kaarrot-helper.exe' -and $_.parent -match '^kaarrot(d|-gui)?\.exe$' })
    $uac = @($starts | Where-Object { $_.name -eq 'consent.exe' })
    $script:metrics['elevationRequests'] = $elevations.Count
    $script:metrics['uacPromptsShown'] = $uac.Count
    $script:metrics['dialogsSeen'] = @($dialogs).Count
    $summary = "$(@($dialogs).Count) dialogs ($($errorDialogs.Count) error), $($elevations.Count) elevation requests from Kaarrot, $($uac.Count) UAC prompts shown"
    if ($errorDialogs.Count -gt 0) { throw "$summary - error dialogs: " + (($errorDialogs | ForEach-Object { "$($_.process): $($_.title)" }) -join '; ') }
    if ($elevations.Count -gt 1) { Warn-Step "$summary - more than one elevation (the design asks for exactly one)" }
    $summary
}

& (Join-Path $PSScriptRoot 'Write-Report.ps1') -OutDir $OutDir

$failed = @($script:results | Where-Object { $_.status -eq 'FAIL' }).Count
@{ finished = (Get-Date).ToString('o'); mode = $Mode; failed = $failed } | ConvertTo-Json |
    Set-Content (Join-Path $OutDir 'done.json') -Encoding UTF8
Write-Progress2 "Done: $failed failed. Report: report.md"

if ($disposable -eq 'Windows Sandbox' -and -not $KeepOpen) {
    Start-Sleep -Seconds 3
    shutdown.exe /s /t 0
}
if ($failed -gt 0) { exit 1 }
exit 0
