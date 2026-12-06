# UI slice u3, the flyout's window. Starts only the flyout over made-up state (--flyout-sample), sends its window
# mouse and keyboard messages at the places its own layout dump gives, and reads its trace: what it showed, what it
# sent, what it would have opened. No engine, no settings, no C# build here; how it looks next to the C# flyout is
# the picture comparison's job (s10) and, in motion, the owner's.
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

# --- 1. It opens: where, how big, on which tab ---------------------------------------------------------------------
[void][E2E.Rect]::SetCursorPos(200, 200)
$s = Start-Sample 'running' @('--stay')
$w = Flyout-Window; $r = [E2E.Rect+R]::new(); if ($w) { [void][E2E.Rect]::GetWindowRect($w.Hwnd, [ref]$r) }
$png = Join-Path $s.Dir 'render.png'; $rp = Start-App $RustExe $s.Dir @('--render-flyout', $png, '--state', 'running', '--tab', 'live'); [void]$rp.WaitForExit(15000)
$size = if (Test-Path $png) { $b = [Drawing.Bitmap]::new($png); "$($b.Width)x$($b.Height)"; $b.Dispose() } else { 'no picture' }
$wa = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea
$inside = $w -and $r.L -ge $wa.Left -and $r.T -ge $wa.Top -and $r.Rt -le $wa.Right -and $r.B -le $wa.Bottom
Start-Sleep -Milliseconds 900
Check 'u3.1a' ($s.Shown -match ' tab=live$' -and $w -and $w.Visible -and $s.Ms -le 1500) 'the flyout opens, on Live while a game runs' "trace line after $($s.Ms) ms from process start: $($s.Shown); window visible: $($w.Visible)"
Check 'u3.1b' ($inside -and "$($r.Rt - $r.L)x$($r.B - $r.T)" -eq $size) 'it sits inside the work area and is the size the picture harness draws for the same state' "window $($r.L),$($r.T) $($r.Rt - $r.L)x$($r.B - $r.T); picture $size; work area $($wa.Left),$($wa.Top) $($wa.Width)x$($wa.Height); margins right $($wa.Right - $r.Rt), bottom $($wa.Bottom - $r.B)"
Shot 'live-running'; Show-Items 'live, running'

# --- 3. Controls send the C# commands --------------------------------------------------------------------------------
$n = (Trace-Lines).Count
$ok = Click (Find-Item '' '^Pause'); $after = New-Lines $n
Check 'u3.3a' ($ok -and ($after -contains 'sent SetPaused(true)')) 'the pause button sends SetPaused(true) and the flyout rebuilds' ($after -join ' | ')
Show-Items 'live, paused'
$n = (Trace-Lines).Count; $ok = Click (Find-Item '' '^Resume'); $after = New-Lines $n
Check 'u3.3b' ($ok -and ($after -contains 'sent SetPaused(false)')) 'Resume sends SetPaused(false)' ($after -join ' | ')
$n = (Trace-Lines).Count; $ok = Click (Find-Item 'tab:settings'); $after = New-Lines $n
Check 'u3.3c' ($ok -and ($after -contains 'tab settings')) 'a click on Settings changes the tab' ($after -join ' | ')
Shot 'settings'; Show-Items 'settings'
$n = (Trace-Lines).Count; $ok = Click (Find-Item 'delay:10'); $after = New-Lines $n
Check 'u3.3d' ($ok -and ($after -contains 'sent SetDelay(10)')) 'the 10 s choice sends SetDelay(10)' ($after -join ' | ')
$n = (Trace-Lines).Count; $ok = Click (Find-Item '' '^Start with Windows'); $after = New-Lines $n
Check 'u3.3e' ($ok -and ($after -match '^sent SetStartWithWindows\((true|false)\)$')) 'Start with Windows sends SetStartWithWindows' ($after -join ' | ')
$n = (Trace-Lines).Count; $ok = Click (Find-Item '' '^SDR while recording'); $after = New-Lines $n
Check 'u3.3f' ($ok -and ($after -match '^sent SetSdrWhileRecording\((true|false)\)$')) 'SDR while recording sends SetSdrWhileRecording' ($after -join ' | ')
# --- 9. Open actions (traced, not started) ------------------------------------------------------------------------------
$n = (Trace-Lines).Count; $ok = Click (Find-Item '' '^Open folder'); $after = New-Lines $n
Check 'u3.9' ($ok -and ($after -match '^opened explorer\.exe ') -and ($after -contains 'hidden')) 'Open folder would start Explorer on the data folder, and the flyout closes' ($after -join ' | ')

