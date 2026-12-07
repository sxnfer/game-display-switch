# Slice 2, the core switch. Part A runs both builds through the same game start and exit on this machine as it is
# (a runner has no HDR display) and compares what their switch logs say. Parts B to H give the Rust build a made-up
# HDR display (displays.fake, read only in a test run) so the switching itself, the wait, the state file and the
# ways out can be seen.
$game = Get-DummyGame
$list = @('# test', 'dsbench-game.exe  # Bench game')
$fake = '\\.\DISPLAY1|\\?\DISPLAY#FAKE#1|Fake HDR|hdr primary'
function New-Run([string]$name, [bool]$withFake, [string[]]$games = $list) {
    $d = New-DataDir $name
    [IO.File]::WriteAllLines((Join-Path $d 'games.txt'), $games)
    if ($withFake) { [IO.File]::WriteAllText((Join-Path $d 'displays.fake'), $fake + "`r`n") }
    $d
}
function Log-Of($d) { Join-Path $d 'display.log' }
function Started($d) { [void](Wait-Lines (Log-Of $d) ' start version=' 1 8) }

# --- A. The same start and exit in both builds --------------------------------------------------------------------
$d = New-Run 'core-a' $false
$p = Start-App $RustExe $d; Started $d; Start-Sleep -Milliseconds 1500
$g = Start-Game 4; $t0 = $g.StartTime
[void]$g.WaitForExit(8000); Start-Sleep -Seconds 6
$rust = Read-Log (Log-Of $d)
[void](Close-Rust $p 3000)
$det = $rust | Where-Object { $_ -match ' scan-detected ' } | Select-Object -First 1
$lat = if ($det) { [int]((Get-Time $det) - $t0).TotalMilliseconds } else { -1 }
Check 's2.1a' ($det -and $lat -ge -50 -and $lat -le 400) 'a listed game is noticed within 400 ms of starting (Rust)' "latency: $lat ms; $det"

Remove-Item (Join-Path $CsData 'display.log') -ErrorAction SilentlyContinue
[IO.File]::WriteAllLines((Join-Path $CsData 'games.txt'), $list)
$cs = Start-App $CsExe $null; [void](Wait-Lines (Join-Path $CsData 'display.log') ' start version=' 1 15); Start-Sleep -Milliseconds 1500
$g = Start-Game 4; $t0 = $g.StartTime
[void]$g.WaitForExit(8000); Start-Sleep -Seconds 6
$csLines = Read-Log (Join-Path $CsData 'display.log')
Stop-Hard $cs
$csDet = $csLines | Where-Object { $_ -match ' scan-detected ' } | Select-Object -First 1
$csLat = if ($csDet) { [int]((Get-Time $csDet) - $t0).TotalMilliseconds } else { -1 }
Write-Host "         C# latency on the same machine: $csLat ms; $csDet"
$rust | Set-Content (Join-Path $Out 's02a.rust.display.log'); $csLines | Set-Content (Join-Path $Out 's02a.cs.display.log')
# Lines only a later slice writes (the resolution slice's start-up revert) are left out of the comparison.
$later = @('startup-revert')
$from = { param($l) $i = 0; for (; $i -lt $l.Count; $i++) { if ($l[$i] -match ' scan-rate | scan-detected ') { break } }; if ($i -lt $l.Count) { $l[$i..($l.Count - 1)] } else { @() } }
$sr = @(Get-Shape (& $from $rust) $later); $sc = @(Get-Shape (& $from $csLines) $later)
$names = { param($s) ($s | ForEach-Object { ($_ -split ' ')[0] }) -join ' ' }
Check 's2.1b' ((& $names $sr) -eq (& $names $sc) -and $sr.Count -gt 3) 'both builds write the same lines in the same order for a game that starts and closes' "Rust: $(& $names $sr) || C#: $(& $names $sc)"
$diff = @(); for ($i = 0; $i -lt [math]::Min($sr.Count, $sc.Count); $i++) { if ($sr[$i] -ne $sc[$i]) { $diff += "Rust: $($sr[$i])  ||  C#: $($sc[$i])" } }
Check 's2.1c' ($diff.Count -eq 0 -and $sr.Count -eq $sc.Count) 'each of those lines has the same keys and the same outcome in both builds' ($diff -join ' ## ')
$rates = { param($l) (@($l | Where-Object { $_ -match ' scan-rate ' } | ForEach-Object { if ($_ -match 'everyMs=(\d+)') { $Matches[1] } }) -join ',') }
Check 's2.2' ((& $rates $rust) -eq (& $rates $csLines) -and (& $rates $rust) -match '250.*1000.*250') 'the look-out rate goes 250 ms, 1 s with a game, 250 ms again, as in the C# build' "Rust: $(& $rates $rust); C#: $(& $rates $csLines)"

