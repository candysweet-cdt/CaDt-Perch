[CmdletBinding()]
param(
    [ValidateSet('Anime','Flat')][string]$Style='Flat',
    [string]$OutDirectory
)
# Developer utility only. Windows PowerShell + WPF. No web view or npm.
# Anime is rendered from transparent raster. Flat renders the legacy SVG masters.
# It will not load scripts, network resources, external fonts or remote images.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Add-Type -AssemblyName WindowsBase,PresentationCore,System.Drawing
$assets = Join-Path (Split-Path -Parent $PSScriptRoot) 'assets'
$converter = New-Object Windows.Media.BrushConverter
function Ink([string]$key) {
    if (!$key -or $key -eq 'none') {return $null}
    if ($key -match '^url\(#([a-z]+)\)$' -and $paints.ContainsKey($Matches[1])) {return $paints[$Matches[1]]}
    if ($key -notmatch '^#[a-fA-F0-9]{6}$') {throw "Unknown paint: $key"}
    return $converter.ConvertFromInvariantString($key)
}

function Draw-Item([Xml.XmlElement]$node, $dc) {
    $flip=$node.GetAttribute('transform')
    if ($flip) {
        if ($flip -ne 'matrix(-1 0 0 1 256 0)') {throw 'Unsupported transform'}
        $dc.PushTransform([Windows.Media.MatrixTransform]::new(-1,0,0,1,256,0))
    }
    $pen=$null
    if ($node.HasAttribute('stroke')) {
        $pen=[Windows.Media.Pen]::new((Ink $node.GetAttribute('stroke')), [double]$node.GetAttribute('stroke-width'))
        $pen.LineJoin='Round'; $pen.StartLineCap='Round'; $pen.EndLineCap='Round'
    }
    $brush=Ink $node.GetAttribute('fill')
    switch ($node.LocalName) {
        title {}
        defs {}
        path {
            $geometry=[Windows.Media.Geometry]::Parse("F1 "+$node.GetAttribute('d'))
            $dc.DrawGeometry($brush, $pen, $geometry)
        }
        {$_ -in 'ellipse','circle'} {
            $pt=[Windows.Point]::new([double]$node.cx, [double]$node.cy)
            if ($_ -eq 'circle') { $rx=$ry=[double]$node.r }
            else { $rx=[double]$node.rx; $ry=[double]$node.ry }
            $dc.DrawEllipse($brush, $pen, $pt, $rx, $ry)
        }
        use {
            $name=$node.GetAttribute('href','http://www.w3.org/1999/xlink')
            if (!$parts.ContainsKey($name)) {throw "Unknown symbol: $name"}
            foreach($item in $parts[$name].SelectNodes('*')) {Draw-Item $item $dc}
        }
        default {throw "Unsupported SVG tag: $_"}
    }
    if ($flip) {$dc.Pop()}
}

function Render-Flat([int]$size, [switch]$Small) {
    $file = if($Small -or $size -le 32) {'perch-small.svg'} else {'perch.svg'}
    [xml]$xml=[IO.File]::ReadAllText((Join-Path $assets $file))
    $paints=@{}; $parts=@{}
    foreach($def in $xml.DocumentElement.SelectNodes('*[local-name()="defs"]/*')) {
        if ($def.LocalName -eq 'g') { $parts['#'+$def.id]=$def; continue }
        if ($def.LocalName -ne 'linearGradient') {throw 'Unknown definition'}
        $g=[Windows.Media.LinearGradientBrush]::new()
        $g.StartPoint=[Windows.Point]::new(0,0); $g.EndPoint=[Windows.Point]::new(0,1)
        foreach ($stop in $def.SelectNodes('*')) {
            $color=(Ink $stop.GetAttribute('stop-color')).Color
            $g.GradientStops.Add([Windows.Media.GradientStop]::new($color,[double]$stop.offset))
        }
        $paints[$def.id]=$g
    }
    $v=[Windows.Media.DrawingVisual]::new(); $dc=$v.RenderOpen()
    $scale=$size/[double]$xml.svg.width
    $dc.PushTransform([Windows.Media.ScaleTransform]::new($scale,$scale))
    foreach ($item in $xml.DocumentElement.SelectNodes('*')) { Draw-Item $item $dc }
    $dc.Pop(); $dc.Close()
    return ,(Encode-Visual $v $size)
}


