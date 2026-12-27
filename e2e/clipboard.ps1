# Lets run.mjs read and set the clipboard. Puts back whatever was there when it ends.
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$clip = [System.Windows.Forms.Clipboard]
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$saved = New-Object System.Windows.Forms.DataObject
$count = 0
$original = $clip::GetDataObject()
if ($original) {
    foreach ($format in $original.GetFormats($false)) {
        try {
            $data = $original.GetData($format, $false)
            if ($null -ne $data) { $saved.SetData($format, $false, $data); $count++ }
        } catch {}
    }
}
[Console]::WriteLine("ready")
try {
    while ($null -ne ($line = [Console]::In.ReadLine())) {
        $name, $value = $line -split ' ', 2
        $reply = 'ok'
        try {
            switch ($name) {
                'set' { $clip::SetText([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($value))) }
                'get' { $reply = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($clip::GetText())) }
                'setimage' {
                    $image = New-Object System.Drawing.Bitmap 4, 3
                    [System.Drawing.Graphics]::FromImage($image).Clear([System.Drawing.Color]::FromArgb(255, 10, 20, 200))
                    $clip::SetImage($image)
                }
                'getimage' {
                    $image = $clip::GetImage()
                    $reply = if ($image) { "$($image.Width)x$($image.Height) $($image.GetPixel(1, 1).ToArgb().ToString('X8'))" } else { 'none' }
                }
            }
        } catch { $reply = 'error' }
        [Console]::WriteLine($reply)
    }
} finally {
    if ($count) { $clip::SetDataObject($saved, $true, 10, 100) } else { $clip::Clear() }
}
