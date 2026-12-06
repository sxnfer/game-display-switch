# Slice 3, Steam's Play. This script plays Steam: it writes Apps\<id>\Running under a Steam key, as Steam does the
# moment Play is pressed. The Rust build, in a test run, reads that key from under its test settings key; the C# build
# can only read the real HKCU\Software\Valve\Steam, which on a runner belongs to nobody. Part A runs both builds
# through the same presses and compares their switch logs; the other parts give the Rust build a made-up HDR display.
$game = Get-DummyGame
$list = @('# test', 'dsbench-game.exe  # Steam: Bench Game')
$fake = '\\.\DISPLAY1|\\?\DISPLAY#FAKE#1|Fake HDR|hdr primary'
$rustKey = 'HKCU:\Software\HDR Switch Test\Steam'
$csKey = 'HKCU:\Software\Valve\Steam'
$steamDir = New-DataDir 'steam'
New-Item -ItemType Directory -Force (Join-Path $steamDir 'steamapps') | Out-Null
[IO.File]::WriteAllText((Join-Path $steamDir 'steamapps\appmanifest_730.acf'), "`"AppState`"`n{`n`t`"appid`"`t`t`"730`"`n`t`"name`"`t`t`"Bench Game`"`n`t`"installdir`"`t`t`"bench`"`n}`n")
[IO.File]::WriteAllText((Join-Path $steamDir 'steamapps\appmanifest_10.acf'), "`"AppState`"`n{`n`t`"appid`"`t`t`"10`"`n`t`"name`"`t`t`"Not On The List`"`n}`n")

function New-Steam([string]$key) {
    Remove-Item $key -Recurse -Force -ErrorAction SilentlyContinue
    New-Item "$key\Apps\730" -Force | Out-Null
    Set-ItemProperty $key -Name SteamPath -Value $steamDir -Type String
    Set-ItemProperty "$key\Apps\730" -Name Running -Value 0 -Type DWord
}
# Play (1) or the game closing in Steam (0). Returns when it was written.
function Set-Running([string]$key, [int]$id, [int]$value) {
    if (-not (Test-Path "$key\Apps\$id")) { New-Item "$key\Apps\$id" -Force | Out-Null }
    Set-ItemProperty "$key\Apps\$id" -Name Running -Value $value -Type DWord
    Get-Date
}
function New-Run([string]$name, [bool]$withFake) {
    $d = New-DataDir $name
    [IO.File]::WriteAllLines((Join-Path $d 'games.txt'), $list)
    if ($withFake) { [IO.File]::WriteAllText((Join-Path $d 'displays.fake'), $fake + "`r`n") }
    $d
}
function Log-Of($d) { Join-Path $d 'display.log' }
function Started($log) { [void](Wait-Lines $log ' start version=' 1 15) }
function Fake-On($d) { (Get-Content (Join-Path $d 'displays.fake') -Raw) -match '\bon\b' }
function Since($log, [int]$n) { $l = @(Read-Log $log); if ($l.Count -gt $n) { $l[$n..($l.Count - 1)] } else { @() } }

# The presses of part A, the same for either build: Play and the game arrives; an app that is no game on the list and
# one Steam has no manifest for; Play again with no game, through the whole minute.
function Play-Through([string]$key, [string]$log) {
    Start-Sleep -Milliseconds 1500
    [void](Set-Running $key 730 1); Start-Sleep -Seconds 2
    $g = Start-Game 4; [void]$g.WaitForExit(8000); Start-Sleep -Seconds 6
    [void](Set-Running $key 730 0); Start-Sleep -Milliseconds 700
    [void](Set-Running $key 10 1); Start-Sleep -Milliseconds 700
    [void](Set-Running $key 999 1); Start-Sleep -Milliseconds 700
    [void](Set-Running $key 730 1)
    [void](Wait-Lines $log ' steam-timeout ' 1 66); Start-Sleep -Seconds 5
    Read-Log $log
}

# --- A. The same presses in both builds ---------------------------------------------------------------------------
New-Steam $rustKey
$d = New-Run 'steam-a' $false
$p = Start-App $RustExe $d; Started (Log-Of $d)
$rust = @(Play-Through $rustKey (Log-Of $d))
[void](Close-Rust $p 3000)
$rustErr = Test-Path (Join-Path $d 'error.log')

New-Steam $csKey
$csLog = Join-Path $CsData 'display.log'
Remove-Item $csLog -ErrorAction SilentlyContinue
[IO.File]::WriteAllLines((Join-Path $CsData 'games.txt'), $list)
$cs = Start-App $CsExe $null; Started $csLog
$csLines = @(Play-Through $csKey $csLog)
Stop-Hard $cs
Remove-Item $csKey -Recurse -Force -ErrorAction SilentlyContinue
$rust | Set-Content (Join-Path $Out 's03a.rust.display.log'); $csLines | Set-Content (Join-Path $Out 's03a.cs.display.log')

# Lines only the resolution slice writes are left out of the comparison: its start-up revert, and the C# build's
# "revert -> nothing to put back (no mode of ours)" after a settle.
$later = @('startup-revert', 'revert')
$from = { param($l) $i = 0; for (; $i -lt $l.Count; $i++) { if ($l[$i] -match ' steam-running ') { break } }; if ($i -lt $l.Count) { $l[$i..($l.Count - 1)] } else { @() } }
$sr = @(Get-Shape (& $from $rust) $later); $sc = @(Get-Shape (& $from $csLines) $later)
$names = { param($s) ($s | ForEach-Object { ($_ -split ' ')[0] }) -join ' ' }
Check 's3.A1' ((& $names $sr) -eq (& $names $sc) -and (& $names $sr) -match 'steam-running.*steam-prelaunch.*steam-window.*steam-running.*steam-running.*steam-timeout') 'both builds write the same lines in the same order for Play, the game, two apps that are no listed game, and Play with no game' "Rust: $(& $names $sr) || C#: $(& $names $sc)"
$diff = @(); for ($i = 0; $i -lt [math]::Min($sr.Count, $sc.Count); $i++) { if ($sr[$i] -ne $sc[$i]) { $diff += "Rust: $($sr[$i])  ||  C#: $($sc[$i])" } }
Check 's3.A2' ($diff.Count -eq 0 -and $sr.Count -eq $sc.Count -and $sr.Count -gt 8) 'each of those lines has the same keys and the same outcome in both builds' "$($sr.Count) lines; $($diff -join ' ## ')"
# The values that say what Steam did, word for word in both.
$pick = { param($l) @($l | Where-Object { $_ -match ' steam-running | steam-window | steam-timeout | launch ' } | ForEach-Object { $_.Substring(24) -replace 'pid=\d+', 'pid=N' }) }
$vr = @(& $pick $rust); $vc = @(& $pick $csLines)
Check 's3.A3' (($vr -join "`n") -eq ($vc -join "`n") -and $vr.Count -ge 7) 'the steam-running, steam-window, steam-timeout and launch lines are the same text in both builds' "Rust: $($vr -join ' ## ') |||| C#: $($vc -join ' ## ')"
$span = { param($l) $a = $l | Where-Object { $_ -match ' steam-prelaunch ' } | Select-Object -Last 1; $b = $l | Where-Object { $_ -match ' steam-timeout ' } | Select-Object -Last 1; if ($a -and $b) { [math]::Round(((Get-Time $b) - (Get-Time $a)).TotalSeconds, 2) } else { -1 } }
Check 's3.3a' ([math]::Abs((& $span $rust) - 60) -le 1 -and -not $rustErr) 'no game after Play: the wait ends 60 s (within 1 s) after Play, and nothing is in error.log' "Rust: $(& $span $rust) s; C#: $(& $span $csLines) s; error.log: $rustErr"
$after = { param($l) $i = 0; for (; $i -lt $l.Count; $i++) { if ($l[$i] -match ' steam-timeout ') { break } }; (@($l[$i..($l.Count - 1)] | ForEach-Object { ($_ -split ' ')[2] } | Where-Object { $later -notcontains $_ }) -join ' ') }
Check 's3.3b' ((& $after $rust) -eq (& $after $csLines)) 'what follows the timeout is the same in both (settle at once, no further wait)' "Rust: $(& $after $rust) || C#: $(& $after $csLines)"

# --- B. With a made-up HDR display: Play switches before any process ------------------------------------------------
New-Steam $rustKey
$d = New-Run 'steam-b' $true
$p = Start-App $RustExe $d; Started (Log-Of $d); Start-Sleep -Milliseconds 1200
Stop-Games
$t0 = Set-Running $rustKey 730 1
$on = Wait-Lines (Log-Of $d) ' hdr-on .*-> on' 1 3 | Select-Object -First 1
$ms = if ($on) { [int]((Get-Time $on) - $t0).TotalMilliseconds } else { -1 }
$none = @(Get-Process dsbench-game -ErrorAction SilentlyContinue).Count
Start-Sleep -Milliseconds 300
Post-Tray $p ([E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestCommand')) 0; Start-Sleep -Milliseconds 500
$snap = if (Test-Path (Join-Path $d 'snapshot.txt')) { Get-Content (Join-Path $d 'snapshot.txt') -Raw } else { '' }
$live = (@($snap -split "`r?`n" | Where-Object { $_ -match '^\s+(game|hdr_on|hdr_ours|screen|grace_left_ms): ' } | ForEach-Object { $_.Trim() }) -join ' ')
Check 's3.1a' ($on -and $ms -ge -50 -and $ms -le 500 -and $none -eq 0 -and (Fake-On $d)) 'Play switches HDR on within 500 ms, with no process of the game' "$ms ms after the registry write; game processes: $none; $on; display: $((Get-Content (Join-Path $d 'displays.fake')) -join ' ')"
Check 's3.1b' ($snap -match '(?m)^\s+game: None,' -and $snap -match 'hdr_on: true,' -and $snap -match 'hdr_ours: true,') 'what the flyout is given then: HDR on and ours, no game yet' $live
Copy-Item (Join-Path $d 'snapshot.txt') (Join-Path $Out 's03b.snapshot.txt') -ErrorAction SilentlyContinue

# The game's process arrives inside the minute.
$g = Start-Game 4
$win = Wait-Lines (Log-Of $d) ' steam-window .*-> ended' 1 3 | Select-Object -First 1
$launch = Read-Log (Log-Of $d) | Where-Object { $_ -match ' launch .*from=process' } | Select-Object -Last 1
[void]$g.WaitForExit(8000)
$off = Wait-Lines (Log-Of $d) ' hdr-off .*-> off' 1 6 | Select-Object -First 1
Start-Sleep -Seconds 1
$all = @(Read-Log (Log-Of $d))
$ons = @($all | Where-Object { $_ -match ' hdr-on .*-> on' }).Count
$timeouts = @($all | Where-Object { $_ -match ' steam-timeout ' }).Count
Check 's3.2' ($win -and $launch -match 'steamStartedIt=yes' -and $ons -eq 1 -and $off -and -not (Fake-On $d)) 'the game arrives: Steam''s wait ends, nothing switches twice, and HDR goes back after the game closes' "$win; $launch; switched on $ons time(s); $off"

# --- B2. Paused: Play switches nothing ------------------------------------------------------------------------------
[void](Set-Running $rustKey 730 0); Start-Sleep -Milliseconds 500
Post-Tray $p 0x0312 1; [void](Wait-Lines (Log-Of $d) ' pause ' 1 3)
$n = @(Read-Log (Log-Of $d)).Count
[void](Set-Running $rustKey 730 1)
[void](Wait-Lines (Log-Of $d) ' steam-prelaunch ' 2 3); Start-Sleep -Milliseconds 400
$paused = Since (Log-Of $d) $n
Check 's3.6' (($paused -match ' hdr-on .*-> skipped \(paused\)') -and -not (Fake-On $d)) 'paused: Play switches nothing' "$($paused -match ' hdr-on | steam-prelaunch ' | ForEach-Object { $_.Substring(24) })"
Post-Tray $p 0x0312 1; [void](Wait-Lines (Log-Of $d) ' resume ' 1 3); Start-Sleep -Milliseconds 400

# --- B3. Exit inside Steam's minute puts HDR back --------------------------------------------------------------------
[void](Set-Running $rustKey 730 0); Start-Sleep -Milliseconds 400
$n = @(Read-Log (Log-Of $d)).Count
[void](Set-Running $rustKey 730 1)
$on = Wait-Lines (Log-Of $d) ' hdr-on .*-> on' 2 3
$wasOn = Fake-On $d
$closed = Close-Rust $p 4000
$exit = Read-Log (Log-Of $d) | Where-Object { $_ -match ' exit ' } | Select-Object -Last 1
Check 's3.9a' ($wasOn -and $closed -and $p.ExitCode -eq 0 -and $exit -match 'hdrOwned=1 running=0' -and -not (Fake-On $d) -and -not (Test-Path (Join-Path $d 'hdr.state'))) 'Exit after Play alone: HDR back, hdr.state gone, the watcher does not hold the exit up' "on before: $wasOn; closed: $closed; $exit; display: $((Get-Content (Join-Path $d 'displays.fake')) -join ' ')"
Copy-Item (Log-Of $d) (Join-Path $Out 's03b.rust.display.log')

# --- C. The app dying inside Steam's minute --------------------------------------------------------------------------
New-Steam $rustKey
$d = New-Run 'steam-c' $true
$p = Start-App $RustExe $d; Started (Log-Of $d); Start-Sleep -Milliseconds 1200
[void](Set-Running $rustKey 730 1)
[void](Wait-Lines (Log-Of $d) ' hdr-on .*-> on' 1 3)
$wasOn = Fake-On $d
Post-Tray $p ([E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestPanic')) 1
$gone = $p.WaitForExit(6000)
Check 's3.9b' ($wasOn -and $gone -and $p.ExitCode -ne 0 -and -not (Fake-On $d)) 'an error that ends the app after Play alone still puts HDR back first' "on before: $wasOn; exited: $gone, code: $(if ($gone) { $p.ExitCode }); display: $((Get-Content (Join-Path $d 'displays.fake')) -join ' ')"
Copy-Item (Log-Of $d) (Join-Path $Out 's03c.rust.display.log')

# --- D. No Steam: quiet, then Steam is installed ---------------------------------------------------------------------
Remove-Item $rustKey -Recurse -Force -ErrorAction SilentlyContinue
$d = New-Run 'steam-d' $true
$p = Start-App $RustExe $d; Started (Log-Of $d); Start-Sleep -Seconds 3
$cpu0 = $p.TotalProcessorTime; $n = @(Read-Log (Log-Of $d)).Count
Start-Sleep -Seconds 20; $p.Refresh()
$cpu = ($p.TotalProcessorTime - $cpu0).TotalMilliseconds; $pct = [math]::Round($cpu / 200, 2)
$n2 = @(Read-Log (Log-Of $d)).Count
Check 's3.7a' (-not $p.HasExited -and $n2 -eq $n -and $pct -lt 1 -and -not (Test-Path (Join-Path $d 'error.log'))) 'without Steam: no error, nothing logged, the watcher asleep' "lines in 20 s: $($n2 - $n); CPU in 20 s: $cpu ms ($pct % of a core); threads: $($p.Threads.Count); error.log: $(Test-Path (Join-Path $d 'error.log'))"
New-Steam $rustKey
Start-Sleep -Seconds 62
$t0 = Set-Running $rustKey 730 1
$run = Wait-Lines (Log-Of $d) ' steam-running ' 1 4 | Select-Object -First 1
Check 's3.7b' ([bool]$run -and (Fake-On $d)) 'Steam installed while the app runs is followed within a minute' "$run"
# With Steam's key watched, the idle cost is the same: asleep until Windows says the key changed.
[void](Set-Running $rustKey 730 0)
[void](Wait-Lines (Log-Of $d) ' hdr-off .*-> off' 1 66)
Start-Sleep -Seconds 2; $p.Refresh()
$cpu0 = $p.TotalProcessorTime; $n = @(Read-Log (Log-Of $d)).Count
Start-Sleep -Seconds 20; $p.Refresh()
$cpu = ($p.TotalProcessorTime - $cpu0).TotalMilliseconds; $pct = [math]::Round($cpu / 200, 2)
Check 's3.8' (@(Read-Log (Log-Of $d)).Count -eq $n -and $pct -lt 1) 'idle with Steam''s key watched: nothing logged, under 1 % of a core' "CPU in 20 s: $cpu ms ($pct % of a core); threads: $($p.Threads.Count); handles: $($p.HandleCount)"
[void](Close-Rust $p 3000)
Copy-Item (Log-Of $d) (Join-Path $Out 's03d.rust.display.log')
Remove-Item $rustKey -Recurse -Force -ErrorAction SilentlyContinue
Stop-Games