# --- B. With a made-up HDR display: on, the wait, off, the state file ------------------------------------------------
$d = New-Run 'core-b' $true
$p = Start-App $RustExe $d; Started $d; Start-Sleep -Milliseconds 800
$g = Start-Game 3
$on = Wait-Lines (Log-Of $d) ' hdr-on .*-> on' 1 3 | Select-Object -First 1
$state = Join-Path $d 'hdr.state'
# The log line comes just before the file is saved, so give the file a moment rather than read in between.
$stateText = ''; for ($i = 0; $i -lt 40 -and -not $stateText; $i++) { if (Test-Path $state) { $stateText = [IO.File]::ReadAllText($state) }; if (-not $stateText) { Start-Sleep -Milliseconds 25 } }
Check 's2.3a' ($on -and $stateText -eq "\\?\DISPLAY#FAKE#1`r`n") 'the game starts: HDR is switched on and hdr.state names the display' "$on; hdr.state: $($stateText.Trim()); displays.fake: $((Get-Content (Join-Path $d 'displays.fake')) -join ' ')"
[void]$g.WaitForExit(6000)
$gs = Wait-Lines (Log-Of $d) ' grace-start ' 1 3 | Select-Object -First 1
$gf = Wait-Lines (Log-Of $d) ' grace-fire ' 1 6 | Select-Object -First 1
$off = Wait-Lines (Log-Of $d) ' hdr-off .*-> off' 1 3 | Select-Object -First 1
$wait = if ($gs -and $gf) { ((Get-Time $gf) - (Get-Time $gs)).TotalSeconds } else { -1 }
Check 's2.3b' ($off -and [math]::Abs($wait - 3) -le 0.3 -and -not (Test-Path $state)) 'the game closes: 3 s later HDR goes back and hdr.state is gone' "wait: $wait s; $gf; $off; displays.fake: $((Get-Content (Join-Path $d 'displays.fake')) -join ' '); hdr.state there: $(Test-Path $state)"
# A game started again inside the wait keeps HDR on.
$g = Start-Game 2; [void](Wait-Lines (Log-Of $d) ' hdr-on .*-> on' 2 3); [void]$g.WaitForExit(5000); Start-Sleep -Milliseconds 1200
$g2 = Start-Game 2; Start-Sleep -Milliseconds 2600
$offs = @(Read-Log (Log-Of $d) | Where-Object { $_ -match ' hdr-off .*-> off' })
Check 's2.3c' ($offs.Count -eq 1) 'a game started again inside the wait cancels it: HDR stays on' "hdr-off lines so far: $($offs.Count)"
[void]$g2.WaitForExit(5000)

# --- D. Pause by the hotkey's message, mid-game -----------------------------------------------------------------------
$g = Start-Game 20; [void](Wait-Lines (Log-Of $d) ' tracked ' 4 4); Start-Sleep -Milliseconds 300
$n = @(Read-Log (Log-Of $d)).Count
Post-Tray $p 0x0312 1
$pause = Wait-Lines (Log-Of $d) ' pause ' 1 3 | Select-Object -Last 1
Start-Sleep -Milliseconds 600
$after = @(Read-Log (Log-Of $d))[$n..9999]
Check 's2.6a' ($pause -and ($after -match ' hdr-off .*-> off') -and -not ((Get-Content (Join-Path $d 'displays.fake') -Raw) -match '\bon\b')) 'pause (Ctrl+Alt+H) mid-game puts HDR back at once' "$pause; display: $((Get-Content (Join-Path $d 'displays.fake')) -join ' ')"
$n = @(Read-Log (Log-Of $d)).Count
Post-Tray $p 0x0312 1
$res = Wait-Lines (Log-Of $d) ' resume ' 1 3 | Select-Object -Last 1
Start-Sleep -Milliseconds 600
$after = @(Read-Log (Log-Of $d))[$n..9999]
Check 's2.6b' ($res -and ($after -match ' hdr-on .*-> on')) 'resume switches HDR on again for the game that still runs' "$res; $($after -match ' hdr-on ' | Select-Object -Last 1)"

