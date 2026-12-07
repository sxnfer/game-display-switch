# Slice 7, NVIDIA scaling and SDR brightness. A CI runner has no NVIDIA card and no HDR display, so part A only
# shows that both builds write the same brightness.txt and, with a game's level in it, the same log (the C# writes
# no line for brightness). Part B gives the Rust build a made-up display with an SDR level and an NVIDIA scaling
# value (D-054) and watches both being set and put back. Uses s06's helpers (Fake-Line, Wait-Fake, Edit-Fake...).
$list = @('# test', 'dsbench-game.exe  # Bench game')
$panelB = '\\.\DISPLAY1|\\?\DISPLAY#LG#1|LG 27GR95QE|hdr primary {0}|modes=2560x1440@240,2560x1440@144,2368x1332@240,2368x1332@144 panel=2560x1440 inches=27'
function New-B([string]$name, [string]$words, [string]$level = '', [string]$prof = '') {
    $d = New-DataDir $name
    [IO.File]::WriteAllLines((Join-Path $d 'games.txt'), $list)
    if ($level) { [IO.File]::WriteAllLines((Join-Path $d 'brightness.txt'), @("dsbench-game.exe $level")) }
    if ($prof) { [IO.File]::WriteAllLines((Join-Path $d 'resolutions.txt'), @($prof)) }
    [IO.File]::WriteAllText((Join-Path $d 'displays.fake'), ($panelB -f $words) + "`r`n")
    $d
}
function Flags($d) { ((Fake-Line $d) -split '\|')[3] }
function State-Of($d, [string]$file) { $f = Join-Path $d $file; if (Test-Path $f) { try { [IO.File]::ReadAllText($f).Trim() } catch { '' } } else { '' } }
function Wait-State($d, [string]$file, [bool]$there, [double]$seconds = 4) { $until = (Get-Date).AddSeconds($seconds); do { if ([bool](State-Of $d $file) -eq $there) { return $true }; Start-Sleep -Milliseconds 50 } while ((Get-Date) -lt $until); $false }
Stop-Games

# --- A. Both builds on this machine ---------------------------------------------------------------------------------------
$d = New-DataDir 'bright-a'; [IO.File]::WriteAllLines((Join-Path $d 'games.txt'), $list)
$p = Start-App $RustExe $d; [void](Wait-Lines (Log-Of $d) ' start version=' 1 15); Start-Sleep -Milliseconds 800
$rf = Join-Path $d 'brightness.txt'; $rustNew = if (Test-Path $rf) { [IO.File]::ReadAllBytes($rf) } else { @() }
[IO.File]::WriteAllLines($rf, @('dsbench-game.exe 40')); Start-Sleep -Milliseconds 1500
$g = Start-Game 3; [void]$g.WaitForExit(6000); Start-Sleep -Seconds 5; $rust = @(Read-Log (Log-Of $d)); [void](Close-Rust $p 3000); Stop-Hard $p
$csLog = Join-Path $CsData 'display.log'; $cf = Join-Path $CsData 'brightness.txt'
New-Item -ItemType Directory -Force $CsData | Out-Null; Remove-Item $csLog, $cf, (Join-Path $CsData 'resolutions.txt') -ErrorAction SilentlyContinue
[IO.File]::WriteAllLines((Join-Path $CsData 'games.txt'), $list)
try {
    $cs = Start-App $CsExe $null; [void](Wait-Lines $csLog ' start version=' 1 15); Start-Sleep -Milliseconds 800
    $csNew = if (Test-Path $cf) { [IO.File]::ReadAllBytes($cf) } else { @() }
    [IO.File]::WriteAllLines($cf, @('dsbench-game.exe 40')); Start-Sleep -Milliseconds 1500
    $g = Start-Game 3; [void]$g.WaitForExit(6000); Start-Sleep -Seconds 5; $csLines = @(Read-Log $csLog); Stop-Hard $cs
} finally { Remove-Item $cf -ErrorAction SilentlyContinue }
$same = $rustNew.Count -gt 0 -and $rustNew.Count -eq $csNew.Count -and -not (Compare-Object $rustNew $csNew -SyncWindow 0)
Check 's7.1a' $same 'the brightness.txt a first start writes is byte for byte the C# one' "Rust: $($rustNew.Count) bytes; C#: $($csNew.Count) bytes"
$from = { param($l) $i = 0; for (; $i -lt $l.Count; $i++) { if ($l[$i] -match ' scan-detected ') { break } }; if ($i -lt $l.Count) { $l[$i..($l.Count - 1)] } else { @() } }
$sr = @(Get-Shape (& $from $rust)); $sc = @(Get-Shape (& $from $csLines)); $diff = @(Compare-Object $sr $sc -SyncWindow 0)
Check 's7.7' ($diff.Count -eq 0 -and $sr.Count -ge 5) 'with a level for the game and no HDR display, both builds write the same lines, keys and outcomes (brightness itself writes none)' "$($sr.Count) lines: $(($sr | ForEach-Object { ($_ -split ' ')[0] }) -join ' ')$(if ($diff.Count) { ' ## differing: ' + (($diff | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" }) -join ' ## ') })"

