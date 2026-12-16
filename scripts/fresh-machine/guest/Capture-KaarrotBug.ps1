#Requires -Version 5.1
[CmdletBinding()]
param(
    [string] $OutDir = (Join-Path ([Environment]::GetFolderPath('Desktop')) 'kaarrot-bugs'),
    [string] $Title = '',
    [string] $Steps = '',
    [string] $Actual = '',
    [string] $Expected = '',
    [switch] $NoScreenshot,
    [switch] $NoPrompt
)

$ErrorActionPreference = 'Continue'
Add-Type -Namespace FreshMachineDpi -Name Native -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][FreshMachineDpi.Native]::SetProcessDPIAware()
Add-Type -AssemblyName System.Windows.Forms, System.Drawing

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$dir = Join-Path $OutDir "BUG-$stamp"
New-Item -ItemType Directory -Force -Path $dir, (Join-Path $dir 'kaarrot'), (Join-Path $dir 'logs') | Out-Null

if (-not $NoScreenshot) {
    try {
        $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
        $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
        $bmp.Save((Join-Path $dir 'screen.png'), [System.Drawing.Imaging.ImageFormat]::Png)
        $g.Dispose(); $bmp.Dispose()
    } catch { Write-Warning "screenshot failed: $($_.Exception.Message)" }
}
try {
    Add-Type -Namespace FreshMachine -Name Win -MemberDefinition @'
[DllImport("kernel32.dll")] public static extern System.IntPtr GetConsoleWindow();
[DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int cmd);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(System.IntPtr h);
'@
    $h = [FreshMachine.Win]::GetConsoleWindow()
    [void][FreshMachine.Win]::ShowWindow($h, 9)
    [void][FreshMachine.Win]::SetForegroundWindow($h)
} catch {}

Write-Host ''
Write-Host 'Capture a Kaarrot bug' -ForegroundColor Yellow
Write-Host "Saving to $dir"
Write-Host ''
if (-not $NoPrompt) {
    if (-not $Title) { $Title = Read-Host 'One-line title' }
    if (-not $Steps) { $Steps = Read-Host 'What did you do (steps)' }
    if (-not $Actual) { $Actual = Read-Host 'What happened' }
    if (-not $Expected) { $Expected = Read-Host 'What did you expect' }
}
if (-not $Title) { $Title = 'Untitled bug' }

$installDir = $null
foreach ($root in 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall', 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall') {
    foreach ($k in Get-ChildItem $root -ErrorAction SilentlyContinue) {
        $p = Get-ItemProperty $k.PSPath -ErrorAction SilentlyContinue
        if ($p -and $p.DisplayName -eq 'Kaarrot') {
            if ($p.InstallLocation) { $installDir = $p.InstallLocation.Trim('"') }
            elseif ($p.UninstallString) { $installDir = Split-Path ($p.UninstallString -replace '^"([^"]+)".*$', '$1') }
            $version = $p.DisplayVersion
        }
    }
}
$cli = $null
if ($installDir -and (Test-Path (Join-Path $installDir 'kaarrot.exe'))) { $cli = Join-Path $installDir 'kaarrot.exe' }
if (-not $cli) { $c = Get-Command kaarrot.exe -ErrorAction SilentlyContinue; if ($c) { $cli = $c.Source } }

$daemon = Get-Process kaarrotd -ErrorAction SilentlyContinue | Select-Object -First 1
$kaarrotState = 'background service not running; nothing asked'
if ($cli -and $daemon) {
    $kaarrotState = 'background service running'
    foreach ($q in @(
            @{ name = 'version'; args = @('--version') },
            @{ name = 'status'; args = @('--json', 'status') },
            @{ name = 'doctor'; args = @('--json', 'doctor') },
            @{ name = 'sites'; args = @('--json', 'site', 'ls') },
            @{ name = 'binaries'; args = @('--json', 'binary', 'ls') },
            @{ name = 'workers'; args = @('--json', 'workers', 'ls') })) {
        $file = Join-Path $dir "kaarrot\$($q.name).txt"
        $job = Start-Job -ScriptBlock { param($exe, $a) & $exe @a 2>&1 | Out-String } -ArgumentList $cli, $q.args
        if (Wait-Job $job -Timeout 30) { Receive-Job $job | Set-Content $file -Encoding UTF8 }
        else { "timed out after 30 s" | Set-Content $file -Encoding UTF8 }
        Remove-Job $job -Force
    }
} elseif ($cli) {
    & $cli --version 2>&1 | Out-String | Set-Content (Join-Path $dir 'kaarrot\version.txt') -Encoding UTF8
}

$svcPattern = '^(kaarrot.*|httpd|nginx|mysqld|mariadbd|postgres|redis-server|mailpit|php-cgi|cloudflared|msedgewebview2)$'
$procs = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match $svcPattern } |
    ForEach-Object { [ordered]@{ name = $_.ProcessName; pid = $_.Id; memoryMB = [math]::Round($_.WorkingSet64 / 1MB, 1); started = $(try { $_.StartTime.ToString('o') } catch { '' }) } })
$ports = @(Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue |
    Where-Object { $_.LocalPort -in 80, 443, 3306, 5432, 6379, 1025, 8025, 8080, 8443, 9000 } |
    ForEach-Object { $o = Get-Process -Id $_.OwningProcess -ErrorAction SilentlyContinue; [ordered]@{ port = $_.LocalPort; address = $_.LocalAddress; process = $(if ($o) { $o.ProcessName } else { $_.OwningProcess }) } })