# --- 2. Toggle, the reopen guard, Esc ------------------------------------------------------------------------------------
$toggle = [E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestToggle'); $sync = [E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestSync')
Start-Sleep -Milliseconds 600
# --- 7. Hidden: nothing runs -----------------------------------------------------------------------------------------------
$s.P.Refresh(); $cpu0 = $s.P.TotalProcessorTime; $n = (Trace-Lines).Count; Start-Sleep -Seconds 15; $s.P.Refresh()
$cpu = ($s.P.TotalProcessorTime - $cpu0).TotalMilliseconds; $after = New-Lines $n
$timerOff = (Last-Timer) -ne 'timer on'
Check 'u3.7a' ($cpu -le 16 -and $after.Count -eq 0 -and $timerOff) 'hidden: no timer, nothing traced, no CPU over 15 s' "CPU: $cpu ms; last timer line: $(Last-Timer); $((Trace-Lines | Where-Object { $_ -match '^(motion|foreground|deactivated)' } | Select-Object -Unique) -join ', '); threads: $($s.P.Threads.Count); working set MB: $([math]::Round($s.P.WorkingSet64 / 1MB, 1)); private MB: $([math]::Round($s.P.PrivateMemorySize64 / 1MB, 1))"
$n = (Trace-Lines).Count; $l = (112 -shl 16) -bor 340; Post 0x0200 0 $l; Post 0x0201 1 $l; Post 0x0202 0 $l; Start-Sleep -Milliseconds 400; $after = New-Lines $n
Check 'u3.2d' (-not ($after -match '^sent ')) 'a click that reaches the hidden flyout does nothing' ($after -join ' | ')
$n = (Trace-Lines).Count; Post $toggle 0 0; Start-Sleep -Milliseconds 900; $after = New-Lines $n
Check 'u3.2a' (($after -match '^shown .* tab=live$') -and (Flyout-Window).Visible) 'a toggle opens it again, on Live because the game still runs' ($after -join ' | ')
$n = (Trace-Lines).Count; Post $toggle 0 0; Start-Sleep -Milliseconds 100; Post $toggle 0 0; Start-Sleep -Milliseconds 700; $after = New-Lines $n
Check 'u3.2b' (($after -contains 'hidden') -and -not ($after -match '^shown ') -and -not (Flyout-Window).Visible) 'a toggle hides it, and a second toggle 0.1 s later does not reopen it' ($after -join ' | ')
Start-Sleep -Milliseconds 400
# --- 4. Keys -----------------------------------------------------------------------------------------------------------------
Post $toggle 0 0; Start-Sleep -Milliseconds 900; [void](Click (Find-Item 'tab:settings')); Post $toggle 0 0; Start-Sleep -Milliseconds 900
$n = (Trace-Lines).Count; Post $sync 5 0; Start-Sleep -Milliseconds 300; Post $toggle 0 0; Start-Sleep -Milliseconds 900; $after = New-Lines $n
Check 'u3.2e' ([bool]($after -match '^shown .* tab=settings$')) 'with no game running it opens on the tab used last' ($after -join ' | ')
$n = (Trace-Lines).Count; Key 0x09; Key 0x09; $after = New-Lines $n
$focus = @($after | Where-Object { $_ -match '^focus ' })
Check 'u3.4a' ($focus.Count -eq 2 -and $focus[0] -ne $focus[1]) 'Tab moves the focus from item to item' ($after -join ' | ')
Shot 'focus'
$tabKey = Find-Item 'tab:games'
$n = (Trace-Lines).Count; [void](Click $tabKey); Show-Items 'games'; Shot 'games'
foreach ($ch in 'c', 'y') { Post 0x0102 ([int][char]$ch) 0; Start-Sleep -Milliseconds 200 }
$edit = Items | Where-Object Role -eq 'edit' | Select-Object -First 1
$rows = @(Items | Where-Object { $_.Name -match 'Cyberpunk' }).Count; $others = @(Items | Where-Object { $_.Name -match 'ELDEN RING|Apex' }).Count
Check 'u3.4b' ($rows -ge 1 -and $others -eq 0) 'typing on Games searches: "cy" leaves Cyberpunk 2077' "search box: $($edit.Name); Cyberpunk items: $rows; others: $others"
$n = (Trace-Lines).Count; Key 0x1B; $a1 = New-Lines $n; $still = (Flyout-Window).Visible; $n = (Trace-Lines).Count; Key 0x1B; $a2 = New-Lines $n
Check 'u3.4c' ($still -and -not ($a1 -contains 'hidden') -and ($a2 -contains 'hidden')) 'Esc first clears the search, then closes the flyout' "first: $($a1 -join ' | ') ## second: $($a2 -join ' | ')"
# --- 5. The wheel ----------------------------------------------------------------------------------------------------------------
Start-Sleep -Milliseconds 500; Post $toggle 0 0; Start-Sleep -Milliseconds 900
$first = { (Items | Where-Object { $_.Name -match '^Apex Legends' } | Select-Object -First 1).Y }
$y0 = & $first; $wr = [E2E.Rect+R]::new(); [void][E2E.Rect]::GetWindowRect((Flyout-Window).Hwnd, [ref]$wr); $pt = ((($wr.T + 200) -shl 16) -bor (($wr.L + 150) -band 0xFFFF))
Post 0x020A ((-120 -shl 16) -band 0xFFFFFFFF) $pt; Start-Sleep -Milliseconds 700; $y1 = & $first
for ($i = 0; $i -lt 30; $i++) { Post 0x020A ((-120 -shl 16) -band 0xFFFFFFFF) $pt; Start-Sleep -Milliseconds 30 }; Start-Sleep -Milliseconds 900; $y2 = & $first
for ($i = 0; $i -lt 3; $i++) { Post 0x020A ((-120 -shl 16) -band 0xFFFFFFFF) $pt; Start-Sleep -Milliseconds 30 }; Start-Sleep -Milliseconds 900; $y3 = & $first
$scrolls = @(Trace-Lines | Where-Object { $_ -match '^scroll ' })
Check 'u3.5' ($y1 -lt $y0 -and $y2 -lt $y1 -and $y3 -eq $y2 -and $scrolls.Count -ge 2) 'the wheel scrolls the library and stops at the end' "first row's y: $y0 -> $y1 after one notch -> $y2 at the end -> $y3 after three more; $($scrolls -join ', ')"
Shot 'games-scrolled'
# A game's HDR switch in the library.
$n = (Trace-Lines).Count; $sw1 = Items | Where-Object { $_.In -and $_.Role -eq 'check' } | Select-Object -Last 1; $ok = Click $sw1; $after = New-Lines $n
Check 'u3.3g' ($ok -and ($after -match '^sent SetGameHdr \{ exe: "[^"]+", on: (true|false) \}$')) 'a game''s switch in the library sends SetGameHdr for that game' "$($sw1.Name): $($after -join ' | ')"
# --- 6. Sync brings new state -------------------------------------------------------------------------------------------------------
$n = (Trace-Lines).Count; [void](Click (Find-Item 'tab:live')); Post $sync 4 0; Start-Sleep -Milliseconds 900
$paused = @(Items | Where-Object { $_.Name -match '^Paused|^Resume' }).Count
Check 'u3.6a' ($paused -ge 1) 'a sync with new state (paused) is shown at once' "items naming Paused or Resume: $paused; $((New-Lines $n) -join ' | ')"
Post $sync 2 0; Start-Sleep -Milliseconds 600; $c1 = (Items | Where-Object { $_.Name -match '\d+ s\b' -or $_.Name -match 'in \d' } | Select-Object -First 1).Name
Show-Items 'live, grace'
Start-Sleep -Milliseconds 1600; $c2 = (Items | Where-Object { $_.Name -match '\d+ s\b' -or $_.Name -match 'in \d' } | Select-Object -First 1).Name
Write-Host "         countdown text, 1.6 s apart: '$c1' -> '$c2'"
# --- 7b. Showing and still: the timer is off --------------------------------------------------------------------------------------
Post $sync 5 0; Start-Sleep -Seconds 3; $s.P.Refresh(); $cpu0 = $s.P.TotalProcessorTime; Start-Sleep -Seconds 10; $s.P.Refresh()
$cpu = ($s.P.TotalProcessorTime - $cpu0).TotalMilliseconds
$last = (Trace-Lines) | Where-Object { $_ -match '^timer ' } | Select-Object -Last 1
Check 'u3.7b' ((Flyout-Window).Visible -and (Last-Timer) -ne 'timer on' -and $cpu -le 100) 'showing with nothing moving: the animation timer is off, under 1 % of a core' "CPU in 10 s: $cpu ms; last timer line: $(Last-Timer)"
# --- 10. A panic in the flyout ------------------------------------------------------------------------------------------------------
Post ([E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestPanic')) 0 0; Start-Sleep -Milliseconds 900; $s.P.Refresh()
$err = Join-Path $s.Dir 'error.log'; $errText = if (Test-Path $err) { ((Get-Content $err | Select-Object -First 4) -join ' / ') } else { '' }
Check 'u3.10' (-not $s.P.HasExited -and $errText -match 'panic' -and -not (Flyout-Window).Visible) 'a panic in the flyout is logged, the flyout hides, the process carries on' "running: $(-not $s.P.HasExited); visible: $((Flyout-Window).Visible); error.log: $errText"
Copy-Item $s.Trace (Join-Path $Out 's11.trace.txt') -ErrorAction SilentlyContinue
End-Sample

# --- 2c. Without --stay: Esc ends the process ----------------------------------------------------------------------------------------
$s = Start-Sample 'idle'
Start-Sleep -Milliseconds 700; $tab = $s.Shown; $before = (Trace-Lines) -join ' | '; $had = [bool](Flyout-Window) -and -not ((Trace-Lines) -contains 'hidden')
Key 0x1B; $ended = $s.P.WaitForExit(1500)
if (-not $had) { Write-Host "         (the flyout had closed by itself before Esc: $before)" }
Check 'u3.2c' ($ended -and $s.P.ExitCode -eq 0) 'Esc closes the flyout and the sample run ends with exit code 0 within a second or so' "$tab; open until Esc: $had; ended: $ended; code: $(if ($ended) { $s.P.ExitCode }); $((Trace-Lines) -join ' | ')"
End-Sample
# Each state opens on the tab the C# rule gives.
$tabs = foreach ($st in 'stretch', 'grace', 'recording', 'paused', 'idle') { $s = Start-Sample $st; "$st -> $(($s.Shown -split 'tab=')[1])"; End-Sample }
Check 'u3.1c' (-not ($tabs | Where-Object { $_ -match '^(stretch|grace|recording|paused) -> ' -and $_ -notmatch '-> live$' })) 'it opens on Live while a game runs, the countdown runs, it is paused or a recorder holds HDR off' ($tabs -join '; ')
