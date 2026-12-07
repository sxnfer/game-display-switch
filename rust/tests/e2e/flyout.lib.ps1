# Shared by the flyout scripts (s11, s12's body): start the flyout over made-up state, find its window, read its
# layout dump and trace, post it mouse and keyboard messages.
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type -Namespace E2E -Name Rect -MemberDefinition @'
[StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rt, B; }
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
'@
$script:Sample = $null
function Start-Sample([string]$state, [string[]]$more = @()) {
    $d = New-DataDir "win-$state"
    $trace = Join-Path $d 'trace.txt'
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-App $RustExe $d (@('--flyout-sample', $state, '--trace', $trace) + $more)
    $shown = Wait-Lines $trace '^shown ' 1 5 | Select-Object -First 1
    $script:Sample = [pscustomobject]@{ P = $p; Dir = $d; Trace = $trace; Shown = $shown; Ms = [int]$sw.ElapsedMilliseconds }
    $script:Sample
}
function Flyout-Window { Get-Windows $Sample.P.Id | Where-Object { $_.Class -eq 'HdrSwitch.Flyout' } | Select-Object -First 1 }
function Items { $f = "$($Sample.Trace).items"; if (Test-Path $f) { @(Get-Content $f | ForEach-Object { $c = $_ -split "`t"; if ($c.Count -ge 7) { [pscustomobject]@{ Key = $c[0]; X = [int]$c[1]; Y = [int]$c[2]; W = [int]$c[3]; H = [int]$c[4]; Role = $c[5]; Name = $c[6]; In = ($c.Count -lt 8 -or $c[7] -ne 'out') } } }) } else { @() } }
function Find-Item([string]$key, [string]$name = '') { Items | Where-Object { $_.In -and $_.Role -ne 'paint' -and $_.Role -ne 'text' -and (($key -and $_.Key -like $key) -or ($name -and $_.Name -match $name)) } | Select-Object -First 1 }
function Post([uint32]$msg, [long]$w, [long]$l) { $fw = Flyout-Window; if ($fw) { [void][E2E.Win]::PostMessageW($fw.Hwnd, $msg, [IntPtr]$w, [IntPtr]$l) } }
function Last-Timer { $l = (Trace-Lines) | Where-Object { $_ -match '^timer ' } | Select-Object -Last 1; if ($l) { $l } else { '(none)' } }
function Click($item) {
    if (-not $item) { return $false }
    $x = $item.X + [int]($item.W / 2); $y = $item.Y + [int]($item.H / 2); $l = ($y -shl 16) -bor ($x -band 0xFFFF)
    Post 0x0200 0 $l; Start-Sleep -Milliseconds 60; Post 0x0201 1 $l; Start-Sleep -Milliseconds 60; Post 0x0202 0 $l; Start-Sleep -Milliseconds 350
    $true
}
function Key([int]$vk) { Post 0x0100 $vk 0; Start-Sleep -Milliseconds 40; Post 0x0101 $vk 0xC0000001; Start-Sleep -Milliseconds 250 }
function Trace-Lines { @(Read-Log $Sample.Trace) }
function New-Lines([int]$from) { $l = Trace-Lines; if ($l.Count -gt $from) { @($l[$from..($l.Count - 1)]) } else { @() } }
function End-Sample { if ($Sample -and -not $Sample.P.HasExited) { Stop-Hard $Sample.P } }
function Show-Items([string]$title) { Write-Host "         -- items: $title"; Items | Where-Object { $_.Role -ne 'paint' } | ForEach-Object { Write-Host "            $($_.Key)`t$($_.X),$($_.Y) $($_.W)x$($_.H)`t$($_.Role)`t$($_.Name)" } }
function Shot([string]$name) {
    $w = Flyout-Window; $r = [E2E.Rect+R]::new(); if (-not $w -or -not [E2E.Rect]::GetWindowRect($w.Hwnd, [ref]$r)) { return }
    try {
        $bmp = [Drawing.Bitmap]::new($r.Rt - $r.L, $r.B - $r.T); $g = [Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size); $g.Dispose()
        $bmp.Save((Join-Path $Out "s11.$name.png")); $ms = [IO.MemoryStream]::new()
        $jpeg = [Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object MimeType -eq 'image/jpeg'
        $q = [Drawing.Imaging.EncoderParameters]::new(1); $q.Param[0] = [Drawing.Imaging.EncoderParameter]::new([Drawing.Imaging.Encoder]::Quality, 88L)
        $bmp.Save($ms, $jpeg, $q); $bmp.Dispose(); $text = [Convert]::ToBase64String($ms.ToArray())
        Write-Host "PICTURE-BEGIN window-$name"; for ($i = 0; $i -lt $text.Length; $i += 4000) { Write-Host ('PICTURE ' + $text.Substring($i, [math]::Min(4000, $text.Length - $i))) }; Write-Host "PICTURE-END window-$name"
    } catch { Write-Host "         (no screenshot: $_)" }
}

