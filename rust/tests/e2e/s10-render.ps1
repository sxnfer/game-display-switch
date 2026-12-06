# UI slice u2: the flyout drawn by both builds from the same arguments (--render-flyout), compared. Sizes must agree;
# the pictures are put side by side (C# left, Rust right) in out\render for a person to look at, with how much of
# the picture differs. Text is rasterised differently by the two builds (GDI ClearType, DirectWrite), so pixels are
# never identical: what is checked by number is the size and the flat colours, and the rest by eye.
Add-Type -AssemblyName System.Drawing
$dir = Join-Path $Out 'render'
New-Item -ItemType Directory -Force $dir | Out-Null
$sets = [System.Collections.Generic.List[object]]::new()
foreach ($theme in 'dark', 'light', 'hc') { foreach ($tab in 'live', 'games', 'settings') { foreach ($state in 'running', 'stretch', 'grace', 'recording', 'paused', 'idle') {
    $sets.Add(@{ Name = "$theme-$tab-$state"; Args = @('--theme', $theme, '--tab', $tab, '--state', $state) }) } } }
$more = [ordered]@{
    'page-cs2' = '--view', 'game', '--game', 'cs2'; 'page-cs2-bright' = '--view', 'game', '--game', 'cs2', '--expand', 'brightness'
    'page-valorant' = '--view', 'game', '--game', 'valorant'; 'page-r5apex' = '--view', 'game', '--game', 'r5apex'
    'page-hades2' = '--view', 'game', '--game', 'hades2'; 'page-cs2-no-nvidia' = '--view', 'game', '--game', 'cs2', '--no-nvidia'
    'list-res' = '--view', 'res', '--game', 'cs2'; 'list-stretch' = '--view', 'stretch', '--game', 'valorant'; 'list-add' = '--view', 'add'
    'search-hit' = '--tab', 'games', '--search', 'counter 2'; 'search-none' = '--tab', 'games', '--search', 'zzz'
    'notice' = '--tab', 'live', '--notice', 'A notice to show'; 'no-update' = '--tab', 'live', '--no-update'; 'win10' = '--tab', 'live', '--win10'
    'focus-row' = '--tab', 'games', '--focus', 'row:eldenring'; 'focus-delay' = '--tab', 'settings', '--focus', 'delay:10'; 'hover-pause' = '--tab', 'live', '--hover', 'pause'
}
foreach ($k in $more.Keys) { $sets.Add(@{ Name = $k; Args = @($more[$k]) }) }
foreach ($scale in '1.25', '1.5', '2') { foreach ($tab in 'live', 'games', 'settings') { $sets.Add(@{ Name = "scale$scale-$tab"; Args = @('--tab', $tab, '--scale', $scale) }) } }

function Render([string]$exe, [string]$png, [string[]]$a, [string]$data) {
    Remove-Item $png -ErrorAction SilentlyContinue
    $p = Start-App $exe $data (@('--render-flyout', $png) + $a)
    if (-not $p.WaitForExit(15000)) { Stop-Hard $p; return 'timeout' }
    if (-not (Test-Path $png)) { return "no file (exit $($p.ExitCode))" }
    ''
}