function Open-AnimeMaster {
    $path=Join-Path $assets 'perch-anime-master.png'
    $input=[IO.File]::OpenRead($path)
    try {
        $png=[Windows.Media.Imaging.PngBitmapDecoder]::new(
            $input, [Windows.Media.Imaging.BitmapCreateOptions]::PreservePixelFormat,
            [Windows.Media.Imaging.BitmapCacheOption]::OnLoad)
        $frame=$png.Frames[0]
        $source=[Windows.Media.Imaging.FormatConvertedBitmap]::new(
            $frame,[Windows.Media.PixelFormats]::Pbgra32,$null,0)
        $w=$source.PixelWidth; $h=$source.PixelHeight
        if($w -lt 256 -or $h -lt 256 -or $w -gt 4096 -or $h -gt 4096){throw 'Master must be 256-4096 px per edge'}
        $pixels=New-Object byte[] ($w*$h*4)
        $source.CopyPixels($pixels,$w*4,0)
        $x1=$w; $x2=-1; $y1=$h; $y2=-1
        $clearCorners=($pixels[3] -eq 0 -and $pixels[$w*4-1] -eq 0 -and
            $pixels[($h-1)*$w*4+3] -eq 0 -and $pixels[$pixels.Length-1] -eq 0)
        if(!$clearCorners){throw 'Anime master must have genuine alpha-transparent corners'}
        for($y=0;$y -lt $h;$y++){
            for($x=0;$x -lt $w;$x++){
                if($pixels[($y*$w+$x)*4+3] -gt 16){
                    if($x -lt $x1){$x1=$x}
                    if($x -gt $x2){$x2=$x}
                    if($y -lt $y1){$y1=$y}
                    if($y -gt $y2){$y2=$y}
                }
            }
        }
        if($x2 -le $x1 -or $y2 -le $y1){throw 'Empty anime master'}
        # Keep a small guard around the silhouette for its anti-aliased fringe.
        $left=[Math]::Max(0,$x1-4); $top=[Math]::Max(0,$y1-4)
        $right=[Math]::Min($w,$x2+5); $bottom=[Math]::Min($h,$y2+5)
        $bitmap=[Drawing.Bitmap]::new($path)
        try { return $bitmap.Clone([Drawing.Rectangle]::new($left,$top,$right-$left,$bottom-$top),
                [Drawing.Imaging.PixelFormat]::Format32bppPArgb) }
        finally { $bitmap.Dispose() }
    } finally { $input.Dispose() }
}


