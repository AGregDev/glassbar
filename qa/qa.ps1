<#
.SYNOPSIS
  Glassbar's automated QA run. Builds the release exe, starts it in QA mode (--qa: its own data
  folder in %TEMP%\glassbar-qa, its own window classes and mutex; Windows' taskbar, the Windows
  key and the real tray are left alone, and nothing is launched), opens made-up program windows
  (--standin), drives the dock, launcher, menus, previews and tray with posted messages, checks
  what the app reports in its log, saves screenshots to shots\, and measures start-up, memory
  and idle CPU. Writes shots\qa.txt. Exit code 0 = all pass.
.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File qa\qa.ps1
#>
param(
  [string]$Exe = "$env:LOCALAPPDATA\glassbar-build\target\release\glassbar.exe",
  [string]$Out = (Join-Path $PSScriptRoot '..\shots'),
  [switch]$NoBuild
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class QaWin {
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
}
'@

Add-Type @'
using System; using System.Runtime.InteropServices;
public static class QaThread {
  [DllImport("kernel32.dll")] static extern IntPtr OpenThread(uint access, bool inherit, uint id);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  [DllImport("ntdll.dll")] static extern int NtQueryInformationThread(IntPtr h, int what, out IntPtr value, int size, IntPtr got);
  // Where a thread started (ThreadQuerySetWin32StartAddress); 0 when it is gone.
  public static long Start(int id) {
    IntPtr h = OpenThread(0x40, false, (uint)id), a = IntPtr.Zero;
    if (h == IntPtr.Zero) return 0;
    NtQueryInformationThread(h, 9, out a, IntPtr.Size, IntPtr.Zero); CloseHandle(h);
    return a.ToInt64();
  }
}
'@

if (-not $NoBuild) {
  $env:Path = "$env:USERPROFILE\.cargo\bin;C:\tools\winlibs\mingw64\bin;$env:Path"
  $env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\glassbar-build\target"
  Push-Location (Join-Path $PSScriptRoot '..')
  # cargo writes its progress to stderr, which Windows PowerShell treats as an error.
  $ErrorActionPreference = 'Continue'
  cmd /c "cargo build --release 2>&1" | Out-Null
  $built = $LASTEXITCODE
  $ErrorActionPreference = 'Stop'
  Pop-Location
  if ($built -ne 0) { Write-Host 'FAIL  build'; exit 1 }
}

$qaDir = Join-Path $env:TEMP 'glassbar-qa'
$log = Join-Path $qaDir 'qa.log'
$json = Join-Path $qaDir 'glassbar.json'
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
Get-ChildItem $Out -Filter '*.png' -ErrorAction SilentlyContinue | Remove-Item -Force
$results = New-Object System.Collections.Generic.List[string]
$script:fails = 0

# Bringing a window forward needs a desktop someone is using: Windows refuses focus changes to a
# background program while no window is in front (a locked or sleeping screen, a remote
# session). Those checks are skipped then; qa\desktop.ps1 covers them on the installed build.
$script:skips = 0
function Check-Focus([string]$name, $ok, [string]$detail = '') {
  if ($script:interactive) { Check $name $ok $detail; return }
  $line = "SKIP  $name  (no window in front: the desktop is not in use)"
  $results.Add($line); Write-Host $line; $script:skips++
}

function Check([string]$name, $ok, [string]$detail = '') {
  $ok = [bool]$ok
  $mark = if ($ok) { 'PASS' } else { 'FAIL' }
  $line = if ($detail) { "$mark  $name  ($detail)" } else { "$mark  $name" }
  $results.Add($line)
  Write-Host $line
  if (-not $ok) { $script:fails++ }
}

# What a QA run must never touch: the real settings, start-with-Windows, the Start menu
# shortcut, the Installed apps entry, and Windows' taskbar (shown or hidden, and whether
# Glassbar holds its earlier setting).
function Fingerprint {
  $parts = @()
  $real = Join-Path $env:APPDATA 'glassbar\glassbar.json'
  $parts += if (Test-Path $real) { 'settings=' + (Get-FileHash $real).Hash } else { 'settings=none' }
  $parts += 'held=' + (Test-Path (Join-Path $env:APPDATA 'glassbar\taskbar.txt'))
  $run = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -ErrorAction SilentlyContinue
  if ($run) { $parts += 'run=' + (($run.PSObject.Properties | Where-Object { $_.Name -notlike 'PS*' } | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ';') }
  $parts += 'task=' + [bool](Get-ScheduledTask -TaskName "Glassbar ($env:USERNAME)" -ErrorAction SilentlyContinue)
  $parts += 'link=' + (Test-Path (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Glassbar.lnk'))
  $parts += 'uninstall=' + (Test-Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Glassbar')
  $tray = [QaWin]::FindWindow('Shell_TrayWnd', [NullString]::Value)
  $parts += 'taskbar=' + ($tray -ne [IntPtr]::Zero -and [QaWin]::IsWindowVisible($tray))
  $parts -join '|'
}

# Messages (WM_APP + n, as main.rs numbers them) and the dock's spot codes (ui::Spot).
$M = @{ Win = 0x8000 + 60; Click = 0x8000 + 61; Hover = 0x8000 + 62; Cmd = 0x8000 + 63; Drag = 0x8000 + 64;
        Popup = 0x8000 + 65; State = 0x8000 + 66; Wheel = 0x8000 + 67; Row = 0x8000 + 68; WinNum = 0x8000 + 69;
        Desktop = 0x8000 + 70; Point = 0x8000 + 71; Flash = 0x8000 + 81 }
$Spot = @{ Launcher = 1000; TaskView = 1001; Chevron = 1002; Net = 1003; Volume = 1004; Battery = 1005; Clock = 1006; Media = 1007; MediaPlay = 1008; Sofa = 1009; Control = 1010; Tray = 2000 }
# The control center's and calendar's buttons (ui::tile), and how a QA message names them.
$Tile = @{ Wifi = 0; Bluetooth = 1; Mute = 2; Capture = 3; Settings = 4; Power = 5; Previous = 7; Play = 8; Next = 9; Notifications = 10; Today = 11; Sound = 13; Back = 14; Dock = 16; MoreNetwork = 21; MoreTaskbar = 22; WifiSwitch = 23 }
$PopupAs = @{ Tile = 3; Slider = 4; Month = 5; Output = 6; AppMute = 7; Power = 8; Menu = 9; Wired = 10; Wlan = 11; Setting = 12; Engine = 13 }
$Press = @{ Left = 0; Middle = 1; Right = 2; Shift = 3; Double = 4; CtrlShift = 5 }
$Cmd = @{ OpenNew = 1; Pin = 2; Close = 3; AutoHide = 22; AllDisplays = 23; Autostart = 24; Google = 26; Bing = 25; Quit = 29; DockSettings = 30 }

function Post([IntPtr]$h, [int]$msg, [int64]$w = 0, [int64]$l = 0) {
  [QaWin]::PostMessage($h, [uint32]$msg, [IntPtr]$w, [IntPtr]$l) | Out-Null
}
function Main-Post([int]$msg, [int64]$w = 0, [int64]$l = 0, [int]$wait = 300) {
  Post $script:main $msg $w $l
  Start-Sleep -Milliseconds $wait
}

function Log-Lines { @(Get-Content $log -ErrorAction SilentlyContinue) }
function Mark { $script:mark = (Log-Lines).Count }
# Log lines written since the last Mark.
function Since { @(Log-Lines | Select-Object -Skip $script:mark) }
function Logged([string]$pattern) { [bool](Since | Where-Object { $_ -match $pattern }) }

function State {
  Post $script:main $M.State
  Start-Sleep -Milliseconds 250
  $line = Log-Lines | Where-Object { $_ -match '^\s*\d+ state ' } | Select-Object -Last 1
  if ($line) { ($line -replace '^\s*\d+ state ', '') | ConvertFrom-Json } else { $null }
}
function Item-Index($s, [string]$name) {
  for ($i = 0; $i -lt $s.items.Count; $i++) { if ($s.items[$i].name -eq $name) { return $i } }
  -1
}
function Item($s, [string]$name) { $s.items | Where-Object { $_.name -eq $name } | Select-Object -First 1 }

$VK = @{ Enter = 0x0D; Esc = 0x1B; Back = 0x08; Down = 0x28; Up = 0x26 }
function Key([string]$k) {
  Post $script:launcher 0x0100 $VK[$k] 0
  Start-Sleep -Milliseconds 250
}
function Type-Text([string]$s) {
  foreach ($c in $s.ToCharArray()) { Post $script:launcher 0x0102 ([int]$c) 0; Start-Sleep -Milliseconds 40 }
  Start-Sleep -Milliseconds 250
}

function Shot([IntPtr]$win, [string]$name, [int]$settle = 400, [string]$dir = $Out) {
  Start-Sleep -Milliseconds $settle
  $r = New-Object QaWin+RECT
  [QaWin]::GetWindowRect($win, [ref]$r) | Out-Null
  if ($r.R - $r.L -le 0 -or $r.B - $r.T -le 0) { return }
  $bmp = New-Object System.Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  # PrintWindow has no desktop behind the glass: a mid-tone wallpaper stands in for it.
  $g.Clear([System.Drawing.Color]::FromArgb(255, 58, 74, 96))
  $hdc = $g.GetHdc()
  [QaWin]::PrintWindow($win, $hdc, 2) | Out-Null
  $g.ReleaseHdc($hdc); $g.Dispose()
  $bmp.Save((Join-Path $dir "$name.png"), [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
  # Where it was on the screen, for qa\media.ps1 (it places each shot on a backdrop).
  Set-Content (Join-Path $dir "$name.rect") "$($r.L),$($r.T),$($r.R),$($r.B)"
}

$standins = New-Object System.Collections.Generic.List[System.Diagnostics.Process]
function Standin([string]$name, [string[]]$more = @()) {
  # Start-Process joins its arguments with spaces and quotes nothing.
  $p = Start-Process $Exe -ArgumentList (@('--standin', "`"$name`"") + $more) -PassThru
  $standins.Add($p)
  for ($i = 0; $i -lt 30; $i++) {
    $h = [QaWin]::FindWindow('GlassbarStandin', $name)
    if ($h -ne [IntPtr]::Zero) { Start-Sleep -Milliseconds 300; return $h }
    Start-Sleep -Milliseconds 100
  }
  [IntPtr]::Zero
}
function Standin-Log([string]$name) { @(Get-Content (Join-Path $qaDir "standin-$name.log") -ErrorAction SilentlyContinue) }

function Start-Qa {
  $p = Start-Process $Exe -ArgumentList '--qa' -PassThru
  for ($i = 0; $i -lt 50; $i++) {
    $script:main = [QaWin]::FindWindow('GlassbarQA', [NullString]::Value)
    # The dock is the last window made, a moment after the main one.
    if ($script:main -ne [IntPtr]::Zero -and [QaWin]::FindWindow('GlassbarBarQA', [NullString]::Value) -ne [IntPtr]::Zero) { break }
    Start-Sleep -Milliseconds 100
  }
  $script:bar = [QaWin]::FindWindow('GlassbarBarQA', [NullString]::Value)
  $script:launcher = [QaWin]::FindWindow('GlassbarLauncherQA', [NullString]::Value)
  $script:popup = [QaWin]::FindWindow('GlassbarPopupQA', [NullString]::Value)
  $p
}

function Stop-All {
  foreach ($s in $standins) { if (-not $s.HasExited) { $s.Kill(); [void]$s.WaitForExit(3000) } }
  $standins.Clear()
  Get-Process glassbar -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe } | ForEach-Object { $_.Kill() }
}

# ---------------------------------------------------------------- start
Stop-All
$before = Fingerprint
$script:interactive = [QaWin]::GetForegroundWindow() -ne [IntPtr]::Zero
Remove-Item -Recurse -Force $qaDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $qaDir | Out-Null
$app = Start-Qa
Start-Sleep -Milliseconds 1500
$first = Log-Lines | Where-Object { $_ -match 'first frame (\d+) ms' } | Select-Object -First 1
$ms = if ($first -match 'first frame (\d+) ms') { [int]$Matches[1] } else { 99999 }
Check 'S1 starts, first frame under 1 s' ($ms -lt 1000) "$ms ms"
Check 'S2 the dock is up' ($script:bar -ne [IntPtr]::Zero -and [QaWin]::IsWindowVisible($script:bar))
for ($i = 0; $i -lt 60 -and -not (Log-Lines | Where-Object { $_ -match 'start menu: \d+ apps' }); $i++) { Start-Sleep -Milliseconds 250 }
$apps = (Log-Lines | Where-Object { $_ -match 'start menu: (\d+) apps' } | Select-Object -Last 1) -replace '.*start menu: (\d+) apps.*', '$1'
Check 'S3 the Start menu is read' ([int]$apps -gt 0) "$apps apps"

# ---------------------------------------------------------------- dock
$notes = Standin 'Notes' @('--tray', '--icon', "$env:windir\System32\notepad.exe")
$mail = Standin 'Mail' @('--aumid', 'Glassbar.QA.Mail', '--icon', '"C:\Program Files\Windows Mail\wab.exe"')
Start-Sleep -Milliseconds 500
$s = State
Check 'D1 open windows get buttons' ((Item $s 'Notes') -and (Item $s 'Mail')) (($s.items | ForEach-Object { $_.name }) -join ', ')
$notes2 = Standin 'Notes 2' @('--icon', "$env:windir\System32\notepad.exe")
$s = State
Check 'D2 windows of one program share a button; an app ID keeps its own' ((Item $s 'Notes').windows -eq 2 -and (Item $s 'Mail').windows -eq 1 -and -not (Item $s 'Notes 2')) "Notes $((Item $s 'Notes').windows), Mail $((Item $s 'Mail').windows)"
Check 'D3 buttons have icons' (@($s.items | Where-Object { -not $_.icon }).Count -eq 0)
Shot $script:bar 'dock'

$ni = Item-Index $s 'Notes'
Mark; Main-Post $M.Click $ni $Press.Left 700
$s = State
Check-Focus 'D4 a click brings the window forward' ((Logged 'action activate Notes') -and (Item $s 'Notes').active)
$firstWin = (Since | Where-Object { $_ -match 'action activate Notes (\d)' } | Select-Object -Last 1) -replace '.*Notes (\d).*', '$1'
Mark; Main-Post $M.Click $ni $Press.Left 700
$nextWin = (Since | Where-Object { $_ -match 'action activate Notes (\d)' } | Select-Object -Last 1) -replace '.*Notes (\d).*', '$1'
Check-Focus 'D5 a click on the window in front goes to its next window' ($firstWin -ne $nextWin -and $nextWin -ne '') "window $firstWin, then $nextWin"

$mi = Item-Index (State) 'Mail'
Mark; Main-Post $M.Click $mi $Press.Left 700
Mark; Main-Post $M.Click $mi $Press.Left 700
Check-Focus 'D6 a click on a single window in front minimizes it' ((Logged 'action minimize Mail') -and ((Standin-Log 'Mail') -contains 'minimized'))

Post $mail $M.Flash
Start-Sleep -Milliseconds 700
$s = State
Check 'D7 a window asking for attention flashes its button' ((Item $s 'Mail').flashing)
Mark; Main-Post $M.WinNum ($mi + 1) 0 700
$s = State
Check-Focus 'D8 Win+number opens that button' ((Logged 'action activate Mail') -and -not (Item $s 'Mail').flashing)

Mark; Main-Post $M.Click $mi $Press.Middle
Check 'D9 middle click opens a new window' (Logged 'action launch')
Mark; Main-Post $M.Click $mi $Press.CtrlShift
Check 'D10 Ctrl+Shift+click runs as administrator' (Logged 'action launch-admin')
$s = State
Mark; Main-Post $M.Click $Spot.Sofa $Press.Left
Check 'D11 the Sofa button opens Sofa' ($s.sofa.shown -and (Logged 'action launch.*Sofa\.exe'))

# The pointer's weight on the glass: the dock's top edge swells up under the pointer; moving
# on, the swell lags behind (a spring) and settles under it; pressing pushes it in; it goes
# when the pointer leaves.
if ($env:GLASSBAR_MEDIA) {
  # qa\media.ps1: frames of the swell following the pointer along the dock, and a press.
  $demo = Join-Path $Out 'demo'
  Remove-Item $demo -Recurse -Force -ErrorAction SilentlyContinue
  New-Item -ItemType Directory $demo | Out-Null
  $count = @((State).items).Count
  $f = 0
  $steps = @(0) + (1..([math]::Min($count, 6) - 1)) + @(([math]::Min($count, 6) - 2)..0)
  foreach ($n in $steps) {
    Main-Post $M.Hover $n 0 0
    for ($k = 0; $k -lt 6; $k++) { Shot $script:bar ('{0:D3}' -f $f) 30 $demo; $f++ }
  }
  Main-Post $M.Point 1 0 0
  for ($k = 0; $k -lt 10; $k++) { Shot $script:bar ('{0:D3}' -f $f) 30 $demo; $f++ }
  Main-Post $M.Point 0 0 0
  for ($k = 0; $k -lt 12; $k++) { Shot $script:bar ('{0:D3}' -f $f) 30 $demo; $f++ }
}
Main-Post $M.Hover 0 0 900
$s0 = State
Check 'D12 the glass swells under the pointer' ($s0.weight.on -eq 1 -and $s0.weight.swell -gt 4 -and $s0.weight.room -gt $s0.weight.swell) ($s0.weight | ConvertTo-Json -Compress)
Main-Post $M.Hover 1 0 70
$s1 = State
Start-Sleep -Milliseconds 900
$s2 = State
Check 'D13 moving on, the swell lags behind like liquid' ($s1.weight.x -gt $s0.weight.x -and $s1.weight.x -lt $s2.weight.x - 10) ("from $($s0.weight.x) px: $($s1.weight.x) px after 70 ms, then $($s2.weight.x) px")
Check 'D14 and settles under the pointer' ($s2.weight.x -gt $s0.weight.x + 40 -and [math]::Abs($s2.weight.swell - $s0.weight.swell) -le 1) ($s2.weight | ConvertTo-Json -Compress)
Main-Post $M.Point 1 0 900
$s = State
Check 'D15 pressing pushes the glass in' ($s.weight.swell -lt 0) ($s.weight | ConvertTo-Json -Compress)
Main-Post $M.Point 0 0 100
Main-Post $M.Hover 9999 0 900
$s = State
Check 'D16 it goes when the pointer leaves' ($s.weight.on -eq 0 -and $s.weight.swell -eq 0) ($s.weight | ConvertTo-Json -Compress)
# Previews: hover, then close one window from its preview.
Main-Post $M.Hover $ni 0 600
$s = State
Check 'P-1 hovering shows each window''s preview' ($s.popup.previews.Count -eq 2) (($s.popup.previews) -join ', ')
Shot $script:popup 'previews'
$at = [array]::IndexOf(@($s.popup.previews), 'Notes 2')
Mark; Main-Post $M.Popup $at 1 900
$s = State
Check 'P-2 a preview''s close button closes that window' ((Standin-Log 'Notes 2') -contains 'close' -and (Item $s 'Notes').windows -eq 1)
Main-Post $M.Hover 9999 0

# Menu, pinning, reordering.
$s = State; $ni = Item-Index $s 'Notes'
Main-Post $M.Click $ni $Press.Right
$s = State
$texts = @($s.menu | ForEach-Object { $_.text })
Check 'M1 a button''s menu: new window, pin, close' (($texts -contains 'Notes') -and ($texts -contains 'Pin to dock') -and ($texts -contains 'Close window')) ($texts -join ' / ')
Check 'M5 menus are Glassbar''s own glass, not Windows'' menus' (@($s.popup.menu).Count -ge 3) "$($s.popup | ConvertTo-Json -Compress)"
Shot $script:popup 'menu'
Main-Post $M.Cmd $Cmd.Pin
$s = State
$pins = @((Get-Content $json -Raw | ConvertFrom-Json).pins)
Check 'M2 pinning saves the pin' ((Item $s 'Notes').pinned -and $pins.Count -eq 1)
$mi = Item-Index $s 'Mail'
Main-Post $M.Click $mi $Press.Right
Main-Post $M.Cmd $Cmd.Pin
$s = State
Check 'M3 pinned buttons come first, in pin order' ($s.items[0].name -eq 'Notes' -and $s.items[1].name -eq 'Mail' -and $s.items[1].pinned)
Main-Post $M.Drag 0 1
$s = State
$pins = @((Get-Content $json -Raw | ConvertFrom-Json).pins | ForEach-Object { $_.name })
Check 'M4 dragging reorders pins, and the order is saved' ($s.items[0].name -eq 'Mail' -and $pins[0] -eq 'Mail') ($pins -join ', ')

# ---------------------------------------------------------------- tray
$s = State
$tip = @($s.tray | Where-Object { $_.tip -eq 'Notes tray' })
Check 'T1 a program''s tray icon appears on the dock' ($tip.Count -eq 1)
$shown = @($s.tray | Where-Object { $_.shown })
$ti = [array]::IndexOf(@($shown | ForEach-Object { $_.tip }), 'Notes tray')
if ($ti -ge 0) {
  Mark; Main-Post $M.Click ($Spot.Tray + $ti) $Press.Left 700
  Check 'T2 clicking a tray icon tells its program' (@(Standin-Log 'Notes' | Where-Object { $_ -match '^tray message' }).Count -gt 0) ((Standin-Log 'Notes') -join '; ')
} else {
  Main-Post $M.Click $Spot.Chevron $Press.Left 500
  $s = State
  Check 'T3 hidden tray icons are behind the arrow' ($s.popup.overflow -ge 1)
  Shot $script:popup 'overflow'
  Main-Post $M.Click $Spot.Chevron $Press.Left 300
}

# ---------------------------------------------------------------- status and system buttons
Mark; Main-Post $M.Click $Spot.Control $Press.Left 600
$s = State
$cc = $s.popup.control
Check 'B1 the quick settings button opens the control center' ($cc -and $cc.network -eq 'Home' -and @($cc.tiles).Count -ge 8) "tiles $(@($cc.tiles) -join ',')"
Check 'B5 the control center has no small tiles (microphone, stay awake, dark mode, project)' (-not (@($cc.tiles) | Where-Object { $_ -ge 17 -and $_ -le 20 })) "tiles $(@($cc.tiles) -join ',')"
Shot $script:popup 'control'
# The network and speaker icons open their own pages; from one page another button turns to its
# page in one click, and only that button shows as on.
Main-Post $M.Click $Spot.Control $Press.Left 400
Main-Post $M.Click $Spot.Net $Press.Left 600
$s = State
Check 'B7 the network icon opens the network page' ($null -ne $s.popup.network -and $s.pageSpot -eq $Spot.Net) "$($s.popup | ConvertTo-Json -Compress -Depth 3) on $($s.pageSpot)"
Main-Post $M.Click $Spot.Volume $Press.Left 600
$s = State
Check 'B8 from the network page, one click on the speaker turns to the sound page' ($null -ne $s.popup.sound -and $s.pageSpot -eq $Spot.Volume) "$($s.popup | ConvertTo-Json -Compress -Depth 3) on $($s.pageSpot)"
Main-Post $M.Click $Spot.Control $Press.Left 600
$s = State
Check 'B9 the quick settings button turns it to the quick settings, no Back needed' ($null -ne $s.popup.control -and $s.pageSpot -eq $Spot.Control) "$($s.popup.Keys) on $($s.pageSpot)"
Main-Post $M.Click $Spot.Control $Press.Left 400
$s = State
Check 'B10 a second click on the same button closes it' ($null -eq $s.popup)
Main-Post $M.Click $Spot.Control $Press.Left 600
Mark; Main-Post $M.Popup $Tile.Bluetooth $PopupAs.Tile 400
$s = State
Check 'C4 the Bluetooth tile switches the radio' ((Logged 'action radio Bluetooth on') -and $s.popup.control.bluetooth -eq $true)
Mark; Main-Post $M.Popup 25 $PopupAs.Slider 300
$s = State
Check 'C5 the volume slider sets the volume' ((Logged 'action set-volume 25') -and $s.popup.control.volume -eq 25)
Mark; Main-Post $M.Popup (1000 + 40) $PopupAs.Slider 300
Check 'C6 the brightness slider sets the brightness' (Logged 'action brightness 40')
Mark; Main-Post $M.Popup $Tile.Mute $PopupAs.Tile 300
$s = State
Check 'C7 mute' ((Logged 'action mute') -and $s.popup.control.muted -eq $true)
Main-Post $M.Popup $Tile.Mute $PopupAs.Tile 300
$s = State
Check 'C7 a second click unmutes' ($s.popup.control.muted -eq $false -and $s.popup.control.volume -eq 25)
Mark; Main-Post $M.Popup $Tile.Play $PopupAs.Tile 300
$s = State
Check 'C8 play and pause what is playing' ((Logged 'action media toggle') -and $s.playing.playing -eq $false)
Mark; Main-Post $M.Click $Spot.Volume $Press.Left 500
$s = State
$snd = $s.popup.sound
Check 'C13 the speaker opens the sound panel' ($snd -and @($snd.outputs).Count -eq 3 -and $snd.default -eq 'Speakers' -and @($snd.apps).Count -eq 3 -and $snd.apps[0].name -eq 'System sounds') "outputs $(@($snd.outputs) -join ','); apps $(@($snd.apps | ForEach-Object { $_.name }) -join ',')"
Shot $script:popup 'sound'
Mark; Main-Post $M.Popup 1 $PopupAs.Output 300
$s = State
Check 'C14 picking an output makes it the default' ((Logged 'action output Headphones') -and $s.popup.sound.default -eq 'Headphones') "$($s.popup.sound.default)"
Mark; Main-Post $M.Popup (17 * 1000 + 30) $PopupAs.Slider 300
$s = State
Check 'C15 an app''s slider sets its volume' ((Logged 'action app-volume Music 30') -and $s.popup.sound.apps[1].volume -eq 30)
Mark; Main-Post $M.Popup 1 $PopupAs.AppMute 300
$s = State
Check 'C16 an app''s mute button' ((Logged 'action app-mute Music on') -and $s.popup.sound.apps[1].muted -eq $true)
$s = State
Check 'C17 the sound panel stands alone: no back arrow' ($null -ne $s.popup.sound -and -not $s.popupBack)
Mark; Main-Post $M.Popup 60 $PopupAs.Slider 300
$s = State
Check 'C24 the sound panel has the volume slider too' ((Logged 'action set-volume 60') -and $s.popup.sound.volume -eq 60) "$($s.popup.sound.volume)"
# The network panel: wired adapters and Wi-Fi networks, switched here.
Main-Post $M.Click $Spot.Net $Press.Left 500
$s = State
$net = $s.popup.network
Check 'N1 the network icon opens the network panel: wired and Wi-Fi, no back arrow' ((-not $s.popupBack) -and $net -and @($net.wired).Count -eq 1 -and @($net.wlans).Count -eq 4 -and $net.wlans[0].connected) "$($net | ConvertTo-Json -Compress -Depth 4)"
Shot $script:popup 'network'
Mark; Main-Post $M.Popup 0 $PopupAs.Wired 300
$s = State
Check 'N2 the wired switch turns the adapter off' ((Logged 'action wired Ethernet off') -and $s.popup.network.wired[0].enabled -eq $false)
Main-Post $M.Popup 0 $PopupAs.Wired 300
Mark; Main-Post $M.Popup 1 $PopupAs.Wlan 400
$s = State
Check 'N3 a saved Wi-Fi network is joined from the page' ((Logged 'action wifi-join Studio') -and $s.popup.network.wlans[1].connected)
Mark; Main-Post $M.Popup $Tile.WifiSwitch $PopupAs.Tile 300
Check 'N4 the page''s Wi-Fi switch turns the radio' (Logged 'action radio Wifi off')
Main-Post $M.Popup $Tile.WifiSwitch $PopupAs.Tile 300
Main-Post $M.Click $Spot.Control $Press.Left 500
$s = State
Check 'C23 the control center''s Wi-Fi and Bluetooth tiles are plain switches (no arrows into other panels)' ($null -ne $s.popup.control -and -not (@($s.popup.control.tiles) | Where-Object { $_ -in 6, 12, 13 })) "tiles $(@($s.popup.control.tiles) -join ',')"
# The dock page, from the dock's menu (Dock settings).
Main-Post $M.Cmd $Cmd.DockSettings 0 400
$s = State
Check 'O1 Dock settings opens the dock page' ($s.popup.dock.switches -eq 4 -and $s.popup.dock.engines -eq 4) "$($s.popup | ConvertTo-Json -Compress)"
Shot $script:popup 'dock-settings'
Main-Post $M.Popup 0 $PopupAs.Setting 400
$set = (Get-Content $json -Raw | ConvertFrom-Json).settings
$s = State
Check 'O2 Always show the dock is a switch on the page, saved' ($set.autoHide -eq $false -and $null -ne $s.popup.dock)
Main-Post $M.Popup 0 $PopupAs.Setting 400
Main-Post $M.Popup 2 $PopupAs.Engine 300
$set = (Get-Content $json -Raw | ConvertFrom-Json).settings
Check 'O3 the web search engine is picked on the page' ($set.autoHide -eq $true -and $set.webSearch -match 'duckduckgo') "$($set | ConvertTo-Json -Compress)"
Main-Post $M.Popup 0 $PopupAs.Engine 300
Main-Post $M.Popup 3 $PopupAs.Setting 300
$set = (Get-Content $json -Raw | ConvertFrom-Json).settings
Check 'O4 Show over full-screen windows is a switch on the page, saved' ($set.overFullScreen -eq $true -and $null -ne $s.popup.dock)
Main-Post $M.Popup 3 $PopupAs.Setting 300
# Always show rebuilds the docks (WM_SCREENS): the dock's window is a new one now.
$script:bar = [QaWin]::FindWindow('GlassbarBarQA', [NullString]::Value)
Main-Post $M.Popup $Tile.Back $PopupAs.Tile 300
Main-Post $M.Popup $Tile.Power $PopupAs.Tile 300
$s = State
Check 'C19 power opens a page of five' ($s.popup.power.back -eq $true -and $s.popup.power.rows -eq 5) "$($s.popup.power | ConvertTo-Json -Compress)"
Shot $script:popup 'power'
Mark; Main-Post $M.Popup 2 $PopupAs.Power 300
$s = State
Check 'C20 a power row does it and everything goes away' ((Logged 'action power Sleep') -and $null -eq $s.popup)
Main-Post $M.Click $Spot.Control $Press.Left 400
Mark; Main-Post $M.Click $Spot.Control $Press.Left 400
$s = State
Check 'C9 a second click closes the control center' ($null -eq $s.popup)
Main-Post $M.Click $Spot.Control $Press.Left 400
Main-Post $M.Win 0 0 400
$s = State
Check 'C18 Start with the control center open closes it, without opening the search' ($null -eq $s.popup -and -not $s.launcher.open)
# ---------------------------------------------------------------- controller (pad::WM_PAD)
$Pad = @{ Msg = 0x8000 + 32; Guide = 1; A = 2; B = 4; Left = 8; Right = 16; Up = 32; Down = 64; Menu = 128 }
Main-Post $Pad.Msg $Pad.Guide 0 300
$s = State
Check 'G1 the PS button puts a focus ring on the dock' ($null -ne $s.pad) "$($s.pad)"
Shot $script:bar 'dock-controller'
$first = $s.pad
Main-Post $Pad.Msg $Pad.Right 0 200
$s = State
Check 'G2 the d-pad moves the ring' ($null -ne $s.pad -and $s.pad -ne $first) "$first -> $($s.pad)"
for ($k = 0; $k -lt 8 -and $s.pad -ge 1000; $k++) { Main-Post $Pad.Msg $Pad.Right 0 150; $s = State }
Mark; Main-Post $Pad.Msg $Pad.A 0 400
$s = State
Check 'G3 cross presses the app the ring is on and the ring goes' ((Logged 'click Item\(\d+\) Left') -and $null -eq $s.pad)
Main-Post $Pad.Msg $Pad.Guide 0 300
Main-Post $Pad.Msg $Pad.B 0 300
$s = State
Check 'G4 circle puts the dock away' ($null -eq $s.pad)
Main-Post $Pad.Msg $Pad.Menu 0 400
Main-Post $Pad.Msg $Pad.Down 0 200
$s = State
$sel = $s.launcher.sel
Main-Post $Pad.Msg $Pad.B 0 300
$s2 = State
Check 'G5 options opens the launcher, the d-pad moves in it, circle closes it' ($sel -eq 1 -and -not $s2.launcher.open) "sel $sel"
Mark; Main-Post $M.Click $Spot.Clock $Press.Left 600
$s = State
Check 'B2 the clock opens the calendar' ($s.popup.calendar -and $s.popup.calendar.title -eq 'December 2026') "$($s.popup.calendar.title)"
Shot $script:popup 'calendar'
Main-Post $M.Popup 2 $PopupAs.Month 300
$s = State
Check 'C10 the calendar moves to the next month' ($s.popup.calendar.month -eq 1 -and $s.popup.calendar.title -eq 'January 2027') "$($s.popup.calendar.title)"
Mark; Main-Post $M.Popup $Tile.Notifications $PopupAs.Tile 300
Check 'C11 notifications are one click away' (Logged 'action open ms-actioncenter:$')
Mark; Main-Post $M.Click $Spot.MediaPlay $Press.Left 300
Check 'C12 the dock''s play button plays and pauses' (Logged 'action media toggle')
Mark; Main-Post $M.Wheel $Spot.Volume 120
Check 'B3 the wheel over volume changes it' (Logged 'action volume \+')
$s = State
Check 'B4 the dock has a Start button, leftmost, and no Task View' (@($s.spots)[0] -eq $Spot.Launcher -and -not (@($s.spots) -contains $Spot.TaskView)) "$(@($s.spots) -join ',')"
Main-Post $M.Click $Spot.Launcher $Press.Left 600
$s = State
Main-Post $M.Click $Spot.Launcher $Press.Left 400
$s2 = State
Check 'B11 a click on Start opens the launcher, a second click closes it' ($s.launcher.open -and -not $s2.launcher.open)
Mark; Main-Post $M.Click $Spot.Launcher $Press.Right
Check 'B12 a right click on Start opens Windows'' quick link menu (Win+X)' (Logged 'action keys \[91, 88\]')
Mark; Main-Post $M.Desktop
Check 'B6 show desktop' (Logged 'action keys \[91, 68\]')

# A maximized window in front: the always-shown dock steps aside, and comes back once it is not.
[void][QaWin]::ShowWindow($notes, 3)
Start-Sleep -Milliseconds 900
$s = State
Check-Focus 'B13 a maximized window in front hides the dock' ($s.docks[0].maxed -and -not $s.docks[0].shown) "$($s.docks | ConvertTo-Json -Compress)"
[void][QaWin]::ShowWindow($notes, 9)
Start-Sleep -Milliseconds 900
$s = State
Check 'B14 restored, the dock is back' (-not $s.docks[0].maxed -and $s.docks[0].shown) "$($s.docks | ConvertTo-Json -Compress)"

# ---------------------------------------------------------------- launcher
Main-Post $M.Win 0 0 600
$s = State
Check 'L1 the Windows key opens the launcher with every app' ($s.launcher.open -and ($s.launcher.sections -contains 'All apps') -and $s.launcher.rows.Count -gt 0)
$fg = [QaWin]::GetForegroundWindow()
Check-Focus 'L2 the search box has the keyboard' ($fg -eq $script:launcher)
Shot $script:launcher 'launcher'
Type-Text 'calc'
$s = State
Check 'L3 typing finds an app' ($s.launcher.rows[0].name -match 'Calculator' -and $s.launcher.rows[0].kind -eq 'App') "$($s.launcher.rows[0].name)"
Shot $script:launcher 'launcher-search'
Mark; Key Enter
$s = State
Check 'L4 Enter opens the top result and closes the launcher' ((Logged 'launcher run Calculator') -and (Logged 'action launch') -and -not $s.launcher.open)
Main-Post $M.Win
$s = State
Check 'L5 apps opened lately come first' ($s.launcher.sections -contains 'Recent' -and $s.launcher.rows[0].name -match 'Calculator')
Type-Text 'bluetooth'
$s = State
Check 'L6 Settings pages are found' (@($s.launcher.rows | Where-Object { $_.kind -eq 'Settings' }).Count -gt 0) "$($s.launcher.rows[0].name)"
Key Back; Key Back
Check 'L7 Backspace edits the search' ((State).launcher.query -eq 'bluetoo')
Main-Post $M.Win; Main-Post $M.Win
Type-Text '2+3*4'
$s = State
Check 'L8 sums are worked out' ($s.launcher.rows[0].kind -eq 'Copy result' -and $s.launcher.rows[0].name -match '14') "$($s.launcher.rows[0].name)"
Mark; Key Enter
Check 'L9 Enter copies the result' (Logged 'action copy 14')
Main-Post $M.Win
Type-Text 'zqxv report'
$s = State
$kinds = @($s.launcher.rows | ForEach-Object { $_.kind })
Check 'L10 search can go on in Windows'' file search and the web' (($kinds -contains 'Files') -and ($kinds -contains 'Web')) ($kinds -join ', ')
Main-Post $M.Win; Main-Post $M.Win
Type-Text 'notepad'
Main-Post $M.Row 0 1
$s = State
$texts = @($s.menu | ForEach-Object { $_.text })
Check 'L11 an app''s menu offers pinning and administrator' (($texts -contains 'Pin to dock') -and ($texts -contains 'Run as administrator')) ($texts -join ' / ')
Main-Post $M.Cmd $Cmd.Pin
Key Esc
$s = State
Check 'L12 Esc closes the launcher; the pinned app is on the dock' (-not $s.launcher.open -and @($s.items | Where-Object { $_.pinned -and $_.name -match 'Notepad' }).Count -eq 1)

# ---------------------------------------------------------------- settings
# A right click on Task View is the dock's menu alone, not Task View too.
Mark; Main-Post $M.Click $Spot.TaskView $Press.Right
$s = State
Check 'M6 a right click on the dock''s free space shows only its menu' ((@($s.menu).Count -ge 3) -and -not (Logged 'action keys')) "$(@($s.menu).Count) rows"
Main-Post $M.Click $Spot.Clock $Press.Right
$s = State
$texts = @($s.menu | ForEach-Object { $_.text })
Check 'C1 the dock''s menu: Task Manager, Dock settings, Quit, no Taskbar settings' (($texts -contains 'Task Manager') -and -not ($texts -contains 'Taskbar settings') -and ($texts -contains 'Quit Glassbar')) ($texts -join ' / ')
Check 'C21 the dock''s menu: Always show the dock and Dock settings' (($texts -contains 'Always show the dock') -and ($texts -contains 'Dock settings')) ($texts -join ' / ')
Shot $script:popup 'menu-dock'
Main-Post $M.Cmd $Cmd.DockSettings 400
$s = State
Check 'C22 Dock settings opens the dock page' ($null -ne $s.popup.dock)
Main-Post $M.Click $Spot.Clock $Press.Left 300
Main-Post $M.Click $Spot.Clock $Press.Left 300
Main-Post $M.Click $Spot.Clock $Press.Right
Main-Post $M.Cmd $Cmd.AutoHide
Main-Post $M.Click $Spot.Clock $Press.Right
Main-Post $M.Cmd $Cmd.Google
$set = (Get-Content $json -Raw | ConvertFrom-Json).settings
# Auto-hide is on by default: the first toggle turns it off.
Check 'C2 settings are saved' ($set.autoHide -eq $false -and $set.webSearch -match 'google')
Main-Post $M.Click $Spot.Clock $Press.Right
Main-Post $M.Cmd $Cmd.AutoHide
Check 'C3 a setting turns back on' ((Get-Content $json -Raw | ConvertFrom-Json).settings.autoHide -eq $true)

# ---------------------------------------------------------------- closing windows
$s = State; $ni = Item-Index $s 'Notes'
Main-Post $M.Click $ni $Press.Right
Main-Post $M.Cmd $Cmd.Close 900
$s = State
Check 'W1 Close window closes it; the pin stays' ((Standin-Log 'Notes') -contains 'close' -and (Item $s 'Notes').windows -eq 0 -and (Item $s 'Notes').pinned)
Main-Post $M.Click (Item-Index $s 'Notes') $Press.Right
Main-Post $M.Cmd $Cmd.Pin
$s = State
Check 'W2 unpinning a closed app removes its button' (-not (Item $s 'Notes'))

# ---------------------------------------------------------------- performance
Start-Sleep -Seconds 2
$app.Refresh()
$cpu0 = $app.TotalProcessorTime.TotalMilliseconds
Start-Sleep -Seconds 5
$app.Refresh()
$idle = ($app.TotalProcessorTime.TotalMilliseconds - $cpu0) / 5000 * 100 / [Environment]::ProcessorCount
$mb = [math]::Round($app.PrivateMemorySize64 / 1MB, 1)
Check 'F1 private memory under 60 MB' ($mb -lt 60) "$mb MB"
Check 'F2 idle CPU under 0.5 %' ($idle -lt 0.5) ("{0:N2} %" -f $idle)
# The graphics driver keeps a pool of threads in every program that draws, as many as it likes:
# they are told apart by the module they started in, and not counted.
$drivers = @($app.Modules | Where-Object { $_.FileName -like '*\DriverStore\*' } | ForEach-Object { , @($_.BaseAddress.ToInt64(), ($_.BaseAddress.ToInt64() + $_.ModuleMemorySize)) })
$own = @($app.Threads | Where-Object { $a = [QaThread]::Start($_.Id); -not ($drivers | Where-Object { $a -ge $_[0] -and $a -lt $_[1] }) }).Count
Check 'F3 threads, without the graphics driver''s' ($own -le 10) "$own, $($app.Threads.Count) with them"

# ---------------------------------------------------------------- quitting
Mark; Main-Post $M.Click $Spot.Clock $Press.Right
Main-Post $M.Cmd $Cmd.Quit 0
$quitOk = $app.WaitForExit(3000)
Copy-Item $log (Join-Path $Out 'qa-run.log') -ErrorAction SilentlyContinue
Check 'Q1 Quit closes Glassbar' $quitOk
$clean = 0
for ($i = 0; $i -lt 10; $i++) {
  $p = Start-Qa
  Start-Sleep -Milliseconds 600
  Post $script:main 0x0010
  if ($p.WaitForExit(3000) -and $p.ExitCode -eq 0) { $clean++ } elseif (-not $p.HasExited) { $p.Kill() }
}
Check 'Q2 starts and quits cleanly ten times' ($clean -eq 10) "$clean of 10"

Stop-All
Start-Sleep -Milliseconds 500
$after = Fingerprint
Check 'X1 nothing outside the QA folder changed' ($before -eq $after) $(if ($before -ne $after) { "before $before, after $after" } else { '' })

$checked = $results.Count - $script:skips
$summary = "$($checked - $script:fails) of $checked passed" + $(if ($script:skips) { ", $($script:skips) skipped" } else { '' })
$results.Add($summary)
$results | Set-Content (Join-Path $Out 'qa.txt')
Write-Host $summary
exit $(if ($script:fails -eq 0) { 0 } else { 1 })