# --- F. Exit mid-game puts HDR back -----------------------------------------------------------------------------------
$closed = Close-Rust $p 4000
$exit = Read-Log (Log-Of $d) | Where-Object { $_ -match ' exit ' } | Select-Object -Last 1
Check 's2.8a' ($closed -and $p.ExitCode -eq 0 -and $exit -match 'hdrOwned=1 running=1' -and -not ((Get-Content (Join-Path $d 'displays.fake') -Raw) -match '\bon\b') -and -not (Test-Path $state)) 'Exit mid-game: the exit line, HDR back, hdr.state gone' "$exit; display: $((Get-Content (Join-Path $d 'displays.fake')) -join ' ')"
Copy-Item (Log-Of $d) (Join-Path $Out 's02b.rust.display.log')

# --- C. Killed mid-game, then started again -----------------------------------------------------------------------------
$d = New-Run 'core-c' $true
$p = Start-App $RustExe $d; Started $d
Stop-Games; $g = Start-Game 25; [void](Wait-Lines (Log-Of $d) ' hdr-on .*-> on' 1 4)
Stop-Hard $p
$left = (Test-Path (Join-Path $d 'hdr.state')) -and ((Get-Content (Join-Path $d 'displays.fake') -Raw) -match '\bon\b')
$p = Start-App $RustExe $d
$rec = Wait-Lines (Log-Of $d) ' recover-hdr ' 1 6 | Select-Object -Last 1
Start-Sleep -Milliseconds 1500
$offsBefore = @(Read-Log (Log-Of $d) | Where-Object { $_ -match ' hdr-off .*-> off' }).Count
Stop-Games
$off = Wait-Lines (Log-Of $d) ' hdr-off .*-> off' 1 6 | Select-Object -Last 1
Check 's2.5a' ($left -and $rec -match 'takenBack=1' -and $offsBefore -eq 0 -and $off) 'killed mid-game: the next start takes its HDR back, keeps it while the game runs, and switches it off after the game' "left on with a state file: $left; $rec; off while the game ran: $offsBefore; $off"

