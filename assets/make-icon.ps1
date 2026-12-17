# Renders the Kasumi icon ("K in mist", see icon-options.html) to assets/kasumi.ico.
# The shapes are drawn on a 128-unit grid and redrawn at every size, so small sizes stay sharp.
# Run: pwsh -File assets/make-icon.ps1
Add-Type -AssemblyName System.Drawing

$sizes = 16, 20, 24, 32, 40, 48, 64, 256
$tile = [System.Drawing.Color]::FromArgb(255, 0x7a, 0xa2, 0xf7)
$ink = [System.Drawing.Color]::FromArgb(255, 0x1a, 0x1b, 0x26)
$mist = [System.Drawing.Color]::FromArgb(140, 0x1a, 0x1b, 0x26)

function New-RoundRect([float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
    $p = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $d = 2 * $r
    $p.AddArc($x, $y, $d, $d, 180, 90)
    $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    $p
}

function New-IconPng([int]$px) {
    $bmp = [System.Drawing.Bitmap]::new($px, $px, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.ScaleTransform($px / 128.0, $px / 128.0)
    $inkBrush = [System.Drawing.SolidBrush]::new($ink)
    $g.FillPath([System.Drawing.SolidBrush]::new($tile), (New-RoundRect 0 0 128 128 28))
    $g.FillPath($inkBrush, (New-RoundRect 30 26 17 76 4))
    $leg = [System.Drawing.PointF[]]@(
        [System.Drawing.PointF]::new(47, 62), [System.Drawing.PointF]::new(80, 26),
        [System.Drawing.PointF]::new(102, 26), [System.Drawing.PointF]::new(60, 72),
        [System.Drawing.PointF]::new(47, 72))
    $g.FillPolygon($inkBrush, $leg)
    $g.FillPath($inkBrush, (New-RoundRect 58 78 46 13 6.5))
    $g.FillPath([System.Drawing.SolidBrush]::new($mist), (New-RoundRect 72 96 32 12 6))
    $g.Dispose()
    $ms = [System.IO.MemoryStream]::new()
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    , $ms.ToArray()
}

# An .ico is a 6-byte header, a 16-byte entry per image, then the images (PNG is allowed for every size).
$pngs = foreach ($s in $sizes) { , (New-IconPng $s) }
$out = [System.IO.MemoryStream]::new()
$w = [System.IO.BinaryWriter]::new($out)
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]; $len = $pngs[$i].Length
    $dim = if ($s -ge 256) { 0 } else { $s }
    $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]$len); $w.Write([uint32]$offset)
    $offset += $len
}
foreach ($p in $pngs) { $w.Write($p) }
$w.Flush()
$path = Join-Path $PSScriptRoot 'kasumi.ico'
[System.IO.File]::WriteAllBytes($path, $out.ToArray())
# A 256 px PNG next to it, for previews and the README.
[System.IO.File]::WriteAllBytes((Join-Path $PSScriptRoot 'kasumi.png'), $pngs[-1])
"Wrote $path ($($out.Length) bytes, sizes $($sizes -join ', '))"