$data = New-DataDir 'render'
$report = [System.Collections.Generic.List[string]]::new()
$report.Add("name`tC# size`tRust size`tpixels differing by more than 48/255 (%)")
$sizeBad = [System.Collections.Generic.List[string]]::new(); $failed = [System.Collections.Generic.List[string]]::new(); $worst = 0.0
foreach ($s in $sets) {
    $cs = Join-Path $dir "$($s.Name).cs.png"; $ru = Join-Path $dir "$($s.Name).rust.png"
    $e1 = Render $CsExe $cs $s.Args $null
    $e2 = Render $RustExe $ru $s.Args $data
    if ($e1 -or $e2) { $failed.Add("$($s.Name): C# '$e1' Rust '$e2'"); continue }
    $a = [Drawing.Bitmap]::new($cs); $b = [Drawing.Bitmap]::new($ru)
    try {
        $scale = 1.0; $i = [array]::IndexOf($s.Args, '--scale'); if ($i -ge 0) { $scale = [double]::Parse($s.Args[$i + 1], [Globalization.CultureInfo]::InvariantCulture) }
        $tol = [math]::Max(2, [math]::Ceiling($a.Height * 0.01 * $(if ($scale -eq 1) { 0 } else { 1 })))
        if ($a.Width -ne $b.Width -or [math]::Abs($a.Height - $b.Height) -gt $tol) { $sizeBad.Add("$($s.Name): C# $($a.Width)x$($a.Height), Rust $($b.Width)x$($b.Height)") }
        # Side by side, and the share of pixels that clearly differ over the area both have.
        $w = [math]::Min($a.Width, $b.Width); $h = [math]::Min($a.Height, $b.Height); $diff = 0
        $ra = $a.LockBits([Drawing.Rectangle]::new(0, 0, $w, $h), 'ReadOnly', 'Format32bppArgb'); $rb = $b.LockBits([Drawing.Rectangle]::new(0, 0, $w, $h), 'ReadOnly', 'Format32bppArgb')
        $ba = [byte[]]::new($ra.Stride * $h); $bb = [byte[]]::new($rb.Stride * $h)
        [Runtime.InteropServices.Marshal]::Copy($ra.Scan0, $ba, 0, $ba.Length); [Runtime.InteropServices.Marshal]::Copy($rb.Scan0, $bb, 0, $bb.Length)
        $a.UnlockBits($ra); $b.UnlockBits($rb)
        for ($y = 0; $y -lt $h; $y++) { $o1 = $y * $ra.Stride; $o2 = $y * $rb.Stride
            for ($x = 0; $x -lt $w; $x++) { $p = $x * 4
                if ([math]::Abs($ba[$o1 + $p] - $bb[$o2 + $p]) -gt 48 -or [math]::Abs($ba[$o1 + $p + 1] - $bb[$o2 + $p + 1]) -gt 48 -or [math]::Abs($ba[$o1 + $p + 2] - $bb[$o2 + $p + 2]) -gt 48) { $diff++ } } }
        $pct = [math]::Round(100.0 * $diff / ($w * $h), 2); if ($pct -gt $worst) { $worst = $pct }
        $report.Add("$($s.Name)`t$($a.Width)x$($a.Height)`t$($b.Width)x$($b.Height)`t$pct")
        $side = [Drawing.Bitmap]::new($a.Width + $b.Width + 12, [math]::Max($a.Height, $b.Height))
        $g = [Drawing.Graphics]::FromImage($side); $g.Clear([Drawing.Color]::Magenta); $g.DrawImage($a, 0, 0, $a.Width, $a.Height); $g.DrawImage($b, $a.Width + 12, 0, $b.Width, $b.Height); $g.Dispose()
        $side.Save((Join-Path $dir "$($s.Name).both.png"), [Drawing.Imaging.ImageFormat]::Png); $side.Dispose()
    } finally { $a.Dispose(); $b.Dispose() }
}
$report | Set-Content (Join-Path $dir 'compare.tsv') -Encoding utf8
$report | Select-Object -First 80 | ForEach-Object { Write-Host "         $_" }
Check 'u2.1a' ($failed.Count -eq 0) "both builds draw all $($sets.Count) argument sets" ($failed -join '; ')
Check 'u2.1b' ($sizeBad.Count -eq 0) 'each pair of pictures has the same size' ($sizeBad -join '; ')
Check 'u2.5' (-not (Get-ChildItem $data -Force)) '--render-flyout writes nothing in the data folder' "files: $((Get-ChildItem $data -Force | ForEach-Object Name) -join ', ')"
Write-Host "         worst share of clearly differing pixels: $worst %"
# A few of the pairs into the run's log as text, for reading where the run's files cannot be fetched.
$jpeg = [Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object MimeType -eq 'image/jpeg'
$quality = [Drawing.Imaging.EncoderParameters]::new(1); $quality.Param[0] = [Drawing.Imaging.EncoderParameter]::new([Drawing.Imaging.Encoder]::Quality, 88L)
foreach ($n in 'dark-live-running', 'light-live-paused', 'dark-games-running', 'hc-settings-running', 'light-settings-idle', 'page-cs2-bright', 'page-r5apex', 'list-res', 'list-add', 'search-hit', 'notice', 'scale1.5-live') {
    $png = Join-Path $dir "$n.both.png"; if (-not (Test-Path $png)) { continue }
    $img = [Drawing.Bitmap]::new($png); $ms = [IO.MemoryStream]::new(); $img.Save($ms, $jpeg, $quality); $img.Dispose()
    $text = [Convert]::ToBase64String($ms.ToArray())
    Write-Host "PICTURE-BEGIN $n"
    for ($i = 0; $i -lt $text.Length; $i += 4000) { Write-Host ('PICTURE ' + $text.Substring($i, [math]::Min(4000, $text.Length - $i))) }
    Write-Host "PICTURE-END $n"
}

# 4. Bad arguments: never a hang or a dialog.
$bad = @(@('--scale', '0'), @('--scale', 'abc'), @('--view', 'game', '--game', 'nosuchgame'), @('--focus', 'nosuchkey'), @('--bogus'), @('--theme'))
$hung = @(); foreach ($b in $bad) { $png = Join-Path $dir 'bad.png'; $p = Start-App $RustExe $data (@('--render-flyout', $png) + $b); if (-not $p.WaitForExit(15000)) { $hung += ($b -join ' '); Stop-Hard $p } }
$p = Start-App $RustExe $data @('--render-flyout', (Join-Path $dir 'no\such\folder\x.png')); $ended = $p.WaitForExit(15000); if (-not $ended) { Stop-Hard $p }
Check 'u2.4' ($hung.Count -eq 0 -and $ended -and $p.ExitCode -eq 1) 'odd arguments never hang, and a path that cannot be written gives exit code 1' "hung: $($hung -join '; '); unwritable path: ended $ended, code $(if ($ended) { $p.ExitCode })"
