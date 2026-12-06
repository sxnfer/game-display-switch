# Slice 1, the skeleton: the exe itself, a first run, the game list, the single-instance lock shared with the C#
# build, a clean exit, and staying up with nothing to do.
$startLine = '^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3} start version=0\.0\.0 games=(\d+)'

# 1. The exe: a GUI program with the manifest inside.
$bytes = [IO.File]::ReadAllBytes($RustExe)
$pe = [BitConverter]::ToInt32($bytes, 0x3C)
$subsystem = [BitConverter]::ToUInt16($bytes, $pe + 24 + 68)
Check 's1.1a' ($subsystem -eq 2) 'the exe is a GUI program (no console window)' "PE subsystem=$subsystem, size=$($bytes.Length) bytes"
$text = [Text.Encoding]::ASCII.GetString($bytes)
Check 's1.1b' ($text.Contains('PerMonitorV2') -and $text.Contains('asInvoker')) 'app.manifest is embedded' "PerMonitorV2: $($text.Contains('PerMonitorV2')), asInvoker: $($text.Contains('asInvoker'))"

# 2. A first run in a folder of its own. The real folder must not appear (the C# build hasn't run yet on this runner).
$realBefore = Test-Path $CsData
$d = New-DataDir 'first'
$log = Join-Path $d 'display.log'
$p = Start-App $RustExe $d
$lines = Wait-Lines $log $startLine 1 5
Check 's1.2a' ($lines.Count -eq 1 -and (Test-Path (Join-Path $d 'games.txt'))) 'a first run writes games.txt and a start line within 5 s' "$($lines | Select-Object -Last 1)"
$tray = Get-Windows $p.Id | Where-Object { $_.Class -eq 'HdrSwitch.Tray' }
Check 's1.2b' ([bool]$tray -and -not $tray.Visible) 'it has one hidden window of class HdrSwitch.Tray' "windows: $((Get-Windows $p.Id | ForEach-Object { $_.Class + ($(if ($_.Visible) { '(visible)' } else { '' })) }) -join ', ')"
Check 's1.2c' ((Test-Path $CsData) -eq $realBefore) 'the real %AppData%\HdrSwitch is left alone' "existed before: $realBefore, after: $(Test-Path $CsData)"
$rustFirst = [IO.File]::ReadAllBytes((Join-Path $d 'games.txt'))

# 5a. A second copy: the box, and no second start line.
$p2 = Start-App $RustExe $d
$box = Wait-Box $p2.Id 5
Start-Sleep -Milliseconds 500
$starts = @(Read-Log $log | Where-Object { $_ -match $startLine })
Check 's1.5a' ([bool]$box -and $starts.Count -eq 1) 'a second copy shows "already running" and never starts' "box: $([bool]$box), start lines: $($starts.Count)"
Stop-Hard $p2

# 5b. --updated waits for the first copy to go, then starts.
$p3 = Start-App $RustExe $d @('--updated')
Start-Sleep -Seconds 2
$waiting = (-not $p3.HasExited) -and (@(Read-Log $log | Where-Object { $_ -match $startLine }).Count -eq 1) -and -not (Wait-Box $p3.Id 0.2)
# 6. Exit by WM_CLOSE: gone within 2 s, exit code 0, an exit line.
$sw = [Diagnostics.Stopwatch]::StartNew()
$closed = Close-Rust $p 2000
$ms = $sw.ElapsedMilliseconds
$exitLine = @(Read-Log $log | Where-Object { $_ -match '^\S+ \S+ exit\b' })
Check 's1.6' ($closed -and $p.ExitCode -eq 0 -and $exitLine.Count -eq 1) 'WM_CLOSE ends it within 2 s with exit code 0 and an exit line' "exited: $closed in $ms ms, code: $(if ($closed) { $p.ExitCode }), line: $($exitLine | Select-Object -Last 1)"
$starts = Wait-Lines $log $startLine 2 16
Check 's1.5b' ($waiting -and $starts.Count -eq 2) 'a copy started with --updated waits for the old one, then starts' "waited without a box or a start line: $waiting; start lines after the old copy left: $($starts.Count)"
[void](Close-Rust $p3 2000)
Check 's1.6b' ($p3.HasExited -and $p3.ExitCode -eq 0) 'the mutex was free again: the waiting copy ran and exited cleanly' "code: $(if ($p3.HasExited) { $p3.ExitCode })"

