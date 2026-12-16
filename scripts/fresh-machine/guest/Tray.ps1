Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase
Add-Type -Namespace FreshMachineTray -Name Native -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, System.UIntPtr extra);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern System.IntPtr FindWindowW(string cls, string title);
[DllImport("user32.dll")] public static extern System.IntPtr SendMessageW(System.IntPtr hwnd, uint msg, System.IntPtr w, System.IntPtr l);
[DllImport("user32.dll")] public static extern int GetMenuItemCount(System.IntPtr menu);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetMenuStringW(System.IntPtr menu, uint item, System.Text.StringBuilder text, int max, uint flags);
[DllImport("user32.dll")] public static extern bool GetMenuItemRect(System.IntPtr hwnd, System.IntPtr menu, uint item, int[] rect);
'@
[void][FreshMachineTray.Native]::SetProcessDPIAware()

$script:UiaRoot = [System.Windows.Automation.AutomationElement]::RootElement

function Get-TopWindowByClass([string] $class) {
    $cond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::ClassNameProperty), $class
    return $script:UiaRoot.FindFirst([System.Windows.Automation.TreeScope]::Children, $cond)
}

function Find-ButtonLike([System.Windows.Automation.AutomationElement] $scope, [string] $pattern) {
    if (-not $scope) { return $null }
    $cond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::ControlTypeProperty), ([System.Windows.Automation.ControlType]::Button)
    foreach ($b in $scope.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)) {
        $n = $b.Current.Name
        if ($n -match $pattern -and $n -notmatch 'running window|pinned$') { return $b }
    }
    return $null
}

