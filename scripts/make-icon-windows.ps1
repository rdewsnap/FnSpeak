# Render apps/mac/Support/Icon/*.svg into the Windows app's icon:
#   apps/windows/assets/FnSpeak.ico       embedded in FnSpeak.exe, used by the tray
#   apps/windows/assets/fnspeak-64.rgba   the window's title-bar icon, raw RGBA
# The 16-32 px sizes come from fnspeak-icon-small.svg, which drops the quotes
# for a plain, larger fn, as on the Mac.
#
# Needs resvg (cargo install resvg).
#
#   scripts/make-icon-windows.ps1
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$svg = Join-Path $root "apps/mac/Support/Icon/fnspeak-icon.svg"
$small = Join-Path $root "apps/mac/Support/Icon/fnspeak-icon-small.svg"
$assets = Join-Path $root "apps/windows/assets"
$work = Join-Path ([System.IO.Path]::GetTempPath()) ("fnspeak-icon-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $work, $assets | Out-Null

$resvg = (Get-Command resvg -ErrorAction SilentlyContinue).Source
if (-not $resvg) { $resvg = Join-Path $env:USERPROFILE ".cargo/bin/resvg.exe" }
if (-not (Test-Path $resvg)) { throw "resvg not found; run: cargo install resvg" }

$sizes = 16, 24, 32, 48, 64, 128, 256
$pngs = @()
foreach ($size in $sizes) {
    $source = if ($size -le 32) { $small } else { $svg }
    $out = Join-Path $work "$size.png"
    & $resvg -w $size -h $size $source $out
    if ($LASTEXITCODE -ne 0) { throw "resvg failed at $size px" }
    $pngs += , @($size, [System.IO.File]::ReadAllBytes($out))
}

# An .ico is a small directory followed by the images; PNG entries are fine
# from Windows Vista on.
$ico = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $ico
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$pngs.Count)
$offset = 6 + 16 * $pngs.Count
foreach ($entry in $pngs) {
    $size = $entry[0]; $bytes = $entry[1]
    $dim = if ($size -ge 256) { 0 } else { $size }
    $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]$bytes.Length); $w.Write([uint32]$offset)
    $offset += $bytes.Length
}
foreach ($entry in $pngs) { $w.Write([byte[]]$entry[1]) }
$w.Flush()
[System.IO.File]::WriteAllBytes((Join-Path $assets "FnSpeak.ico"), $ico.ToArray())

# The window icon as raw RGBA, so the app needs no PNG decoder.
Add-Type -AssemblyName System.Drawing
$bitmap = [System.Drawing.Bitmap]::FromFile((Join-Path $work "64.png"))
$rgba = New-Object byte[] (64 * 64 * 4)
for ($y = 0; $y -lt 64; $y++) {
    for ($x = 0; $x -lt 64; $x++) {
        $c = $bitmap.GetPixel($x, $y)
        $i = ($y * 64 + $x) * 4
        $rgba[$i] = $c.R; $rgba[$i + 1] = $c.G; $rgba[$i + 2] = $c.B; $rgba[$i + 3] = $c.A
    }
}
$bitmap.Dispose()
[System.IO.File]::WriteAllBytes((Join-Path $assets "fnspeak-64.rgba"), $rgba)
Remove-Item -Recurse -Force $work
Write-Host "wrote $assets\FnSpeak.ico and fnspeak-64.rgba"
