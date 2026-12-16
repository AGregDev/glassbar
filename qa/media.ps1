<#
  README pictures: runs the QA build over a backdrop drawn here (not this PC's wallpaper, and
  with only Windows' built-in apps listed), then places each shot where it was on the screen,
  over the backdrop, and writes docs\screenshots\*.jpg and docs\demo.webp (the swell following
  the pointer along the dock, and a press).

  powershell -NoProfile -ExecutionPolicy Bypass -File qa\media.ps1

  Needs ffmpeg on PATH for the animation.
#>
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
$Root = Split-Path $PSScriptRoot -Parent
$Shots = Join-Path $Root 'shots'
$Docs = Join-Path $Root 'docs'
$Media = Join-Path $Shots 'media'
New-Item -ItemType Directory -Force $Media, (Join-Path $Docs 'screenshots') | Out-Null

# ---------------------------------------------------------------- the backdrop
# Dusk over water, in soft light: a deep slate sky, a low amber sun glow, teal and rose haze.
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$W = $screen.Width; $H = $screen.Height
$backdrop = Join-Path $Media 'backdrop.png'
$bmp = New-Object System.Drawing.Bitmap $W, $H
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.SmoothingMode = 'AntiAlias'
$sky = New-Object System.Drawing.Drawing2D.LinearGradientBrush (New-Object System.Drawing.Rectangle 0, 0, $W, $H), ([System.Drawing.Color]::FromArgb(255, 18, 24, 36)), ([System.Drawing.Color]::FromArgb(255, 44, 40, 48)), 90.0
$g.FillRectangle($sky, 0, 0, $W, $H)
function Glow([double]$cx, [double]$cy, [double]$rx, [double]$ry, [System.Drawing.Color]$c) {
  $path = New-Object System.Drawing.Drawing2D.GraphicsPath
  $path.AddEllipse([float]($cx - $rx), [float]($cy - $ry), [float](2 * $rx), [float](2 * $ry))
  $brush = New-Object System.Drawing.Drawing2D.PathGradientBrush $path
  $brush.CenterColor = $c
  $brush.SurroundColors = @([System.Drawing.Color]::FromArgb(0, $c.R, $c.G, $c.B))
  $script:g.FillPath($brush, $path)
  $brush.Dispose(); $path.Dispose()
}
Glow ($W * 0.50) ($H * 0.78) ($W * 0.55) ($H * 0.45) ([System.Drawing.Color]::FromArgb(200, 240, 162, 75))
Glow ($W * 0.50) ($H * 0.80) ($W * 0.18) ($H * 0.16) ([System.Drawing.Color]::FromArgb(230, 255, 214, 150))
Glow ($W * 0.18) ($H * 0.35) ($W * 0.35) ($H * 0.40) ([System.Drawing.Color]::FromArgb(150, 47, 143, 157))
Glow ($W * 0.86) ($H * 0.30) ($W * 0.30) ($H * 0.35) ([System.Drawing.Color]::FromArgb(120, 190, 96, 110))
# The water: darker below the horizon, with streaks of the sun on it.
$sea = New-Object System.Drawing.Drawing2D.LinearGradientBrush (New-Object System.Drawing.Rectangle 0, ([int]($H * 0.82)), $W, ([int]($H * 0.18) + 1)), ([System.Drawing.Color]::FromArgb(140, 10, 14, 22)), ([System.Drawing.Color]::FromArgb(235, 8, 10, 16)), 90.0
$g.FillRectangle($sea, 0, [int]($H * 0.82), $W, [int]($H * 0.18) + 1)
$rnd = New-Object System.Random 7
for ($k = 0; $k -lt 40; $k++) {
  $y = $H * (0.83 + 0.16 * $rnd.NextDouble()); $half = $W * (0.02 + 0.10 * $rnd.NextDouble()) * (1.2 - ($y / $H - 0.82) * 4)
  $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(40 + $rnd.Next(60), 255, 196, 120)), ([float](1 + $rnd.Next(3)))
  $g.DrawLine($pen, [float]($W / 2 - $half), [float]$y, [float]($W / 2 + $half), [float]$y); $pen.Dispose()
}
$g.Dispose()
$bmp.Save($backdrop, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
Write-Host "backdrop $W x $H"

# ---------------------------------------------------------------- the QA run over it
$env:GLASSBAR_WALLPAPER = $backdrop
$env:GLASSBAR_MEDIA = '1'
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'qa.ps1') | Select-String 'passed|FAIL' | ForEach-Object { Write-Host $_ }
Remove-Item Env:GLASSBAR_WALLPAPER, Env:GLASSBAR_MEDIA