# --- B. A made-up HDR display with an SDR level of 2000 (160 nits) ------------------------------------------------------------
# B2/B3. The game's level while it runs; the one from before the moment it closes; HDR after the wait.
$d = New-B 'bright-b' 'sdr=2000' '40'; $log = Log-Of $d; $p = Start-Fake $d
$n = @(Read-Log $log).Count; $g = Start-Game 4; $set = Wait-State $d 'brightness.state' $true; Start-Sleep -Milliseconds 300
$mid = Flags $d; $st = State-Of $d 'brightness.state'
Check 's7.2' ($set -and $st -eq '\\?\DISPLAY#LG#1|2000|3000' -and $mid -match '\bsdr=3000\b' -and $mid -match '\bon\b') 'a game with a level of 40 starts with HDR: the SDR level goes from 2000 to 3000 and brightness.state remembers both' "display: $mid; brightness.state: $st; lines: $((Since $log $n | ForEach-Object { ($_ -split ' ')[2] }) -join ' ')"
[void]$g.WaitForExit(8000); $sw = [Diagnostics.Stopwatch]::StartNew(); $gone = Wait-State $d 'brightness.state' $false 3; $ms = $sw.ElapsedMilliseconds; $then = Flags $d
[void](Wait-Fake $d 'on' $false 6); $hdrMs = $sw.ElapsedMilliseconds
Check 's7.3a' ($gone -and $then -match '\bsdr=2000\b' -and $then -match '\bon\b' -and -not ((Flags $d) -match '\bon\b')) 'the game closes: the level is back at 2000 at once, HDR goes off after the wait' "level back $ms ms after the game closed, with HDR still on ($then); HDR off after $hdrMs ms ($(Flags $d))"
# The user moves Windows' slider mid-game: it is theirs.
$g = Start-Game 5; [void](Wait-State $d 'brightness.state' $true); Start-Sleep -Milliseconds 500
Edit-Fake $d { param($t) $t -replace 'sdr=\d+', 'sdr=3500' }; [void]$g.WaitForExit(8000); Start-Sleep -Seconds 5
Check 's7.3b' ((Flags $d) -match '\bsdr=3500\b' -and -not (State-Of $d 'brightness.state')) 'the user moves the slider mid-game (3500): the app lets go, and their level stays after the game' "display: $(Flags $d); brightness.state: '$(State-Of $d 'brightness.state')'"
# A level set from the flyout's command applies at once to a running game and is saved as the C# saves it.
Edit-Fake $d { param($t) $t -replace 'sdr=\d+', 'sdr=2000' }; Remove-Item (Join-Path $d 'brightness.txt') -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 1500
$g = Start-Game 6; Start-Sleep -Milliseconds 1500; $before = Flags $d
Post-Tray $p ([E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestCommand')) 5 60; $ok = Wait-State $d 'brightness.state' $true 3; Start-Sleep -Milliseconds 300
$file = [IO.File]::ReadAllText((Join-Path $d 'brightness.txt'))
Check 's7.8' ($ok -and (Flags $d) -match '\bsdr=4000\b' -and $file -match '(?m)^dsbench-game\.exe +60 +# Bench game\r\n') 'SetBrightness(60) for a running game applies at once (2000 to 4000) and writes the game''s line to brightness.txt' "before: $before; after: $(Flags $d); brightness.txt: $(($file -replace "`r`n", ' / ').Trim())"
# B5. Pause, resume, Exit.
Post-Tray $p 0x0312 1; $back = Wait-State $d 'brightness.state' $false 2; $paused = Flags $d; Post-Tray $p 0x0312 1; $again = Wait-State $d 'brightness.state' $true 3; Start-Sleep -Milliseconds 200; $resumed = Flags $d
Check 's7.5a' ($back -and $paused -match '\bsdr=2000\b' -and $again -and $resumed -match '\bsdr=4000\b') 'pause puts the level back, resume sets it again' "paused: $paused; resumed: $resumed"
[void](Close-Rust $p 4000)
Check 's7.5b' ((Flags $d) -match '\bsdr=2000\b' -and -not ((Flags $d) -match '\bon\b') -and -not (State-Of $d 'brightness.state') -and -not (& $errs $d)) 'Exit mid-game puts the level and HDR back' "display: $(Flags $d); error.log: $(& $errs $d)"
Stop-Games
# B4. Killed mid-game.
$d = New-B 'bright-k' 'sdr=2000' '40'; $log = Log-Of $d; $p = Start-Fake $d
$g = Start-Game 3; [void](Wait-State $d 'brightness.state' $true); Start-Sleep -Milliseconds 300; Stop-Hard $p; [void]$g.WaitForExit(6000)
$left = "$(Flags $d); state: $(State-Of $d 'brightness.state')"; $p = Start-Fake $d; Start-Sleep -Milliseconds 800
Check 's7.4a' ($left -match 'sdr=3000' -and (Flags $d) -match '\bsdr=2000\b' -and -not (State-Of $d 'brightness.state')) 'killed mid-game with the level set: the next start puts 2000 back' "left: $left; after the next start: $(Flags $d)"
[void](Close-Rust $p 3000); Stop-Hard $p
[IO.File]::WriteAllBytes((Join-Path $d 'brightness.state'), [byte[]](0xFF, 0xFE, 0x7C, 0x2D, 0x31, 0x7C)); $p = Start-Fake $d; Start-Sleep -Milliseconds 600; $p.Refresh()
Check 's7.4b' (-not $p.HasExited -and -not (& $errs $d) -and -not (Test-Path (Join-Path $d 'brightness.state'))) 'a brightness.state that is rubbish is dropped; the app starts' "running: $(-not $p.HasExited); file there: $(Test-Path (Join-Path $d 'brightness.state')); error.log: $(& $errs $d)"
[void](Close-Rust $p 3000); Stop-Hard $p

# --- B6. NVIDIA scaling on the made-up display (2 = Full screen, the user's; 3 = No scaling) -------------------------------------
$d = New-B 'nv' 'nvidia=2' '' 'dsbench-game.exe 2368x1332@240'; $log = Log-Of $d; $p = Start-Fake $d
$g = Start-Game 4; [void](Wait-Fake $d 'current=2368x1332@240'); Start-Sleep -Milliseconds 400; $mid = Flags $d; $st = State-Of $d 'resolution.state'; $l = Read-Log $log
Check 's7.6a' ($mid -match '\bnvidia=3\b' -and (Named $l 'scaling-take') -match '-> taken ' -and $st -eq '\\.\DISPLAY1|2368|1332|240|2|0|0|\\?\DISPLAY#LG#1|2560|1440|240') 'a competitive mode takes NVIDIA''s scaling (No scaling) and remembers the user''s' "display: $mid; resolution.state: $st; $(Short (@(Named $l 'scaling-take') + @(Named $l 'picture')))"
[void]$g.WaitForExit(8000); [void](Wait-Fake $d 'current=2560x1440@240' $true 8); Start-Sleep -Milliseconds 400; $l = Read-Log $log
Check 's7.6b' ((Flags $d) -match '\bnvidia=2\b' -and (Named $l 'scaling-restore' | Select-Object -Last 1) -match '-> put back to full-screen\(2\)$') 'after the game the user''s scaling (Full screen) is put back' "display: $(Flags $d); $(Short (Named $l 'scaling-restore' | Select-Object -Last 1))"
# Changed by someone else meanwhile: kept.
$n = @(Read-Log $log).Count; $g = Start-Game 4; [void](Wait-Fake $d 'current=2368x1332@240'); Start-Sleep -Milliseconds 500; Edit-Fake $d { param($t) $t -replace 'nvidia=\d+', 'nvidia=7' }
[void]$g.WaitForExit(8000); [void](Wait-Fake $d 'current=2560x1440@240' $true 8); Start-Sleep -Milliseconds 400; $l = Since $log $n
Check 's7.6c' ((Flags $d) -match '\bnvidia=7\b' -and (Named $l 'scaling-restore') -match '-> left alone ') 'a scaling setting changed elsewhere mid-game is left alone' "display: $(Flags $d); $(Short (Named $l 'scaling-restore' | Select-Object -Last 1))"
[void](Close-Rust $p 3000); Stop-Hard $p
# Refused by the driver.
$d = New-B 'nv-r' 'nvidia=2 refuse-nvidia' '' 'dsbench-game.exe 2368x1332@240'; $log = Log-Of $d; $p = Start-Fake $d
$g = Start-Game 3; [void](Wait-Fake $d 'current=2368x1332@240'); Start-Sleep -Milliseconds 400; $l = Read-Log $log
Check 's7.6d' ((Flags $d) -match '\bnvidia=2\b' -and (Named $l 'scaling-take') -match '-> FAILED ' -and (Fake-Has $d 'current=2368x1332@240')) 'the driver refuses No scaling: said, and the mode is still set' "display: $(Flags $d); $(Short (@(Named $l 'scaling-take') + @(Named $l 'hint')))"
[void]$g.WaitForExit(6000); [void](Close-Rust $p 3000); Stop-Hard $p
# Killed mid-game: the scaling a previous run left is put back at the next start.
$d = New-B 'nv-k' 'nvidia=2' '' 'dsbench-game.exe 2368x1332@240'; $log = Log-Of $d; $p = Start-Fake $d
$g = Start-Game 3; [void](Wait-Fake $d 'current=2368x1332@240'); Start-Sleep -Milliseconds 500; Stop-Hard $p; [void]$g.WaitForExit(6000)
$left = Flags $d; $n = @(Read-Log $log).Count; $p = Start-Fake $d; Start-Sleep -Milliseconds 900; $l = Since $log $n
Check 's7.6e' ($left -match 'nvidia=3' -and (Flags $d) -match '\bnvidia=2\b' -and (Fake-Has $d 'current=2560x1440@240') -and -not (State-Of $d 'resolution.state')) 'killed mid-game: the next start puts both the mode and the user''s scaling back' "left: $left; after the next start: $(Flags $d); $(Short (@(Named $l 'recover-mode') + @(Named $l 'startup-revert') + @(Named $l 'scaling-restore')))"
[void](Close-Rust $p 3000); Stop-Hard $p; Stop-Games