# 4 (Rust half). A game list with every kind of line.
$sample = @(
    '# a comment', '', 'cs2.exe  # Counter-Strike 2', 'Witcher3.EXE', '  spaced.exe   ', '-never.exe # stays in SDR',
    'both.exe', '-both.exe', 'C:\Games\Some Game\game.exe', 'noext', '"quoted.exe"', 'cs2.exe', '   # only a note', '-', 'a b c.exe # spaces'
)
$d4 = New-DataDir 'list'
[IO.File]::WriteAllLines((Join-Path $d4 'games.txt'), $sample)
$p = Start-App $RustExe $d4
$l = Wait-Lines (Join-Path $d4 'display.log') $startLine 1 5 | Select-Object -Last 1
$rustGames = if ($l -match $startLine) { [int]$Matches[1] } else { -1 }
$unchanged = ((Get-Content (Join-Path $d4 'games.txt')) -join "`n") -eq ($sample -join "`n")
Check 's1.4a' ($rustGames -ge 0 -and $unchanged) 'a mixed games.txt loads and is not rewritten by loading' "games=$rustGames, file unchanged: $unchanged"

# 7. Thirty seconds with nothing to do: still up, no error.log.
Start-Sleep -Seconds 30
$p.Refresh()
$errs = Get-ChildItem $d, $d4 -Filter error.log -ErrorAction SilentlyContinue
Check 's1.7' ((-not $p.HasExited) -and -not $errs) 'idle for 30 s: still running, nothing in error.log' "running: $(-not $p.HasExited), error.log: $(if ($errs) { Get-Content $errs[0].FullName -TotalCount 5 | Out-String } else { 'none' }), threads: $($p.Threads.Count), handles: $($p.HandleCount), private MB: $([math]::Round($p.PrivateMemorySize64 / 1MB, 1))"

# 5c. With the Rust build running, the C# build refuses (the same mutex).
$cs = Start-App $CsExe $null
$box = Wait-Box $cs.Id 8
Check 's1.5c' ([bool]$box -and -not (Test-Path (Join-Path $CsData 'display.log'))) 'with the Rust build running, the C# build says "already running"' "box: $([bool]$box), C# start line written: $(Test-Path (Join-Path $CsData 'display.log'))"
Stop-Hard $cs
[void](Close-Rust $p 2000)

# 3 and 4 (C# half), 5d. The C# build on its own first run; then the Rust build refuses while it runs.
$cs = Start-App $CsExe $null
$csLog = Join-Path $CsData 'display.log'
$csStart = Wait-Lines $csLog '^\S+ \S+ start version=' 1 15 | Select-Object -Last 1
$p = Start-App $RustExe $d
$box = Wait-Box $p.Id 5
$starts = @(Read-Log $log | Where-Object { $_ -match $startLine })
Check 's1.5d' ([bool]$box -and $starts.Count -eq 2) 'with the C# build running, the Rust build says "already running"' "C#: $csStart; box: $([bool]$box); Rust start lines (2 from before): $($starts.Count)"
Stop-Hard $p
Start-Sleep -Seconds 3   # the C# first run looks for games in the background and may save the list again
$csFirst = [IO.File]::ReadAllBytes((Join-Path $CsData 'games.txt'))
$csGames = if ($csStart -match ' games=(\d+)') { [int]$Matches[1] } else { -1 }
Copy-Item (Join-Path $CsData 'games.txt') (Join-Path $Out 'games.first.cs.txt')
[IO.File]::WriteAllBytes((Join-Path $Out 'games.first.rust.txt'), $rustFirst)
$same = [Convert]::ToBase64String($csFirst) -eq [Convert]::ToBase64String($rustFirst)
Check 's1.3' ($same -or $csGames -ne 0) 'a first run''s games.txt is byte for byte the C# one (when the C# scan found no games)' "same: $same, C# games at start: $csGames, bytes C#/Rust: $($csFirst.Length)/$($rustFirst.Length)"
if (-not $same) {
    # The C# first run found games on this runner: compare what comes before the first game line instead.
    $head = { param($b) $t = [Text.Encoding]::UTF8.GetString($b); $t.Substring(0, $t.IndexOf("`r`n`r`n") + 4) }
    Check 's1.3h' ((& $head $csFirst) -eq (& $head $rustFirst)) 'the header of games.txt is the C# one' "C# first bytes: $([BitConverter]::ToString($csFirst[0..7])), Rust: $([BitConverter]::ToString($rustFirst[0..7]))"
}
Stop-Hard $cs