# --- H. The app dying on an error mid-game ----------------------------------------------------------------------------
$g = Start-Game 20; [void](Wait-Lines (Log-Of $d) ' hdr-on .*-> on' 2 4)
Post-Tray $p ([E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestPanic')) 1
$gone = $p.WaitForExit(6000)
Check 's2.8b' ($gone -and $p.ExitCode -ne 0 -and -not ((Get-Content (Join-Path $d 'displays.fake') -Raw) -match '\bon\b')) 'an error that ends the app mid-game still puts HDR back first' "exited: $gone, code: $(if ($gone) { $p.ExitCode }); display: $((Get-Content (Join-Path $d 'displays.fake')) -join ' '); $(Read-Log (Log-Of $d) | Where-Object { $_ -match ' last-chance | hdr-off ' } | Select-Object -Last 2)"
Stop-Games
Copy-Item (Log-Of $d) (Join-Path $Out 's02c.rust.display.log')

# A broken state file never stops the app.
$d = New-Run 'core-c2' $true
[IO.File]::WriteAllBytes((Join-Path $d 'hdr.state'), [byte[]](0, 255, 13, 10, 92, 92, 0, 200, 201))
$p = Start-App $RustExe $d; Started $d; Start-Sleep -Seconds 1; $p.Refresh()
Check 's2.5b' (-not $p.HasExited) 'a broken hdr.state does not stop the app' "running: $(-not $p.HasExited); $(Read-Log (Log-Of $d) | Where-Object { $_ -match 'recover' } | Select-Object -Last 1)"
[void](Close-Rust $p 3000)

# --- E. games.txt saved while the game already runs -------------------------------------------------------------------
$d = New-Run 'core-e' $true @('# nothing yet')
$g = Start-Game 15
$p = Start-App $RustExe $d; Started $d; Start-Sleep -Seconds 2
$none = @(Read-Log (Log-Of $d) | Where-Object { $_ -match ' scan-detected ' }).Count
$saved = Get-Date
[IO.File]::WriteAllLines((Join-Path $d 'games.txt'), $list)
$det = Wait-Lines (Log-Of $d) ' scan-detected ' 1 4 | Select-Object -First 1
$took = if ($det) { [int]((Get-Time $det) - $saved).TotalMilliseconds } else { -1 }
Check 's2.7' ($none -eq 0 -and $det -and $took -le 1500) 'a game added to games.txt while it runs is picked up within 1.5 s of saving' "before: $none; after $took ms: $det"
[void](Close-Rust $p 3000); Stop-Games
Copy-Item (Log-Of $d) (Join-Path $Out 's02e.rust.display.log')

# --- G. --bench-scan --------------------------------------------------------------------------------------------------
$d = New-DataDir 'bench'
$outFile = Join-Path $d 'scan.txt'
$sw = [Diagnostics.Stopwatch]::StartNew()
$p = Start-App $RustExe $d @('--bench-scan', $outFile); $done = $p.WaitForExit(120000)
$num = if (Test-Path $outFile) { (Get-Content $outFile -Raw).Trim() } else { '' }
Check 's2.10' ($done -and $p.ExitCode -eq 0 -and $num -match '^\d+(\.\d+)?$' -and -not (Test-Path (Join-Path $d 'display.log')) -and -not (Test-Path (Join-Path $d 'games.txt'))) '--bench-scan writes one number and touches nothing else' "µs per snapshot: $num ($((Get-Process).Count) processes), took $([int]$sw.Elapsed.TotalSeconds) s, other files: $((Get-ChildItem $d | Where-Object Name -ne 'scan.txt' | ForEach-Object Name) -join ', ')"

# --- Idle: nothing written on a timer, one thread besides the watcher -------------------------------------------------
$d = New-Run 'core-idle' $false
$p = Start-App $RustExe $d; Started $d; Start-Sleep -Seconds 3
$n = @(Read-Log (Log-Of $d)).Count; $cpu0 = $p.TotalProcessorTime; Start-Sleep -Seconds 20; $p.Refresh()
$n2 = @(Read-Log (Log-Of $d)).Count; $cpu = ($p.TotalProcessorTime - $cpu0).TotalMilliseconds
# The thread count is reported, not judged: Windows adds thread-pool workers of its own to any process with a window
# and lets them go after a while. What is judged is that nothing runs between looks: no log line, next to no CPU.
$pct = [math]::Round($cpu / 200, 2)
Check 's2.12' ($n2 -eq $n -and $pct -lt 1 -and -not (Test-Path (Join-Path $d 'error.log'))) 'idle: no log line on a timer, under 1 % of a core at the 250 ms look, no errors' "lines written in 20 s: $($n2 - $n); CPU in 20 s: $cpu ms ($pct % of a core); threads: $($p.Threads.Count); private MB: $([math]::Round($p.PrivateMemorySize64 / 1MB, 1)); handles: $($p.HandleCount)"
[void](Close-Rust $p 3000)
# The C# build idle on the same machine, for scale (not a check).
[IO.File]::WriteAllLines((Join-Path $CsData 'games.txt'), $list)
$cs = Start-App $CsExe $null; [void](Wait-Lines (Join-Path $CsData 'display.log') ' start version=' 1 15); Start-Sleep -Seconds 3
$cpu0 = $cs.TotalProcessorTime; Start-Sleep -Seconds 20; $cs.Refresh(); $cpu = ($cs.TotalProcessorTime - $cpu0).TotalMilliseconds
Write-Host "         C# idle for scale: CPU in 20 s: $cpu ms ($([math]::Round($cpu / 200, 2)) % of a core); threads: $($cs.Threads.Count); private MB: $([math]::Round($cs.PrivateMemorySize64 / 1MB, 1)); handles: $($cs.HandleCount)"
Stop-Hard $cs