function Invoke-MouseClick($el, [switch] $Right) {
    $r = $el.Current.BoundingRectangle
    if ($r.IsEmpty -or $r.Width -le 0) { throw "'$($el.Current.Name)' has no place on screen to click" }
    [void][FreshMachineTray.Native]::SetCursorPos([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2))
    Start-Sleep -Milliseconds 150
    $down, $up = $(if ($Right) { 0x0008, 0x0010 } else { 0x0002, 0x0004 })
    [FreshMachineTray.Native]::mouse_event($down, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 60
    [FreshMachineTray.Native]::mouse_event($up, 0, 0, 0, [UIntPtr]::Zero)
}

function Find-TrayIcon([string] $Name = 'Kaarrot') {
    $pattern = '^' + [regex]::Escape($Name) + '\b'
    $icon = Find-ButtonLike (Get-TopWindowByClass 'Shell_TrayWnd') $pattern
    if ($icon) { return @{ Icon = $icon; Where = 'taskbar' } }
    $inOverflow = {
        $i = Find-ButtonLike (Get-TopWindowByClass 'TopLevelWindowForOverflowXamlIsland') $pattern
        if (-not $i) { $i = Find-ButtonLike (Get-TopWindowByClass 'NotifyIconOverflowWindow') $pattern }
        if ($i -and -not $i.Current.BoundingRectangle.IsEmpty) { $i } else { $null }
    }
    $icon = & $inOverflow
    if ($icon) { return @{ Icon = $icon; Where = 'hidden-icons overflow' } }
    $chevron = Find-ButtonLike (Get-TopWindowByClass 'Shell_TrayWnd') '^Show [Hh]idden [Ii]cons'
    if (-not $chevron) { return $null }
    for ($try = 0; $try -lt 2; $try++) {
        Invoke-MouseClick $chevron
        for ($i = 0; $i -lt 10; $i++) {
            Start-Sleep -Milliseconds 300
            $icon = & $inOverflow
            if ($icon) { return @{ Icon = $icon; Where = 'hidden-icons overflow' } }
        }
    }
    return $null
}

function Get-NativeMenuItems {
    $hwnd = [FreshMachineTray.Native]::FindWindowW('#32768', $null)
    if ($hwnd -eq [IntPtr]::Zero) { return @() }
    $menu = [FreshMachineTray.Native]::SendMessageW($hwnd, 0x01E1, [IntPtr]::Zero, [IntPtr]::Zero)
    if ($menu -eq [IntPtr]::Zero) { return @() }
    $items = @()
    for ($i = 0; $i -lt [FreshMachineTray.Native]::GetMenuItemCount($menu); $i++) {
        $text = New-Object System.Text.StringBuilder 256
        [void][FreshMachineTray.Native]::GetMenuStringW($menu, $i, $text, 256, 0x400)
        $name = ($text.ToString() -replace '&', '' -split "`t")[0]
        $r = New-Object int[] 4
        if (-not $name -or -not [FreshMachineTray.Native]::GetMenuItemRect($hwnd, $menu, $i, $r)) { continue }
        $rect = New-Object System.Windows.Rect $r[0], $r[1], ($r[2] - $r[0]), ($r[3] - $r[1])
        $items += [pscustomobject]@{ Current = [pscustomobject]@{ Name = $name; BoundingRectangle = $rect } }
    }
    return $items
}

function Open-TrayMenu([string] $Name = 'Kaarrot') {
    $found = Find-TrayIcon $Name
    if (-not $found) { throw "no '$Name' icon in the notification area or its hidden icons" }
    $itemCond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::ControlTypeProperty), ([System.Windows.Automation.ControlType]::MenuItem)
    $menuCond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::ControlTypeProperty), ([System.Windows.Automation.ControlType]::Menu)
    $openMenu = {
        $candidates = @(Get-TopWindowByClass '#32768') + @($script:UiaRoot.FindAll([System.Windows.Automation.TreeScope]::Children, $menuCond))
        foreach ($m in @($candidates | Where-Object { $_ })) {
            $items = @($m.FindAll([System.Windows.Automation.TreeScope]::Descendants, $itemCond))
            if ($items.Count) { return @{ Menu = $m; Items = $items } }
        }
        $native = @(Get-NativeMenuItems)
        if ($native.Count) { return @{ Menu = $null; Items = $native } }
        return $null
    }
    foreach ($how in 'right-click', 'Shift+F10') {
        if ($how -eq 'right-click') { Invoke-MouseClick $found.Icon -Right }
        else {
            Close-TrayMenu
            $found = Find-TrayIcon $Name
            if (-not $found) { break }
            try { $found.Icon.SetFocus() } catch {}
            Add-Type -AssemblyName System.Windows.Forms
            [System.Windows.Forms.SendKeys]::SendWait('+{F10}')
        }
        for ($i = 0; $i -lt 15; $i++) {
            Start-Sleep -Milliseconds 300
            $m = & $openMenu
            if ($m) { return @{ Menu = $m.Menu; Items = $m.Items; Where = "$($found.Where), by $how" } }
        }
    }
    $shot = $null
    if ((Get-Command Save-Screenshot -ErrorAction SilentlyContinue) -and $script:dirs) {
        $shot = Join-Path $script:dirs.watch ('tray-nomenu-{0:HHmmss}.png' -f (Get-Date))
        [void](Save-Screenshot $shot)
    }
    throw "neither a right-click nor Shift+F10 on the '$Name' icon showed its menu$(if ($shot) { " (screen: $(Split-Path $shot -Leaf))" })"
}

function Select-TrayMenuItem($opened, [string] $item) {
    $hit = @($opened.Items | Where-Object { $_.Current.Name -eq $item }) | Select-Object -First 1
    if (-not $hit) { throw "the tray menu has no '$item' (it has: $((@($opened.Items | ForEach-Object { $_.Current.Name })) -join ', '))" }
    Invoke-MouseClick $hit
}

function Close-TrayMenu {
    Add-Type -AssemblyName System.Windows.Forms
    [System.Windows.Forms.SendKeys]::SendWait('{ESC}')
    Start-Sleep -Milliseconds 300
}