[IO.File]::WriteAllLines((Join-Path $CsData 'games.txt'), $sample)
Remove-Item $csLog -ErrorAction SilentlyContinue
$cs = Start-App $CsExe $null
$csStart = Wait-Lines $csLog '^\S+ \S+ start version=' 1 15 | Select-Object -Last 1
$csGames = if ($csStart -match ' games=(\d+)') { [int]$Matches[1] } else { -1 }
Check 's1.4b' ($csGames -ge 0 -and $csGames -eq $rustGames) 'both builds count the same games in the same mixed games.txt' "C#: games=$csGames, Rust: games=$rustGames"
Stop-Hard $cs
Copy-Item $log (Join-Path $Out 's01.rust.display.log')
Copy-Item $csLog (Join-Path $Out 's01.cs.display.log') -ErrorAction SilentlyContinue

# 8. An unexpected error. Only a test run (HDRSWITCH_DATA set) answers this message: wParam 0 panics on the UI thread,
# anything else on another thread.
$d8 = New-DataDir 'panic'
$p = Start-App $RustExe $d8
[void](Wait-Lines (Join-Path $d8 'display.log') $startLine 1 5)
$msg = [E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestPanic')
$w = Get-Windows $p.Id | Where-Object { $_.Class -eq 'HdrSwitch.Tray' } | Select-Object -First 1
[void][E2E.Win]::PostMessageW($w.Hwnd, $msg, [IntPtr]::Zero, [IntPtr]::Zero)
Start-Sleep -Seconds 2
$p.Refresh()
$err = Join-Path $d8 'error.log'
$entry = if (Test-Path $err) { Get-Content $err -Raw } else { '' }
Check 's1.8a' ((-not $p.HasExited) -and $entry -match '^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d  ' -and $entry -match '\.rs:\d+') 'a panic on the UI thread is written to error.log and the app carries on' "running: $(-not $p.HasExited); error.log: $(($entry -split "`r?`n" | Select-Object -First 3) -join ' | ')"
$boxes = Get-Windows $p.Id | Where-Object { $_.Visible }
Check 's1.8b' (-not $boxes) 'no dialog is shown for it' "visible windows: $(@($boxes).Count)"
[void][E2E.Win]::PostMessageW($w.Hwnd, $msg, [IntPtr]1, [IntPtr]::Zero)
$gone = $p.WaitForExit(5000)
$entry2 = if (Test-Path $err) { Get-Content $err -Raw } else { '' }
$last = @(Read-Log (Join-Path $d8 'display.log') | Where-Object { $_ -match ' last-chance ' })
Check 's1.8c' ($gone -and $p.ExitCode -ne 0 -and $entry2 -match 'closing' -and $last.Count -eq 1) 'a panic on another thread is written, the last-chance step runs and the process ends with an error code' "exited: $gone, code: $(if ($gone) { $p.ExitCode }), 'closing' in error.log: $($entry2 -match 'closing'), line: $($last | Select-Object -Last 1)"
Copy-Item $err (Join-Path $Out 's01.rust.error.log') -ErrorAction SilentlyContinue
