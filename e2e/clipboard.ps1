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
    $in = New-Object System.IO.StreamReader ([Console]::OpenStandardInput())
    while ($true) {
        # Whoever takes the clipboard over waits until this has answered its messages.
        $reading = $in.ReadLineAsync()
        while (-not $reading.Wait(5)) { [System.Windows.Forms.Application]::DoEvents() }
        if ($null -eq ($line = $reading.Result)) { break }
        $name, $value = $line -split ' ', 2
        # .NET itself tries for a second, and answers no messages meanwhile. So if it is in the way
        # of a program that takes the clipboard over, that can only finish between two tries.
        foreach ($try in 1..3) {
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
                    # Paths, separated by |.
                    'setfiles' {
                        $paths = New-Object System.Collections.Specialized.StringCollection
                        $paths.AddRange([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($value)).Split('|'))
                        $clip::SetFileDropList($paths)
                    }
                    # As Explorer does it when someone pastes into this folder.
                    'pastefiles' {
                        $folder = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($value))
                        (New-Object -ComObject Shell.Application).Namespace($folder).Self.InvokeVerb('Paste')
                        $until = (Get-Date).AddSeconds(6)
                        while ((Get-Date) -lt $until) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 20 }
                    }
                    'formats' { $reply = $clip::GetDataObject().GetFormats($false) -join ',' }
                    'getimage' {
                        $image = $clip::GetImage()
                        $reply = if ($image) { "$($image.Width)x$($image.Height) $($image.GetPixel(1, 1).ToArgb().ToString('X8'))" } else { 'none' }
                    }
                }
                break
            } catch { $reply = 'error'; $problem = "$name $_"; [System.Windows.Forms.Application]::DoEvents() }
        }
        if ($reply -eq 'error') { [Console]::Error.WriteLine($problem) }
        [Console]::WriteLine($reply)
    }
} finally {
    if ($count) { $clip::SetDataObject($saved, $true, 200, 100) } else { $clip::Clear() }
}
