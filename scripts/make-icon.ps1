# 정사각형 로고 원본(PNG) 한 장으로 화면용 logo.png 와 Windows 아이콘 icon.ico 를 만든다.
# 예: scripts\make-icon.ps1 -Src 원본.png -LogoOut crates\studio-app\ui\logo.png -IcoOut crates\studio-app\icons\icon.ico
param([string]$Src, [string]$LogoOut, [string]$IcoOut, [string]$PreviewOut, [string]$ReviewOut)
Add-Type -AssemblyName System.Drawing

function New-Tile([Drawing.Image]$img, [int]$size) {
    $bmp = New-Object Drawing.Bitmap $size, $size, ([Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.PixelOffsetMode = 'HighQuality'
    $g.CompositingQuality = 'HighQuality'
    $g.Clear([Drawing.Color]::Transparent)
    $r = [single]($size * 0.225)
    $d = $r * 2
    $path = New-Object Drawing.Drawing2D.GraphicsPath
    $path.AddArc(0, 0, $d, $d, 180, 90)
    $path.AddArc($size - $d, 0, $d, $d, 270, 90)
    $path.AddArc($size - $d, $size - $d, $d, $d, 0, 90)
    $path.AddArc(0, $size - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    # 줄인 그림을 붓으로 써서 둥근 사각형을 칠한다. 잘라 내기(clip)는 가장자리가 계단처럼 된다.
    $small = New-Object Drawing.Bitmap $size, $size, ([Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $gs = [Drawing.Graphics]::FromImage($small)
    $gs.InterpolationMode = 'HighQualityBicubic'
    $gs.PixelOffsetMode = 'HighQuality'
    $attr = New-Object Drawing.Imaging.ImageAttributes
    $attr.SetWrapMode([Drawing.Drawing2D.WrapMode]::TileFlipXY)
    $gs.DrawImage($img, (New-Object Drawing.Rectangle 0, 0, $size, $size), 0, 0, $img.Width, $img.Height, [Drawing.GraphicsUnit]::Pixel, $attr)
    $gs.Dispose()
    $brush = New-Object Drawing.TextureBrush $small
    $g.FillPath($brush, $path)
    $brush.Dispose(); $small.Dispose(); $g.Dispose()
    return $bmp
}

function Get-PngBytes([Drawing.Bitmap]$bmp) {
    $ms = New-Object IO.MemoryStream
    $bmp.Save($ms, [Drawing.Imaging.ImageFormat]::Png)
    return ,$ms.ToArray()
}

function Get-DibBytes([Drawing.Bitmap]$bmp) {
    $n = $bmp.Width
    $ms = New-Object IO.MemoryStream
    $w = New-Object IO.BinaryWriter $ms
    $w.Write([int]40); $w.Write([int]$n); $w.Write([int]($n * 2))
    $w.Write([int16]1); $w.Write([int16]32); $w.Write([int]0)
    $w.Write([int]0); $w.Write([int]0); $w.Write([int]0); $w.Write([int]0); $w.Write([int]0)
    $rect = New-Object Drawing.Rectangle 0, 0, $n, $n
    $data = $bmp.LockBits($rect, 'ReadOnly', [Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $row = New-Object byte[] ($n * 4)
    for ($y = $n - 1; $y -ge 0; $y--) {
        [Runtime.InteropServices.Marshal]::Copy([IntPtr]($data.Scan0.ToInt64() + $y * $data.Stride), $row, 0, $n * 4)
        $w.Write($row)
    }
    $maskRow = [int]([Math]::Ceiling($n / 32.0) * 4)
    $mask = New-Object byte[] $maskRow
    for ($y = $n - 1; $y -ge 0; $y--) {
        [Array]::Clear($mask, 0, $maskRow)
        [Runtime.InteropServices.Marshal]::Copy([IntPtr]($data.Scan0.ToInt64() + $y * $data.Stride), $row, 0, $n * 4)
        for ($x = 0; $x -lt $n; $x++) {
            if ($row[$x * 4 + 3] -eq 0) { $mask[[int][Math]::Floor($x / 8)] = $mask[[int][Math]::Floor($x / 8)] -bor (0x80 -shr ($x % 8)) }
        }
        $w.Write($mask)
    }
    $bmp.UnlockBits($data)
    $w.Flush()
    return ,$ms.ToArray()
}

$img = [Drawing.Image]::FromFile($Src)

if ($ReviewOut) {
    if ($img.Width -ne $img.Height -or $img.Width -lt 1024) {
        $img.Dispose()
        throw 'Use a square source at least 1024 pixels wide.'
    }
    $tile = New-Tile $img 1024
    try {
        $tile.Save($ReviewOut, [Drawing.Imaging.ImageFormat]::Png)
        if ((Get-Item -LiteralPath $ReviewOut).Length -gt 5000000) {
            throw 'Review PNG exceeds the 5 MB limit.'
        }
    } finally { $tile.Dispose() }
}

$logo = New-Tile $img 256
$logo.Save($LogoOut, [Drawing.Imaging.ImageFormat]::Png)

$sizes = 16, 24, 32, 48, 64, 256
$blobs = @()
foreach ($s in $sizes) {
    $t = New-Tile $img $s
    if ($s -eq 256) { $blobs += ,(Get-PngBytes $t) } else { $blobs += ,(Get-DibBytes $t) }
    $t.Dispose()
}
$fs = [IO.File]::Create($IcoOut)
$w = New-Object IO.BinaryWriter $fs
$w.Write([int16]0); $w.Write([int16]1); $w.Write([int16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]
    $dim = if ($s -eq 256) { 0 } else { $s }
    $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([int16]1); $w.Write([int16]32)
    $w.Write([int]$blobs[$i].Length); $w.Write([int]$offset)
    $offset += $blobs[$i].Length
}
foreach ($b in $blobs) { $w.Write($b) }
$w.Flush(); $fs.Close()

if ($PreviewOut) {
    # 작은 크기에서 어떻게 보이는지 한 장에 모은다(확인용).
    $pv = New-Object Drawing.Bitmap 520, 300
    $g = [Drawing.Graphics]::FromImage($pv)
    $g.Clear([Drawing.Color]::FromArgb(0x11, 0x1B, 0x2E))
    $g.FillRectangle([Drawing.Brushes]::White, 260, 0, 260, 300)
    $x = 12
    foreach ($s in 16, 24, 32, 48, 64) {
        $t = New-Tile $img $s
        $g.DrawImage($t, $x, 20, $s, $s)
        $g.DrawImage($t, $x + 260, 20, $s, $s)
        # 작은 크기를 4배로 키워 본다.
        $x += $s + 10
        $t.Dispose()
    }
    $g.InterpolationMode = 'NearestNeighbor'
    $g.PixelOffsetMode = 'Half'
    $t16 = New-Tile $img 16; $g.DrawImage($t16, 12, 110, 96, 96); $g.DrawImage($t16, 272, 110, 96, 96); $t16.Dispose()
    $t32 = New-Tile $img 32; $g.DrawImage($t32, 124, 110, 128, 128); $g.DrawImage($t32, 384, 110, 128, 128); $t32.Dispose()
    $g.Dispose()
    $pv.Save($PreviewOut, [Drawing.Imaging.ImageFormat]::Png)
    $pv.Dispose()
}
$logo.Dispose(); $img.Dispose()
"logo: $((Get-Item $LogoOut).Length) bytes, ico: $((Get-Item $IcoOut).Length) bytes"