# ---------------------------------------------------------------- placing shots on it
$back = [System.Drawing.Bitmap]::FromFile($backdrop)
function Rect-Of([string]$png) {
  $v = (Get-Content ([IO.Path]::ChangeExtension($png, '.rect'))).Split(',') | ForEach-Object { [int]$_ }
  New-Object System.Drawing.Rectangle $v[0], $v[1], ($v[2] - $v[0]), ($v[3] - $v[1])
}
function Round-Path([System.Drawing.Rectangle]$r, [float]$rad) {
  $p = New-Object System.Drawing.Drawing2D.GraphicsPath
  $d = 2 * $rad
  $p.AddArc($r.X, $r.Y, $d, $d, 180, 90); $p.AddArc($r.Right - $d, $r.Y, $d, $d, 270, 90)
  $p.AddArc($r.Right - $d, $r.Bottom - $d, $d, $d, 0, 90); $p.AddArc($r.X, $r.Bottom - $d, $d, $d, 90, 90)
  $p.CloseFigure(); $p
}
# Draws one shot where it was: the dock keyed out of black (its window is clear around the glass),
# panels clipped to their 8 px corners, with a soft shadow under them.
function Place($g, [string]$png, [bool]$dock) {
  $img = [System.Drawing.Bitmap]::FromFile($png); $r = Rect-Of $png
  if ($dock) {
    $ia = New-Object System.Drawing.Imaging.ImageAttributes
    $ia.SetColorKey([System.Drawing.Color]::FromArgb(0, 0, 0), [System.Drawing.Color]::FromArgb(10, 10, 10))
    $g.DrawImage($img, $r, 0, 0, $img.Width, $img.Height, [System.Drawing.GraphicsUnit]::Pixel, $ia)
  } else {
    for ($k = 1; $k -le 6; $k++) {
      $sr = New-Object System.Drawing.Rectangle ($r.X - $k * 2), ($r.Y - $k * 2 + 8), ($r.Width + $k * 4), ($r.Height + $k * 4)
      $sp = Round-Path $sr (8 + $k * 2); $sb = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(10, 0, 0, 0))
      $g.FillPath($sb, $sp); $sb.Dispose(); $sp.Dispose()
    }
    $clip = Round-Path $r 8
    $g.SetClip($clip); $g.DrawImage($img, $r); $g.ResetClip(); $clip.Dispose()
  }
  $img.Dispose()
  $r
}
# A scene: the backdrop with the dock and the given shots, cropped around them, saved as JPEG.
function Scene([string]$out, [string[]]$panels, [string]$dock = 'dock', [int]$margin = 72, [int]$minWidth = 1500) {
  $bmp = New-Object System.Drawing.Bitmap $back.Width, $back.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.SmoothingMode = 'AntiAlias'; $g.InterpolationMode = 'HighQualityBicubic'
  $g.DrawImage($back, 0, 0, $back.Width, $back.Height)
  $u = Place $g (Join-Path $Shots "$dock.png") $true
  foreach ($p in $panels) { $u = [System.Drawing.Rectangle]::Union($u, (Place $g (Join-Path $Shots "$p.png") $false)) }
  $g.Dispose()
  $u.Inflate($margin, $margin)
  if ($u.Width -lt $minWidth) { $u.Inflate([int](($minWidth - $u.Width) / 2), 0) }
  $u.Intersect((New-Object System.Drawing.Rectangle 0, 0, $back.Width, $back.Height))
  $crop = $bmp.Clone($u, $bmp.PixelFormat); $bmp.Dispose()
  $jpeg = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq 'image/jpeg' }
  $ep = New-Object System.Drawing.Imaging.EncoderParameters 1
  $ep.Param[0] = New-Object System.Drawing.Imaging.EncoderParameter ([System.Drawing.Imaging.Encoder]::Quality), 90L
  $crop.Save((Join-Path $Docs "screenshots\$out.jpg"), $jpeg, $ep); $crop.Dispose()
  Write-Host "docs\screenshots\$out.jpg"
}

Scene 'dock' @() -minWidth 1100
Scene 'launcher' @('launcher')
Scene 'search' @('launcher-search')
Scene 'control' @('control')
Scene 'sound' @('sound')
Scene 'power' @('power')
Scene 'calendar' @('calendar')
Scene 'previews' @('previews')
Scene 'network' @('network')
Scene 'menu' @('menu')
Scene 'controller' @() 'dock-controller' -minWidth 1100

# ---------------------------------------------------------------- the animation
$demo = Join-Path $Shots 'demo'
$frames = Join-Path $Media 'frames'
Remove-Item $frames -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory $frames | Out-Null
$list = Get-ChildItem $demo -Filter *.png | Sort-Object Name
if ($list.Count -gt 0) {
  $r0 = Rect-Of $list[0].FullName
  $crop = New-Object System.Drawing.Rectangle ($r0.X - 120), ($r0.Y - 90), ($r0.Width + 240), ($r0.Height + 150)
  $n = 0
  foreach ($f in $list) {
    $bmp = New-Object System.Drawing.Bitmap $crop.Width, $crop.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.DrawImage($back, (New-Object System.Drawing.Rectangle 0, 0, $crop.Width, $crop.Height), $crop, [System.Drawing.GraphicsUnit]::Pixel)
    $g.TranslateTransform(-$crop.X, -$crop.Y)
    Place $g $f.FullName $true | Out-Null
    $g.Dispose()
    $bmp.Save((Join-Path $frames ('{0:D3}.png' -f $n)), [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose(); $n++
  }
  $webp = Join-Path $Docs 'demo.webp'
  & ffmpeg -y -loglevel error -framerate 25 -i (Join-Path $frames '%03d.png') -vf "scale=iw*min(1\,1200/iw):-2:flags=lanczos" -c:v libwebp_anim -lossless 0 -q:v 82 -loop 0 $webp
  Write-Host "docs\demo.webp from $n frames"
}
$back.Dispose()
