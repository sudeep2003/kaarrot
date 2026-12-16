#Requires -Version 5.1
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)] [string] $OutDir,
    [Parameter(Mandatory = $true)] [string] $StopFile,
    [switch] $AcceptCaPrompt
)

$ErrorActionPreference = 'Continue'
Add-Type -Namespace FreshMachineDpi -Name Native -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][FreshMachineDpi.Native]::SetProcessDPIAware()
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms, System.Drawing

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$procLog = Join-Path $OutDir 'processes.jsonl'
$dialogLog = Join-Path $OutDir 'dialogs.jsonl'

function Write-Jsonl([string] $path, $obj) {
    Add-Content -Path $path -Value ($obj | ConvertTo-Json -Compress -Depth 4) -Encoding UTF8
}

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

$interesting = '^(kaarrot.*|consent|certutil|httpd|nginx|mysqld|mariadbd|postgres|pg_ctl|redis-server|mailpit|php-cgi|php|cloudflared|schtasks|netsh|icacls|Au_|vc_redist.*|WerFault|WerFaultSecure|msiexec)\.exe$'

$errorTitle = 'System Error|has stopped working|is not responding|Application Error|Unhandled|Fatal|Runtime Error|Entry Point Not Found|Side-by-Side'

$names = @{}
foreach ($p in Get-Process -ErrorAction SilentlyContinue) { $names[[int]$p.Id] = "$($p.ProcessName).exe" }

$traceOk = $true
try {
    Register-CimIndicationEvent -ClassName Win32_ProcessStartTrace -SourceIdentifier 'fm.procstart' -ErrorAction Stop | Out-Null
} catch {
    $traceOk = $false
    Write-Jsonl $procLog ([ordered]@{ time = (Get-Date).ToString('o'); name = '(watcher)'; note = "process trace unavailable: $($_.Exception.Message)" })
}

$auto = [System.Windows.Automation.AutomationElement]
$tree = [System.Windows.Automation.TreeScope]
$true_ = [System.Windows.Automation.Condition]::TrueCondition
$textCond = New-Object System.Windows.Automation.PropertyCondition ($auto::ControlTypeProperty), ([System.Windows.Automation.ControlType]::Text)
$buttonCond = New-Object System.Windows.Automation.PropertyCondition ($auto::ControlTypeProperty), ([System.Windows.Automation.ControlType]::Button)

$seen = @{}
foreach ($w in $auto::RootElement.FindAll($tree::Children, $true_)) {
    try { $seen["$($w.Current.NativeWindowHandle)|$($w.Current.Name)"] = $true } catch {}
}

$shotN = 0
while (-not (Test-Path $StopFile)) {
    if ($traceOk) {
        foreach ($e in @(Get-Event -SourceIdentifier 'fm.procstart' -ErrorAction SilentlyContinue)) {
            try {
                $ev = $e.SourceEventArgs.NewEvent
                $name = [string]$ev.ProcessName
                $procId = [int]$ev.ProcessID
                $parentId = [int]$ev.ParentProcessID
                $names[$procId] = $name
                $parent = $names[$parentId]
                if (-not $parent) {
                    $pp = Get-Process -Id $parentId -ErrorAction SilentlyContinue
                    if ($pp) { $parent = "$($pp.ProcessName).exe" }
                }
                if ($name -match $interesting -or "$parent" -match '^kaarrot') {
                    Write-Jsonl $procLog ([ordered]@{
                        time   = $e.TimeGenerated.ToString('o')
                        name   = $name
                        pid    = $procId
                        parent = "$parent"
                        ppid   = $parentId
                    })
                }
            } catch {}
            Remove-Event -EventIdentifier $e.EventIdentifier -ErrorAction SilentlyContinue
        }
    }

    foreach ($w in $auto::RootElement.FindAll($tree::Children, $true_)) {
        try {
            $cur = $w.Current
            $title = [string]$cur.Name
            $key = "$($cur.NativeWindowHandle)|$title"
            if ($seen.ContainsKey($key)) { continue }
            $seen[$key] = $true
            if (-not $title) { continue }

            $owner = Get-Process -Id $cur.ProcessId -ErrorAction SilentlyContinue
            $ownerName = $(if ($owner) { $owner.ProcessName } else { "pid $($cur.ProcessId)" })
            if ($ownerName -in 'explorer', 'ShellExperienceHost', 'StartMenuExperienceHost', 'SearchHost', 'TextInputHost') { continue }

            $text = @()
            foreach ($t in $w.FindAll($tree::Descendants, $textCond)) {
                $n = $t.Current.Name
                if ($n) { $text += $n }
                if ($text.Count -ge 12) { break }
            }
            $body = ($text -join ' ')
            if ($body.Length -gt 600) { $body = $body.Substring(0, 600) }

            $kind = 'window'
            if ($title -eq 'Security Warning' -and $body -match 'certificat') { $kind = 'ca-prompt' }
            elseif ($ownerName -like 'WerFault*' -or $title -match $errorTitle) { $kind = 'error' }
            elseif ($cur.ClassName -eq '#32770') { $kind = 'dialog' }

            $shotN++
            $shot = 'dialog-{0:D2}.png' -f $shotN
            Start-Sleep -Milliseconds 300
            if (-not (Save-Screenshot (Join-Path $OutDir $shot))) { $shot = $null }

            $accepted = $false
            if ($kind -eq 'ca-prompt' -and $AcceptCaPrompt) {
                foreach ($b in $w.FindAll($tree::Descendants, $buttonCond)) {
                    if ($b.Current.Name -match '^(&)?Yes$') {
                        $b.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
                        $accepted = $true
                        break
                    }
                }
            }

            Write-Jsonl $dialogLog ([ordered]@{
                time     = (Get-Date).ToString('o')
                kind     = $kind
                title    = $title
                process  = $ownerName
                class    = $cur.ClassName
                text     = $body
                shot     = $shot
                accepted = $accepted
            })
        } catch {}
    }
    Start-Sleep -Milliseconds 400
}

if ($traceOk) { Unregister-Event -SourceIdentifier 'fm.procstart' -ErrorAction SilentlyContinue }
