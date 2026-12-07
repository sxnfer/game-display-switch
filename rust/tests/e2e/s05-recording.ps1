# Slice 5, the recording hold. A stand-in recorder (a copy of the stand-in game named obs64.exe) plays OBS. Part A
# runs both builds through the same recorder and game on this machine and compares what they write; part B gives the
# Rust build a made-up HDR display so the hold itself can be seen.
$game = Get-DummyGame
$obs = Join-Path $Out 'obs64.exe'; Copy-Item $game $obs -Force
$own = Join-Path $Out 'dsrec.exe'; Copy-Item $game $own -Force
$list = @('# test', 'dsbench-game.exe  # Bench game')
$fake = '\\.\DISPLAY1|\\?\DISPLAY#FAKE#1|Fake HDR|hdr primary'
$rustKey = 'HKCU:\Software\HDR Switch Test'; $csKey = 'HKCU:\Software\HDR Switch'
function Set-Setting([string]$key, [int]$v) { if (-not (Test-Path $key)) { New-Item $key -Force | Out-Null }; Set-ItemProperty $key -Name SdrWhileRecording -Value $v -Type DWord }
function Start-Rec([string]$exe, [int]$seconds) { $r = Start-Process $exe -ArgumentList $seconds -PassThru; $null = $r.Handle; $r }
function Stop-Recs { Get-Process obs64, dsrec -ErrorAction SilentlyContinue | ForEach-Object { try { $_.Kill(); [void]$_.WaitForExit(3000) } catch {} } }
function New-Run([string]$name, [bool]$withFake) {
    $d = New-DataDir $name
    [IO.File]::WriteAllLines((Join-Path $d 'games.txt'), $list)
    if ($withFake) { [IO.File]::WriteAllText((Join-Path $d 'displays.fake'), $fake + "`r`n") }
    $d
}
function Log-Of($d) { Join-Path $d 'display.log' }
function Fake-On($d) { (Get-Content (Join-Path $d 'displays.fake') -Raw) -match '\bon\b' }
function Since($log, [int]$n) { $l = @(Read-Log $log); if ($l.Count -gt $n) { $l[$n..($l.Count - 1)] } else { @() } }
function Short($lines) { (@($lines) | ForEach-Object { if ($_.Length -gt 24) { $_.Substring(24) } else { $_ } }) -join ' | ' }
# The same for either build: a recorder runs, a game starts and closes under it, the recorder closes.
function Play-Through([string]$log) {
    Start-Sleep -Milliseconds 1500
    $r = Start-Rec $obs 60; Start-Sleep -Milliseconds 1500
    $g = Start-Game 4; [void]$g.WaitForExit(8000); Start-Sleep -Seconds 5
    $r.Kill(); Start-Sleep -Seconds 2
    # The game outlives the recorder by two seconds: at three it closed in the same instant the recorder was stopped,
    # and which of the two a build noticed first was chance.
    $g = Start-Game 5; Start-Sleep -Milliseconds 1500; $r = Start-Rec $obs 60; Start-Sleep -Milliseconds 1500; $r.Kill(); [void]$g.WaitForExit(8000); Start-Sleep -Seconds 5
    Read-Log $log
}
try {
    Stop-Recs; Stop-Games
    # --- A. The same recorder and game in both builds ----------------------------------------------------------------
    Set-Setting $rustKey 1; Set-Setting $csKey 1
    $d = New-Run 'rec-a' $false
    $p = Start-App $RustExe $d; [void](Wait-Lines (Log-Of $d) ' start version=' 1 15)
    $rust = @(Play-Through (Log-Of $d)); [void](Close-Rust $p 3000)
    $csLog = Join-Path $CsData 'display.log'
    Remove-Item $csLog, (Join-Path $CsData 'recorders.txt') -ErrorAction SilentlyContinue
    [IO.File]::WriteAllLines((Join-Path $CsData 'games.txt'), $list)
    $cs = Start-App $CsExe $null; [void](Wait-Lines $csLog ' start version=' 1 15)
    $csLines = @(Play-Through $csLog); Stop-Hard $cs
    $rust | Set-Content (Join-Path $Out 's05a.rust.display.log'); $csLines | Set-Content (Join-Path $Out 's05a.cs.display.log')
    $later = @()
    $from = { param($l) $i = 0; for (; $i -lt $l.Count; $i++) { if ($l[$i] -match ' recorder ') { break } }; if ($i -lt $l.Count) { $l[$i..($l.Count - 1)] } else { @() } }
    $sr = @(Get-Shape (& $from $rust) $later); $sc = @(Get-Shape (& $from $csLines) $later)
    $names = { param($s) ($s | ForEach-Object { ($_ -split ' ')[0] }) -join ' ' }
    Check 's5.A1' ((& $names $sr) -eq (& $names $sc) -and @($sr | Where-Object { $_ -match '^recorder ' }).Count -ge 4) 'both builds write the same lines in the same order for a recorder, a game under it, and a recorder that comes and goes mid-game' "Rust: $(& $names $sr) || C#: $(& $names $sc)"
    $diff = @(); for ($i = 0; $i -lt [math]::Min($sr.Count, $sc.Count); $i++) { if ($sr[$i] -ne $sc[$i]) { $diff += "Rust: $($sr[$i])  ||  C#: $($sc[$i])" } }
    Check 's5.A2' ($diff.Count -eq 0 -and $sr.Count -eq $sc.Count) 'each of those lines has the same keys and the same outcome in both builds' "$($sr.Count) lines; $($diff -join ' ## ')"
    $pick = { param($l) @($l | Where-Object { $_ -match ' recorder | hdr-on ' } | ForEach-Object { $_.Substring(24) }) }
    $vr = @(& $pick $rust); $vc = @(& $pick $csLines)
    Check 's5.A3' (($vr -join "`n") -eq ($vc -join "`n") -and $vr.Count -ge 5) 'the recorder and hdr-on lines are the same text in both builds' "Rust: $($vr -join ' ## ') |||| C#: $($vc -join ' ## ')"
    $rf = Join-Path $d 'recorders.txt'; $cf = Join-Path $CsData 'recorders.txt'
    $same = (Test-Path $rf) -and (Test-Path $cf) -and ((Get-FileHash $rf).Hash -eq (Get-FileHash $cf).Hash)
    Check 's5.5a' $same 'the recorders.txt a first start writes is byte for byte the C# one' "Rust: $(if (Test-Path $rf) { (Get-Item $rf).Length }) bytes; C#: $(if (Test-Path $cf) { (Get-Item $cf).Length }) bytes"

    # --- B. With a made-up HDR display -------------------------------------------------------------------------------------
    $d = New-Run 'rec-b' $true; $log = Log-Of $d
    $p = Start-App $RustExe $d; [void](Wait-Lines $log ' start version=' 1 15); Start-Sleep -Milliseconds 1000
    # 1. A recorder runs first: the game gets no HDR.
    $r = Start-Rec $obs 120; [void](Wait-Lines $log ' recorder exe=obs64' 1 3)
    $g = Start-Game 60; [void](Wait-Lines $log ' tracked ' 1 4); Start-Sleep -Milliseconds 400
    $held = @(Read-Log $log | Where-Object { $_ -match ' hdr-on .*skipped \(held by recorder obs64\)' })
    Post-Tray $p ([E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestCommand')) 0; Start-Sleep -Milliseconds 500
    $snap = Get-Content (Join-Path $d 'snapshot.txt') -Raw
    Check 's5.1' ($held.Count -eq 1 -and -not (Fake-On $d)) 'a recorder runs: the game that starts gets no HDR' "$(Short $held); display: $((Get-Content (Join-Path $d 'displays.fake')) -join ' ')"
    Check 's5.7' ($snap -match 'recorder: Some\(\s*"OBS Studio",?\s*\)') 'the flyout is given the recorder by its shown name' (($snap -split "`r?`n" | Where-Object { $_ -match 'recorder|"OBS' } | ForEach-Object { $_.Trim() }) -join ' ')
    # 3. The recorder closes while the game runs: HDR comes on.
    $n = @(Read-Log $log).Count; $r.Kill()
    $on = Wait-Lines $log ' hdr-on .*-> on' 1 3 | Select-Object -Last 1; Start-Sleep -Milliseconds 300
    Check 's5.3' ($on -and (Fake-On $d)) 'the recorder closes while the game runs: HDR comes on' (Short (Since $log $n))
    # 2. The recorder starts mid-game: HDR goes back at once.
    $n = @(Read-Log $log).Count; $r = Start-Rec $obs 120; $t0 = $r.StartTime
    $off = Wait-Lines $log ' hdr-off .*-> off' 1 3 | Select-Object -Last 1; Start-Sleep -Milliseconds 300
    $ms = if ($off) { [int]((Get-Time $off) - $t0).TotalMilliseconds } else { -1 }
    $new = Since $log $n
    Check 's5.2' ($off -and $ms -le 1300 -and -not (Fake-On $d) -and -not ($new -match ' grace-start ')) 'a recorder starts mid-game: HDR goes back within one look (1 s with a game running), with no wait' "$ms ms after the recorder started; $(Short $new)"
    # 4. The setting, flipped while both run.
    $cmd = [E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestCommand')
    $n = @(Read-Log $log).Count; Post-Tray $p $cmd 4 0; Start-Sleep -Milliseconds 800; $a = Since $log $n
    $v0 = (Get-ItemProperty $rustKey).SdrWhileRecording; $on0 = Fake-On $d
    $n = @(Read-Log $log).Count; Post-Tray $p $cmd 4 1; Start-Sleep -Milliseconds 800; $b = Since $log $n
    $v1 = (Get-ItemProperty $rustKey).SdrWhileRecording; $on1 = Fake-On $d
    Check 's5.4' ($v0 -eq 0 -and $on0 -and $v1 -eq 1 -and -not $on1) 'the setting flipped while a game and a recorder run acts at once in both directions, and is stored' "off: stored $v0, HDR on $on0, $(Short $a) ## on: stored $v1, HDR on $on1, $(Short $b)"
    $r.Kill(); [void](Wait-Lines $log ' hdr-on .*-> on' 3 3)
    # 5. A recorder of the user's own, added to recorders.txt while running.
    $n = @(Read-Log $log).Count
    [IO.File]::AppendAllText((Join-Path $d 'recorders.txt'), "dsrec.exe  # My Recorder`r`n"); Start-Sleep -Milliseconds 900
    $r2 = Start-Rec $own 120
    $line = Wait-Lines $log ' recorder exe=dsrec' 1 3 | Select-Object -Last 1; Start-Sleep -Milliseconds 500
    Post-Tray $p $cmd 0; Start-Sleep -Milliseconds 500; $snap = Get-Content (Join-Path $d 'snapshot.txt') -Raw
    Check 's5.5b' ($line -and -not (Fake-On $d) -and $snap -match '"My Recorder"') 'an exe added to recorders.txt while the app runs is a recorder from then on, shown by the name given' "$(Short (Since $log $n))"
    # 8. Exit under a hold: nothing of ours is left on.
    $closed = Close-Rust $p 4000
    Check 's5.8' ($closed -and $p.ExitCode -eq 0 -and -not (Fake-On $d) -and -not (Test-Path (Join-Path $d 'hdr.state')) -and -not (Test-Path (Join-Path $d 'error.log'))) 'Exit under a hold: clean, HDR off, no state file, no errors' "closed: $closed; $(Short (Read-Log $log | Where-Object { $_ -match ' exit | settle ' } | Select-Object -Last 2))"
    Copy-Item $log (Join-Path $Out 's05b.rust.display.log')
    Stop-Recs; Stop-Games

    # --- C. Setting off: a recorder changes nothing; idle with the setting on costs nothing more -------------------------------
    Set-Setting $rustKey 0
    $d = New-Run 'rec-c' $true; $log = Log-Of $d
    $p = Start-App $RustExe $d; [void](Wait-Lines $log ' start version=' 1 15); Start-Sleep -Milliseconds 800
    $r = Start-Rec $obs 30; Start-Sleep -Milliseconds 800; $g = Start-Game 3
    $on = Wait-Lines $log ' hdr-on .*-> on' 1 3 | Select-Object -First 1; Start-Sleep -Milliseconds 300
    $recLines = @(Read-Log $log | Where-Object { $_ -match ' recorder ' }).Count
    Check 's5.4b' ($on -and (Fake-On $d) -and $recLines -eq 0) 'with the setting off a recorder changes nothing' "$(Short $on); recorder lines: $recLines"
    [void](Close-Rust $p 4000); Stop-Recs; Stop-Games
    Set-Setting $rustKey 1
    $d = New-Run 'rec-idle' $false; $log = Log-Of $d
    $p = Start-App $RustExe $d; [void](Wait-Lines $log ' start version=' 1 15); Start-Sleep -Seconds 3
    $n = @(Read-Log $log).Count; $cpu0 = $p.TotalProcessorTime; Start-Sleep -Seconds 20; $p.Refresh()
    $cpu = ($p.TotalProcessorTime - $cpu0).TotalMilliseconds
    Check 's5.9' (@(Read-Log $log).Count -eq $n -and $cpu -lt 200) 'idle with the setting on: nothing logged, under 1 % of a core' "CPU in 20 s: $cpu ms; threads: $($p.Threads.Count)"
    [void](Close-Rust $p 3000)
} finally {
    Stop-AllCopies; Stop-Recs; Stop-Games
    Set-Setting $rustKey 0; Set-Setting $csKey 0
}