foreach ($root in (Join-Path $env:APPDATA 'com.kaarrot.app'), (Join-Path $env:LOCALAPPDATA 'com.kaarrot.app')) {
    if (-not (Test-Path $root)) { continue }
    Get-ChildItem $root -Recurse -File -Include '*.log', '*.log.*' -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -notmatch '\\(ca|certs?|keys?|secrets?)\\' } |
        ForEach-Object {
            $dest = Join-Path $dir ('logs\' + ($_.FullName.Substring($root.Length).TrimStart('\') -replace '\\', '__'))
            if ($_.Length -le 5MB) { Copy-Item $_.FullName $dest }
            else { Get-Content $_.FullName -Tail 20000 | Set-Content $dest -Encoding UTF8 }
        }
}

$since = (Get-Date).AddHours(-2)
$events = @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Level = 1, 2, 3; StartTime = $since } -ErrorAction SilentlyContinue |
    Where-Object { $_.ProviderName -in 'Application Error', 'Windows Error Reporting', 'Application Hang', 'SideBySide', '.NET Runtime' -or $_.Message -match 'kaarrot' } |
    ForEach-Object { [ordered]@{ time = $_.TimeCreated.ToString('o'); provider = $_.ProviderName; id = $_.Id; message = ($_.Message -split "`n" | Select-Object -First 8) -join ' ' } })
ConvertTo-Json -InputObject $events -Depth 4 | Set-Content (Join-Path $dir 'events.json') -Encoding UTF8
$wer = @(Get-ChildItem "$env:ProgramData\Microsoft\Windows\WER\ReportArchive", "$env:LOCALAPPDATA\Microsoft\Windows\WER\ReportArchive" -Directory -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -match 'kaarrot|httpd|nginx|mysqld|php' -and $_.LastWriteTime -gt $since } | ForEach-Object { $_.Name })

$os = Get-CimInstance Win32_OperatingSystem
$vc = $null
foreach ($k in 'HKLM:\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64', 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\VisualStudio\14.0\VC\Runtimes\x64') {
    $p = Get-ItemProperty $k -ErrorAction SilentlyContinue
    if ($p -and $p.Installed -eq 1) { $vc = "$($p.Major).$($p.Minor).$($p.Bld)"; break }
}
$wv = (Get-ItemProperty 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' -ErrorAction SilentlyContinue).pv
$hostsLines = @(Get-Content (Join-Path $env:SystemRoot 'System32\drivers\etc\hosts') -ErrorAction SilentlyContinue | Where-Object { $_ -match '#\s*kaarrot' })
$ca = @(Get-ChildItem Cert:\CurrentUser\Root, Cert:\LocalMachine\Root -ErrorAction SilentlyContinue | Where-Object { $_.Subject -match 'Kaarrot' } | ForEach-Object { "$($_.PSParentPath -replace '^.*::', ''): $($_.Subject), expires $($_.NotAfter.ToString('yyyy-MM-dd'))" })

$machine = [ordered]@{
    os        = "$($os.Caption) $($os.Version) build $($os.BuildNumber)"
    locale    = (Get-Culture).Name
    ramGB     = [math]::Round($os.TotalVisibleMemorySize / 1MB, 1)
    freeDisk  = "$([math]::Round((Get-PSDrive C).Free / 1GB, 1)) GB free on C:"
    webview2  = $wv
    vcRuntime = $vc
    sandbox   = ($env:USERNAME -eq 'WDAGUtilityAccount')
}

function Bullets($items) { if (@($items).Count -eq 0) { return '- none' } ; return (@($items) | ForEach-Object { "- $_" }) -join "`r`n" }
$attachments = @(Get-ChildItem $dir -Recurse -File | ForEach-Object { $_.FullName.Substring($dir.Length + 1) -replace '\\', '/' })

$bug = @"
# $Title

**Steps to reproduce**

$(if ($Steps) { $Steps } else { '(not given)' })

**What happened**

$(if ($Actual) { $Actual } else { '(not given)' })

**Expected**

$(if ($Expected) { $Expected } else { '(not given)' })

---

## Captured $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')

**Kaarrot:** $(if ($version) { $version } else { 'not installed' }) at $(if ($installDir) { $installDir } else { '?' }) ($kaarrotState)

**Machine:** $($machine.os), $($machine.locale), $($machine.ramGB) GB RAM, $($machine.freeDisk), WebView2 $(if ($wv) { $wv } else { 'absent' }), VC++ runtime $(if ($vc) { $vc } else { 'absent' })$(if ($machine.sandbox) { ', Windows Sandbox' } else { '' })

**Kaarrot processes**

$(Bullets ($procs | ForEach-Object { "$($_.name) (pid $($_.pid), $($_.memoryMB) MB)" }))

**Listening ports**

$(Bullets ($ports | ForEach-Object { "$($_.port) on $($_.address): $($_.process)" }))

**Managed hosts entries**

$(Bullets $hostsLines)

**Local CA trust**

$(Bullets $ca)

**Recent crash reports:** $(if ($wer.Count) { $wer -join ', ' } else { 'none' }) | **Application errors (2 h):** $($events.Count), see events.json

**Attachments**

$(Bullets $attachments)
"@
$bug | Set-Content (Join-Path $dir 'bug.md') -Encoding UTF8

$zip = "$dir.zip"
Compress-Archive -Path (Join-Path $dir '*') -DestinationPath $zip -Force
Write-Host ''
Write-Host "Captured: $zip" -ForegroundColor Green
if (-not $NoPrompt) { try { Start-Process explorer.exe "/select,`"$zip`"" } catch {} }
if (-not $NoPrompt) { Read-Host 'Press Enter to close' | Out-Null }