function Draw-Resampled($source, [int]$width, [int]$height, [int]$x, [int]$y, [int]$drawW, [int]$drawH) {
    $buffer=[Drawing.Bitmap]::new($width,$height,[Drawing.Imaging.PixelFormat]::Format32bppPArgb)
    $g=[Drawing.Graphics]::FromImage($buffer)
    $attrs=[Drawing.Imaging.ImageAttributes]::new()
    try {
        $g.CompositingMode=[Drawing.Drawing2D.CompositingMode]::SourceCopy
        $g.InterpolationMode=[Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $g.PixelOffsetMode=[Drawing.Drawing2D.PixelOffsetMode]::Half
        $attrs.SetWrapMode([Drawing.Drawing2D.WrapMode]::TileFlipXY)
        $g.DrawImage($source,[Drawing.Rectangle]::new($x,$y,$drawW,$drawH),
            0,0,$source.Width,$source.Height,[Drawing.GraphicsUnit]::Pixel,$attrs)
    } finally { $attrs.Dispose();$g.Dispose() }
    return $buffer
}

function Render-Anime([int]$size) {
    # Downsample in stages so tiny frames don't skip fine source features.
    $pad=if($size -le 32){1}else{[int]($size*0.045)}
    $extent=$size - 2*$pad
    $factor=$extent/[Math]::Max($master.Width,$master.Height)
    $wide=[Math]::Max(1,[int]($master.Width*$factor)); $tall=[Math]::Max(1,[int]($master.Height*$factor))
    $source=$master
    try {
        while([Math]::Max($source.Width,$source.Height) -gt 2*$extent) {
            $halfW=[int]([Math]::Ceiling($source.Width/2))
            $halfH=[int]([Math]::Ceiling($source.Height/2))
            $next=Draw-Resampled $source $halfW $halfH 0 0 $halfW $halfH
            if($source -ne $master){$source.Dispose()}
            $source=$next
        }
        $x=[int]([Math]::Floor(($size-$wide)/2)); $y=[int]([Math]::Floor(($size-$tall)/2))
        $result=Draw-Resampled $source $size $size $x $y $wide $tall
        $buf=[IO.MemoryStream]::new()
        try { $result.Save($buf,[Drawing.Imaging.ImageFormat]::Png); return ,$buf.ToArray() }
        finally { $buf.Dispose();$result.Dispose() }
    } finally { if($source -ne $master){$source.Dispose()} }
}

function Encode-Visual($visual, [int]$size) {
    $target=[Windows.Media.Imaging.RenderTargetBitmap]::new(
        $size,$size,96,96,[Windows.Media.PixelFormats]::Pbgra32)
    $target.Render($visual)
    $encoder=[Windows.Media.Imaging.PngBitmapEncoder]::new()
    $encoder.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($target))
    $buf=[IO.MemoryStream]::new()
    try { $encoder.Save($buf); return ,$buf.ToArray() } finally { $buf.Dispose() }
}

if(!$OutDirectory){
    if($Style -eq 'Anime'){throw 'Use -OutDirectory for the alternate anime artwork'}
    $OutDirectory=$assets
}
$destination=[IO.Path]::GetFullPath((Join-Path (Get-Location).Path '.'))
if([IO.Path]::IsPathRooted($OutDirectory)) { $destination=[IO.Path]::GetFullPath($OutDirectory) }
else { $destination=[IO.Path]::GetFullPath((Join-Path $destination $OutDirectory)) }
if($Style -eq 'Anime' -and $destination -eq $assets){throw 'Use a separate output directory for the alternate anime artwork'}
if($Style -eq 'Anime'){ $master=Open-AnimeMaster }

$sizes=@(16,24,32,48,64,128,256)
$png=@{}; foreach($side in $sizes) {
    if($Style -eq 'Anime') { $png[$side]=Render-Anime $side }
    else { $png[$side]=Render-Flat $side }
}
$preview=if($Style -eq 'Anime'){Render-Anime 768}else{Render-Flat 768}
[void][IO.Directory]::CreateDirectory($destination)
$stream=[IO.MemoryStream]::new()
$writer=[IO.BinaryWriter]::new($stream)
try {
    $writer.Write([uint16]0); $writer.Write([uint16]1); $writer.Write([uint16]$sizes.Count)
    $offset=6+16*$sizes.Count
    foreach($side in $sizes) {
        $writer.Write([byte]($side%256)); $writer.Write([byte]($side%256))
        $writer.Write([uint16]0); $writer.Write([uint16]1); $writer.Write([uint16]32)
        $writer.Write([uint32]$png[$side].Length); $writer.Write([uint32]$offset)
        $offset+=$png[$side].Length
    }
    foreach($side in $sizes) { $writer.Write([byte[]]$png[$side]) }
    $writer.Flush()
    [IO.File]::WriteAllBytes((Join-Path $destination 'perch.ico'),$stream.ToArray())
    [IO.File]::WriteAllBytes((Join-Path $destination 'perch.png'),$preview)
    if($Style -ne 'Anime') {
        # 128 px raster of the small optical cut: keeps the titlebar mark crisp at high DPI.
        [IO.File]::WriteAllBytes((Join-Path $destination 'perch-small.png'),(Render-Flat 128 -Small))
    }
} finally { $writer.Dispose(); $stream.Dispose(); if($Style -eq 'Anime'){ $master.Dispose() } }
Write-Host 'Generated perch.ico (16 24 32 48 64 128 256), perch.png and perch-small.png'
