<#
.SYNOPSIS
  Starts Glassbar the moment you sign in, or stops doing so.
.DESCRIPTION
  Windows starts the programs in the Run key one after another, some seconds after the desktop
  is up; until then the Windows key opens Windows' own Start menu. A sign-in task starts at once,
  at normal priority. This registers that task for the current user (no administrator rights),
  or removes it with -Off. Glassbar runs this script when it is installed, when "Start with
  Windows" is switched, and when it is uninstalled; it never runs while the dock is in use.
  Exit code 0 = done.
.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File signin.ps1 -Exe "$env:LOCALAPPDATA\Programs\Glassbar\Glassbar.exe"
.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File signin.ps1 -Off
#>
param([string]$Exe, [switch]$Off, [string]$Name = "Glassbar ($env:USERNAME)")
$ErrorActionPreference = 'Stop'
try {
  if ($Off) {
    if (Get-ScheduledTask -TaskName $Name -ErrorAction SilentlyContinue) {
      Unregister-ScheduledTask -TaskName $Name -Confirm:$false
    }
    exit 0
  }
  if (-not (Test-Path -LiteralPath $Exe)) { throw "no such file: $Exe" }
  $me = [Security.Principal.WindowsIdentity]::GetCurrent().Name
  $task = @{
    TaskName    = $Name
    Description = 'Starts the Glassbar dock at sign-in, before Windows'' own taskbar is needed.'
    Action      = New-ScheduledTaskAction -Execute "`"$Exe`"" -Argument '--signin' -WorkingDirectory (Split-Path $Exe)
    Trigger     = New-ScheduledTaskTrigger -AtLogOn -User $me
    Principal   = New-ScheduledTaskPrincipal -UserId $me -LogonType Interactive -RunLevel Limited
    # Priority 4 is a normal program's (the default, 7, is a background job's). No time limit:
    # by default Windows ends a task after three days.
    Settings    = New-ScheduledTaskSettingsSet -Priority 4 -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew
  }
  Register-ScheduledTask @task -Force | Out-Null
  exit 0
} catch {
  Write-Output "signin.ps1: $($_.Exception.Message)"
  exit 1
}
