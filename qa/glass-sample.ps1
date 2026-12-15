# Renders the dock's liquid glass from this PC's wallpaper to shots\glass-sample.png (and a
# 4x zoom of its left end), without starting Glassbar. For working on the look.
$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;C:\tools\winlibs\mingw64\bin;$env:Path"
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\glassbar-build\target"
Push-Location "$PSScriptRoot\..\app"
cmd /c "cargo test --release glass_sample -- --ignored 2>&1" | Select-String "test result|panicked"
Pop-Location
Add-Type -AssemblyName System.Drawing
$w = 1000; $h = 64
$raw = [IO.File]::ReadAllBytes("$env:TEMP\glassbar-glass.bgra")
$bmp = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$data = $bmp.LockBits((New-Object System.Drawing.Rectangle 0, 0, $w, $h), 'WriteOnly', $bmp.PixelFormat)
[Runtime.InteropServices.Marshal]::Copy($raw, 0, $data.Scan0, $raw.Length)
$bmp.UnlockBits($data)
$shots = "$PSScriptRoot\..\shots"
New-Item -ItemType Directory -Force $shots | Out-Null
$bmp.Save("$shots\glass-sample.png")
$zoom = New-Object System.Drawing.Bitmap 640, 256
$g = [System.Drawing.Graphics]::FromImage($zoom)
$g.InterpolationMode = 'NearestNeighbor'
$g.PixelOffsetMode = 'Half'
$g.DrawImage($bmp, (New-Object System.Drawing.Rectangle 0, 0, 640, 256), (New-Object System.Drawing.Rectangle 0, 0, 160, 64), 'Pixel')
$zoom.Save("$shots\glass-sample-zoom.png")
