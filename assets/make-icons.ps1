# Draws the app icon and writes every file made from it, next to this script:
#
#   icon.ico       Windows: the program files and the installer
#   icon.icns      macOS: the app bundle
#   icon-256.png   the window icon
#   icon-32.png    the notification-area icon
#
# Run it on Windows after changing the drawing:  pwsh assets\make-icons.ps1
# The shapes are the ones in icon.svg; keep the two in step.
Add-Type -AssemblyName System.Drawing
$here = $PSScriptRoot

# Draws the icon into a square bitmap. `Inset` shrinks it toward the centre, which
# macOS icons need. Small sizes get heavier lines so they stay readable.
function New-IconBitmap([int]$Size, [double]$Inset = 1.0) {
    $bmp = New-Object System.Drawing.Bitmap $Size, $Size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.Clear([System.Drawing.Color]::Transparent)
    $scale = $Size / 256.0 * $Inset
    $offset = $Size * (1 - $Inset) / 2
    $g.TranslateTransform($offset, $offset)
    $g.ScaleTransform($scale, $scale)

    $dark = [System.Drawing.ColorTranslator]::FromHtml('#1d1f23')
    $light = [System.Drawing.ColorTranslator]::FromHtml('#f2f3f5')
    $gray = [System.Drawing.ColorTranslator]::FromHtml('#8b919b')
    $small = $Size -le 24
    $line = if ($small) { 24 } else { 16 }
    $inDot = if ($small) { 23 } else { 17 }
    $outDot = if ($small) { 27 } else { 21 }

    # The tile: a square with rounded corners.
    $r = 54; $d = $r * 2
    $tile = New-Object System.Drawing.Drawing2D.GraphicsPath
    $tile.AddArc(8, 8, $d, $d, 180, 90)
    $tile.AddArc(248 - $d, 8, $d, $d, 270, 90)
    $tile.AddArc(248 - $d, 248 - $d, $d, $d, 0, 90)
    $tile.AddArc(8, 248 - $d, $d, $d, 90, 90)
    $tile.CloseFigure()
    $brush = New-Object System.Drawing.SolidBrush $dark
    $g.FillPath($brush, $tile)

    function Wire($color, $width, $fromY, $toY) {
        $pen = New-Object System.Drawing.Pen $color, $width
        $pen.StartCap = 'Round'; $pen.EndCap = 'Round'
        $g.DrawBezier($pen, 66, $fromY, 128, $fromY, 128, $toY, 190, $toY)
        $pen.Dispose()
    }
    function Dot($color, $x, $y, $radius) {
        $b = New-Object System.Drawing.SolidBrush $color
        $g.FillEllipse($b, $x - $radius, $y - $radius, $radius * 2, $radius * 2)
        $b.Dispose()
    }
    Wire $gray $line 70 160
    Wire $gray $line 128 160
    Wire $dark ($line + 18) 186 96   # a gap where the light wire crosses the gray ones
    Wire $light $line 186 96
    Dot $gray 66 70 $inDot
    Dot $gray 66 128 $inDot
    Dot $light 66 186 $inDot
    Dot $light 190 96 $outDot
    Dot $gray 190 160 $outDot

    $brush.Dispose(); $tile.Dispose(); $g.Dispose()
    $bmp
}

function Get-PngBytes($bmp) {
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    , $ms.ToArray()
}

# One image of an .ico in the classic bitmap form, which every tool reads.
function Get-IcoBitmapBytes($bmp) {
    $n = $bmp.Width
    $ms = New-Object System.IO.MemoryStream
    $w = New-Object System.IO.BinaryWriter $ms
    $w.Write([int]40); $w.Write([int]$n); $w.Write([int]($n * 2))
    $w.Write([int16]1); $w.Write([int16]32); $w.Write([int]0); $w.Write([int]0)
    $w.Write([int]0); $w.Write([int]0); $w.Write([int]0); $w.Write([int]0)
    for ($y = $n - 1; $y -ge 0; $y--) {
        for ($x = 0; $x -lt $n; $x++) { $w.Write([int]$bmp.GetPixel($x, $y).ToArgb()) }
    }
    # The 1-bit mask, all zero: the alpha channel above already says what is see-through.
    $maskRow = [int]([Math]::Ceiling($n / 32.0) * 4)
    $w.Write((New-Object byte[] ($maskRow * $n)))
    $w.Flush()
    , $ms.ToArray()
}

function Write-BigEndian($writer, [uint32]$value) {
    $bytes = [BitConverter]::GetBytes($value); [Array]::Reverse($bytes); $writer.Write($bytes)
}

# icon.ico
$images = foreach ($size in 16, 24, 32, 48, 64, 256) {
    $bmp = New-IconBitmap $size
    $data = if ($size -eq 256) { Get-PngBytes $bmp } else { Get-IcoBitmapBytes $bmp }
    $bmp.Dispose()
    [pscustomobject]@{ Size = $size; Data = $data }
}
$ico = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $ico
$w.Write([int16]0); $w.Write([int16]1); $w.Write([int16]$images.Count)
$at = 6 + 16 * $images.Count
foreach ($image in $images) {
    $side = [byte]($image.Size % 256)   # 0 stands for 256
    $w.Write($side); $w.Write($side); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([int16]1); $w.Write([int16]32); $w.Write([int]$image.Data.Length); $w.Write([int]$at)
    $at += $image.Data.Length
}
foreach ($image in $images) { $w.Write($image.Data) }
$w.Flush()
[System.IO.File]::WriteAllBytes("$here\icon.ico", $ico.ToArray())

# icon.icns: PNG images under the type codes macOS expects for each size.
$icns = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $icns
foreach ($entry in @('ic11', 32), @('ic12', 64), @('ic07', 128), @('ic13', 256), @('ic08', 256),
                    @('ic14', 512), @('ic09', 512), @('ic10', 1024)) {
    $bmp = New-IconBitmap $entry[1] 0.84
    $png = Get-PngBytes $bmp
    $bmp.Dispose()
    $w.Write([System.Text.Encoding]::ASCII.GetBytes($entry[0]))
    Write-BigEndian $w ($png.Length + 8)
    $w.Write($png)
}
$w.Flush()
$out = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $out
$w.Write([System.Text.Encoding]::ASCII.GetBytes('icns'))
Write-BigEndian $w ($icns.Length + 8)
$w.Write($icns.ToArray())
$w.Flush()
[System.IO.File]::WriteAllBytes("$here\icon.icns", $out.ToArray())

# The images the app itself loads.
foreach ($size in 256, 32) {
    $bmp = New-IconBitmap $size
    [System.IO.File]::WriteAllBytes("$here\icon-$size.png", (Get-PngBytes $bmp))
    $bmp.Dispose()
}
"Wrote icon.ico, icon.icns, icon-256.png and icon-32.png into $here"
