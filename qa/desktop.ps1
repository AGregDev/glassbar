<#
.SYNOPSIS
  Checks the installed Glassbar on the real, unlocked desktop: what the QA run (qa.ps1) must
  leave alone. Windows' taskbar is hidden while Glassbar runs and given back when it quits or
  is killed, and Glassbar comes back by itself after a crash; maximized windows stop above the dock; the notification area is Glassbar's; the
  Windows key opens the launcher, also when Windows' Start opened, and Win+E still opens File Explorer. Glassbar is running again
  at the end. Writes shots\desktop.txt. Exit code 0 = all pass.
.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File qa\desktop.ps1
#>
param(
  [string]$Exe = "$env:LOCALAPPDATA\Programs\Glassbar\Glassbar.exe",
  [string]$Out = (Join-Path $PSScriptRoot '..\shots')
)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class DeskWin {
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SystemParametersInfo(uint a, uint p, ref RECT r, uint f);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [DllImport("kernel32.dll")] public static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
  [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
}
'@
New-Item -ItemType Directory -Force $Out | Out-Null
$results = New-Object System.Collections.Generic.List[string]
$script:fails = 0
function Check([string]$name, $ok, [string]$detail = '') {
  $ok = [bool]$ok
  $mark = if ($ok) { 'PASS' } else { 'FAIL' }
  $line = if ($detail) { "$mark  $name  ($detail)" } else { "$mark  $name" }
  $results.Add($line); Write-Host $line
  if (-not $ok) { $script:fails++ }
}
$null_ = [NullString]::Value
# Whether Windows' own Start menu is on screen.
Add-Type @'
using System; using System.Runtime.InteropServices;
[ComImport, Guid("2246EA2D-CAEA-4444-A3C4-6DE827E44313"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
public interface IAppVis { int GetAppVisibilityOnMonitor(IntPtr m, out int mode); [PreserveSig] int IsLauncherVisible(out bool v); }
[ComImport, Guid("7E5FE3D9-985F-4908-91F9-EE19F9FD1514")] public class AppVis {}
public static class StartMenu { static IAppVis a = (IAppVis)new AppVis(); public static bool Shown() { bool v; a.IsLauncherVisible(out v); return v; } }
'@
function Win([string]$class) { [DeskWin]::FindWindow($class, $null_) }
function Owner([IntPtr]$h) { $p = 0; [DeskWin]::GetWindowThreadProcessId($h, [ref]$p) | Out-Null; $p }
function Glassbar { Get-Process Glassbar -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe } }
# Explorer's taskbar, not Glassbar's own tray window of the same class.
Add-Type -Namespace E -Name W -MemberDefinition '[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr after, string cls, string title);'
function Explorer-Taskbar {
  $ex = @(Get-Process explorer -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
  $after = [IntPtr]::Zero
  while ($true) {
    $after = [E.W]::FindWindowEx([IntPtr]::Zero, $after, 'Shell_TrayWnd', $null_)
    if ($after -eq [IntPtr]::Zero) { return [IntPtr]::Zero }
    if ($ex -contains (Owner $after)) { return $after }
  }
}
function Wait-Until([scriptblock]$cond, [int]$ms = 4000) {
  $t = [Diagnostics.Stopwatch]::StartNew()
  while ($t.ElapsedMilliseconds -lt $ms) { if (& $cond) { return $true }; Start-Sleep -Milliseconds 100 }
  [bool](& $cond)
}
function Start-Glassbar {
  # The dock's window, not any Glassbar process: a guard (the same exe) outlives a killed dock
  # by a moment.
  if ((Win 'Glassbar') -eq [IntPtr]::Zero) {
    # Through the sign-in task, so Glassbar is not a child of the program this script runs in:
    # an update of that program could end it, and its guard with it.
    $task = Get-ScheduledTask -TaskName "Glassbar ($env:USERNAME)" -ErrorAction SilentlyContinue
    if ($task -and $task.State -ne 'Disabled' -and $task.Actions[0].Execute.Trim('"') -eq $Exe) {
      # The task ignores a start while its last Glassbar is still ending.
      Wait-Until { ($task | Get-ScheduledTask).State -ne 'Running' } 5000 | Out-Null
      $task | Start-ScheduledTask -ErrorAction SilentlyContinue
      Wait-Until { (Win 'Glassbar') -ne [IntPtr]::Zero } 4000 | Out-Null
    }
    # No task (Start with Windows is off), or it did not start.
    if ((Win 'Glassbar') -eq [IntPtr]::Zero) { Start-Process $Exe | Out-Null }
  }
  Wait-Until { (Win 'GlassbarBar') -ne [IntPtr]::Zero } 6000 | Out-Null
  Start-Sleep -Milliseconds 800
}
function Press([byte[]]$keys, [UIntPtr]$mark = [UIntPtr]::Zero) {
  foreach ($k in $keys) { [DeskWin]::keybd_event($k, 0, 0, $mark); Start-Sleep -Milliseconds 30 }
  [array]::Reverse($keys)
  foreach ($k in $keys) { [DeskWin]::keybd_event($k, 0, 2, $mark); Start-Sleep -Milliseconds 30 }
}

if (-not (Test-Path $Exe)) { Write-Host "FAIL  Glassbar is not installed ($Exe)"; exit 1 }
if ([DeskWin]::GetForegroundWindow() -eq [IntPtr]::Zero) { Write-Host 'FAIL  nothing is in front: unlock the PC and run this from a window'; exit 1 }

Start-Glassbar
$tb = Explorer-Taskbar
Check 'K1 Windows'' taskbar is hidden while Glassbar runs' ($tb -ne [IntPtr]::Zero -and -not [DeskWin]::IsWindowVisible($tb))
$wa = New-Object DeskWin+RECT
[DeskWin]::SystemParametersInfo(0x30, 0, [ref]$wa, 0) | Out-Null
$screenH = [DeskWin]::GetSystemMetrics(1)
# With auto-hide (the default) maximized windows use the whole screen and the dock slides over
# them; without it the dock keeps its strip free.
$auto = (Get-Content (Join-Path $env:APPDATA 'glassbar\glassbar.json') -Raw | ConvertFrom-Json).settings.autoHide
if ($auto) {
  Check 'K2 auto-hide: maximized windows use the whole screen' ($screenH - $wa.B -le 2) "work area ends $($screenH - $wa.B) px above the bottom"
} elseif ([DeskWin]::IsZoomed([DeskWin]::GetForegroundWindow())) {
  # A maximized window in front: the dock steps aside and gives it the whole screen.
  Check 'K2 a maximized window in front gets the whole screen (the dock steps aside)' ($screenH - $wa.B -le 2) "work area ends $($screenH - $wa.B) px above the bottom"
} else {
  Check 'K2 maximized windows stop above the dock' ($screenH - $wa.B -ge 56) "work area ends $($screenH - $wa.B) px above the bottom"
}
# Glassbar's tray window comes in front of Explorer's a moment after start.
Check 'K3 programs'' tray icons come to Glassbar' (Wait-Until { @(Glassbar | ForEach-Object { $_.Id }) -contains (Owner (Win 'Shell_TrayWnd')) } 4000)

# The Windows key, as a person presses it (not marked as Glassbar's own input).
Press @(0x5B)
$open = Wait-Until { [DeskWin]::IsWindowVisible((Win 'GlassbarLauncher')) } 1500
$focus = [DeskWin]::GetForegroundWindow() -eq (Win 'GlassbarLauncher')
Check 'K4 the Windows key opens the launcher, ready to type' ($open -and $focus)
Press @(0x1B)
Check 'K5 Esc closes it' (Wait-Until { -not [DeskWin]::IsWindowVisible((Win 'GlassbarLauncher')) } 1500)
Press @(0x5B, 0x53)
$open = Wait-Until { [DeskWin]::IsWindowVisible((Win 'GlassbarLauncher')) } 1500
Start-Sleep -Milliseconds 700   # Windows' search would be up by now
Check 'K17 Win+S opens the launcher, not Windows'' search' ($open -and [DeskWin]::GetForegroundWindow() -eq (Win 'GlassbarLauncher'))
Press @(0x1B)
Start-Sleep -Milliseconds 400
$before = @(Get-Process explorer | ForEach-Object { $_.MainWindowHandle })
$cab = @((New-Object -ComObject Shell.Application).Windows()).Count
Press @(0x5B, 0x45)
$more = Wait-Until { @((New-Object -ComObject Shell.Application).Windows()).Count -gt $cab } 5000
Check 'K6 Win+E still opens File Explorer' $more
if ($more) { @((New-Object -ComObject Shell.Application).Windows()) | Select-Object -Last 1 | ForEach-Object { $_.Quit() } }

# A Windows key the hook lets by (marked as Glassbar's own), as when a program run as
# administrator is in front: Windows opens Start, and the launcher takes its place.
Start-Sleep -Milliseconds 1200
$app = [DeskWin]::GetForegroundWindow()
Press @(0x5B) ([UIntPtr]::new([uint32]0x6C617373))
$swapped = Wait-Until { [DeskWin]::IsWindowVisible((Win 'GlassbarLauncher')) -and -not [StartMenu]::Shown() } 2500
Start-Sleep -Milliseconds 500
Check 'K12 Windows'' Start menu opened anyway: the launcher takes its place' ($swapped -and -not [StartMenu]::Shown() -and [DeskWin]::GetForegroundWindow() -eq (Win 'GlassbarLauncher'))
Press @(0x1B)
Check 'K16 Esc then goes back to the program that was in front' (Wait-Until { [DeskWin]::GetForegroundWindow() -eq $app } 1500)

$task = Get-ScheduledTask -TaskName "Glassbar ($env:USERNAME)" -ErrorAction SilentlyContinue
$login = (Get-Content (Join-Path $env:APPDATA 'glassbar\glassbar.json') -Raw | ConvertFrom-Json).settings.launchAtLogin
if ($login) {
  Check 'K13 a sign-in task starts Glassbar, at normal priority' ($task -and $task.State -ne 'Disabled' -and $task.Settings.Priority -eq 4 -and $task.Actions[0].Execute.Trim('"') -eq $Exe)
} else {
  Check 'K13 no sign-in task with Start with Windows off' (-not $task)
}
Start-Process $Exe -ArgumentList '--signin'
Start-Sleep -Milliseconds 1000
Check 'K14 a second start at sign-in ends quietly' (@(Glassbar).Count -eq 2 -and -not [DeskWin]::IsWindowVisible((Win 'GlassbarLauncher')))

# Crashed after running for a minute: the guard starts it again, the taskbar stays hidden.
$pid_ = Owner (Win 'Glassbar')
$left = 63 - ((Get-Date) - (Get-Process -Id $pid_).StartTime).TotalSeconds
if ($left -gt 0) { Start-Sleep -Milliseconds ([int]($left * 1000)) }
$p = [DeskWin]::OpenProcess(1, $false, $pid_)
[DeskWin]::TerminateProcess($p, [uint32]3221225477) | Out-Null
[DeskWin]::CloseHandle($p) | Out-Null
$back = Wait-Until { $w = Win 'Glassbar'; $w -ne [IntPtr]::Zero -and (Owner $w) -ne $pid_ -and (Win 'GlassbarBar') -ne [IntPtr]::Zero } 8000
Start-Sleep -Milliseconds 7000   # the old guard has looked once more by now
Check 'K15 crashed, Glassbar comes back by itself, the taskbar still hidden' ($back -and (Glassbar) -and -not [DeskWin]::IsWindowVisible((Explorer-Taskbar)))

# Killed: the guard gives the taskbar back.
# Only the dock's process: the guard (the same exe) must live on.
Stop-Process -Id (Owner (Win 'Glassbar')) -Force
Check 'K7 killed, the taskbar comes back (the guard)' (Wait-Until { [DeskWin]::IsWindowVisible((Explorer-Taskbar)) } 5000)
Start-Glassbar
Check 'K8 started again, the taskbar is hidden again' (Wait-Until { -not [DeskWin]::IsWindowVisible((Explorer-Taskbar)) } 4000)

# Quit from its own message: the taskbar comes back, then Glassbar is started again.
[DeskWin]::PostMessage((Win 'Glassbar'), 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
Check 'K9 quitting gives the taskbar back' (Wait-Until { -not (Glassbar) -and [DeskWin]::IsWindowVisible((Explorer-Taskbar)) } 5000)
Check 'K10 and nothing is held back' (-not (Test-Path (Join-Path $env:APPDATA 'glassbar\taskbar.txt')))
Start-Glassbar
Check 'K11 Glassbar is running again' ([bool](Glassbar))

$summary = "$($results.Count - $script:fails) of $($results.Count) passed"
$results.Add($summary)
$results | Set-Content (Join-Path $Out 'desktop.txt')
Write-Host $summary
exit $(if ($script:fails -eq 0) { 0 } else { 1 })
