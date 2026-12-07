# Slice 6, the competitive resolution. Part A gives both builds the same profile for the stand-in game at a mode this
# machine's display really offers, so each really switches the desktop and puts it back, and compares what they
# write. Part B gives the Rust build a made-up display with modes (displays.fake's fifth field), so the stretch, the
# fallbacks, keeping the mode, a change by the user, a killed run, pause and Exit can each be played.
Add-Type -Namespace E2E -Name Modes -MemberDefinition @'
[StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] public struct DEVMODE {
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName; public short dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra; public int dmFields;
    public int dmPositionX, dmPositionY, dmDisplayOrientation, dmDisplayFixedOutput; public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName; public short dmLogPixels; public int dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency;
    public int dmICMMethod, dmICMIntent, dmMediaType, dmDitherType, dmReserved1, dmReserved2, dmPanningWidth, dmPanningHeight; }
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern bool EnumDisplaySettingsW(string device, int n, ref DEVMODE dm);
public static string At(int n) { var d = new DEVMODE(); d.dmSize = (short)Marshal.SizeOf(typeof(DEVMODE)); return EnumDisplaySettingsW(null, n, ref d) ? d.dmPelsWidth + "x" + d.dmPelsHeight + "@" + d.dmDisplayFrequency + "/" + d.dmBitsPerPel : null; }
'@
function Now-Mode { ([E2E.Modes]::At(-1) -split '/')[0] }
function All-Modes { $l = @(); for ($i = 0; $i -lt 2000; $i++) { $m = [E2E.Modes]::At($i); if (-not $m) { break }; if ($m -match '/32$') { $l += ($m -split '/')[0] } }; @($l | Select-Object -Unique) }
function Log-Of($d) { Join-Path $d 'display.log' }
function Since($log, [int]$n) { $l = @(Read-Log $log); if ($l.Count -gt $n) { $l[$n..($l.Count - 1)] } else { @() } }
function Short($lines) { (@($lines) | ForEach-Object { if ($_.Length -gt 24) { $_.Substring(24) } else { $_ } }) -join ' | ' }
function Named($lines, [string]$name) { @(@($lines) | Where-Object { $_ -match "^\S+ \S+ $name( |$)" }) }
$list = @('# test', 'dsbench-game.exe  # Bench game')
$panelA = '\\.\DISPLAY1|\\?\DISPLAY#LG#1|LG 27GR95QE|hdr primary|modes=2560x1440@240,2560x1440@144,2368x1332@240,2368x1332@144,1920x1080@240,1920x1080@144,1776x1332@240,1776x1332@144 panel=2560x1440 inches=27'
function New-Fake([string]$name, [string]$prof, [string]$extra = '') {
    $d = New-DataDir $name
    [IO.File]::WriteAllLines((Join-Path $d 'games.txt'), $list)
    [IO.File]::WriteAllLines((Join-Path $d 'resolutions.txt'), @($prof))
    [IO.File]::WriteAllText((Join-Path $d 'displays.fake'), "$panelA$(if ($extra) { " $extra" })`r`n")
    $d
}
function Fake-Line($d) { try { (Get-Content (Join-Path $d 'displays.fake') -Raw).Trim() } catch { '' } }
function Fake-Has($d, [string]$word) { (Fake-Line $d) -match "(^|[ |])$([regex]::Escape($word))( |$)" }
# Waits until the made-up display's line has (or no longer has) a word.
function Wait-Fake($d, [string]$word, [bool]$there = $true, [double]$seconds = 6) { $until = (Get-Date).AddSeconds($seconds); do { if ((Fake-Has $d $word) -eq $there) { return $true }; Start-Sleep -Milliseconds 50 } while ((Get-Date) -lt $until); $false }
function Edit-Fake($d, [scriptblock]$change) { $f = Join-Path $d 'displays.fake'; $t = Get-Content $f -Raw; [IO.File]::WriteAllText($f, (& $change $t)) }
function Start-Fake($d) { $p = Start-App $RustExe $d; [void](Wait-Lines (Log-Of $d) ' start version=' 1 15); Start-Sleep -Milliseconds 600; $p }
$errs = { param($d) $e = Join-Path $d 'error.log'; if (Test-Path $e) { (Get-Content $e | Select-Object -First 3) -join ' / ' } else { '' } }

Stop-Games
# --- A. Both builds, this machine's real display --------------------------------------------------------------------
$home0 = Now-Mode; $modes = All-Modes
$w0, $rest = $home0 -split 'x'; $h0, $hz0 = $rest -split '@'
$pick = $modes | Where-Object { $_ -match '^(\d+)x(\d+)@(\d+)$' -and [int]$Matches[1] -lt [int]$w0 -and [int]$Matches[2] -lt [int]$h0 -and $Matches[3] -eq $hz0 -and [int]$Matches[1] -ge 800 } | Sort-Object { [int]($_ -split 'x')[0] } -Descending | Select-Object -First 1
Write-Host "         this machine: desktop $home0; offers $($modes.Count) modes: $(($modes | Select-Object -First 30) -join ' ')"
if (-not $pick) { Write-Host "         NOT RUN: part A needs a smaller mode at the same refresh rate than $home0, and this display offers none" }
else {
    $prof = "dsbench-game.exe $pick"
    $play = { param($log) Start-Sleep -Milliseconds 1500; $g = Start-Game 5; Start-Sleep -Milliseconds 2500; $mid = Now-Mode; [void]$g.WaitForExit(8000); Start-Sleep -Seconds 6; [pscustomobject]@{ Mid = $mid; End = Now-Mode; Lines = @(Read-Log $log) } }
    $d = New-DataDir 'res-a'; [IO.File]::WriteAllLines((Join-Path $d 'games.txt'), $list); [IO.File]::WriteAllLines((Join-Path $d 'resolutions.txt'), @($prof))
    $p = Start-App $RustExe $d; [void](Wait-Lines (Log-Of $d) ' start version=' 1 15); $r = & $play (Log-Of $d); [void](Close-Rust $p 3000); Stop-Hard $p
    $csLog = Join-Path $CsData 'display.log'; $csRes = Join-Path $CsData 'resolutions.txt'
    New-Item -ItemType Directory -Force $CsData | Out-Null
    Remove-Item $csLog, (Join-Path $CsData 'resolution.state') -ErrorAction SilentlyContinue
    [IO.File]::WriteAllLines((Join-Path $CsData 'games.txt'), $list); [IO.File]::WriteAllLines($csRes, @($prof))
    try { $cs = Start-App $CsExe $null; [void](Wait-Lines $csLog ' start version=' 1 15); $c = & $play $csLog; Stop-Hard $cs } finally { Remove-Item $csRes -ErrorAction SilentlyContinue }
    $r.Lines | Set-Content (Join-Path $Out 's06a.rust.display.log'); $c.Lines | Set-Content (Join-Path $Out 's06a.cs.display.log')
    Check 's6.A0' ($r.Mid -eq $c.Mid -and $r.End -eq $home0 -and $c.End -eq $home0) "with the profile '$prof', both builds leave the desktop in the same mode mid-game and put $home0 back after it" "mid-game: Rust $($r.Mid), C# $($c.Mid); afterwards: Rust $($r.End), C# $($c.End)"
    $from = { param($l) $i = 0; for (; $i -lt $l.Count; $i++) { if ($l[$i] -match ' scan-detected ') { break } }; if ($i -lt $l.Count) { $l[$i..($l.Count - 1)] } else { @() } }
    $sr = @(Get-Shape (& $from $r.Lines)); $sc = @(Get-Shape (& $from $c.Lines)); $names = { param($s) ($s | ForEach-Object { ($_ -split ' ')[0] }) -join ' ' }
    Check 's6.A1' ((& $names $sr) -eq (& $names $sc) -and ($sr -match '^apply ')) 'both builds write the same lines in the same order for a profiled game that starts and closes' "Rust: $(& $names $sr) || C#: $(& $names $sc)"
    $diff = @(); for ($i = 0; $i -lt [math]::Min($sr.Count, $sc.Count); $i++) { if ($sr[$i] -ne $sc[$i]) { $diff += "Rust: $($sr[$i])  ||  C#: $($sc[$i])" } }
    Check 's6.A2' ($diff.Count -eq 0 -and $sr.Count -eq $sc.Count) 'each of those lines has the same keys and the same outcome in both builds' "$($sr.Count) lines; $($diff -join ' ## ')"
    $text = { param($l) @($l | Where-Object { $_ -match '^\S+ \S+ (apply|picture|revert|startup-revert|scaling-take|scaling-restore|settle|mode-check|reapply|keep-mode) ' } | ForEach-Object { $_.Substring(24) }) }
    $tr = @(& $text $r.Lines); $tc = @(& $text $c.Lines); $td = @(); for ($i = 0; $i -lt [math]::Min($tr.Count, $tc.Count); $i++) { if ($tr[$i] -ne $tc[$i]) { $td += "Rust: $($tr[$i])  ||  C#: $($tc[$i])" } }
    Check 's6.A3' ($td.Count -eq 0 -and $tr.Count -eq $tc.Count -and $tr.Count -ge 3) 'the resolution lines (apply, picture, revert, scaling) are the same text in both builds' "$($tr.Count) lines; $(if ($td.Count) { $td -join ' ## ' } else { $tr -join ' ## ' })"
    $startup = { param($l) @($l | Where-Object { $_ -match '^\S+ \S+ (startup-revert|revert|recover-mode) ' } | Select-Object -First 2 | ForEach-Object { $_.Substring(24) }) -join ' ## ' }
    Check 's6.A4' ((& $startup $r.Lines) -eq (& $startup $c.Lines) -and (& $startup $r.Lines)) 'at start-up both write the same "putting back what a previous run left" lines' "Rust: $(& $startup $r.Lines) |||| C#: $(& $startup $c.Lines)"
}

# --- B. A made-up 2560x1440@240 display with modes -----------------------------------------------------------------------
# B1. Centred 1:1, and back after the wait.
$d = New-Fake 'res-b1' 'dsbench-game.exe 2368x1332@240'; $log = Log-Of $d; $p = Start-Fake $d; $state = Join-Path $d 'resolution.state'
$n = @(Read-Log $log).Count; $sw = [Diagnostics.Stopwatch]::StartNew(); $g = Start-Game 4
$set = Wait-Fake $d 'current=2368x1332@240'; $ms = $sw.ElapsedMilliseconds; Start-Sleep -Milliseconds 400
$stateText = if (Test-Path $state) { [IO.File]::ReadAllText($state).Trim() } else { '' }; $l = Since $log $n
$apply = Named $l 'apply' | Select-Object -First 1
Check 's6.2a' ($set -and $apply -match '-> applied \(1:1, centred\)$' -and $stateText -eq '\\.\DISPLAY1|2368|1332|240|-1|0|0|\\?\DISPLAY#LG#1|2560|1440|240') 'the game starts: the desktop goes to its area, centred 1:1, and resolution.state remembers what to put back' "set $ms ms after the game started; $(Short $apply); resolution.state: $stateText"
Write-Host "         $(Short (Named $l 'picture')) | $(Short (Named $l 'tracked'))"
[void]$g.WaitForExit(8000); $sw.Restart(); $back = Wait-Fake $d 'current=2368x1332@240' $false 8; $wait = [math]::Round($sw.Elapsed.TotalSeconds, 2); Start-Sleep -Milliseconds 400; $l = Since $log $n
$rev = Named $l 'revert' | Select-Object -Last 1
Check 's6.5a' ($back -and (Fake-Has $d 'current=2560x1440@240') -and $rev -match '-> put back to the saved mode$' -and -not (Test-Path $state) -and [math]::Abs($wait - 3) -le 0.6) 'the game closes: 3 s later the desktop is back at 2560x1440@240 and resolution.state is gone' "wait: $wait s; $(Short $rev); resolution.state there: $(Test-Path $state)"
# B6. The mode is kept: something sets the desktop back mid-game, the app sets its mode again.
$n = @(Read-Log $log).Count; $g = Start-Game 8; [void](Wait-Fake $d 'current=2368x1332@240'); Start-Sleep -Milliseconds 1200
Edit-Fake $d { param($t) $t -replace 'current=\S+', 'current=2560x1440@240' }; $again = Wait-Fake $d 'current=2368x1332@240' $true 5; Start-Sleep -Milliseconds 300; $l = Since $log $n
Check 's6.6' ($again -and (Named $l 'reapply') -match '-> re-applied') 'mid-game the desktop is reset to 2560x1440: the app sets the game''s mode again' (Short (@(Named $l 'mode-check') + @(Named $l 'reapply')))
# B9a. Pause puts it back at once; resume sets it again.
$n = @(Read-Log $log).Count; Post-Tray $p 0x0312 1; $backP = Wait-Fake $d 'current=2560x1440@240' $true 2; Post-Tray $p 0x0312 1; $againP = Wait-Fake $d 'current=2368x1332@240' $true 3; $l = Since $log $n
Check 's6.9a' ($backP -and $againP) 'pause mid-game puts the desktop back at once, resume sets the game''s mode again' (Short (@(Named $l 'pause') + @(Named $l 'revert') + @(Named $l 'resume') + @(Named $l 'apply')))
# B9b. Exit mid-game.
$n = @(Read-Log $log).Count; [void](Close-Rust $p 4000); $l = Since $log $n
Check 's6.9b' ((Fake-Has $d 'current=2560x1440@240') -and -not (Test-Path $state) -and -not (& $errs $d)) 'Exit mid-game puts the desktop back and removes resolution.state' "$(Short (@(Named $l 'exit') + @(Named $l 'revert'))); error.log: $(& $errs $d)"
Stop-Games

# B3. A stretch: shown at once, hidden by the driver, refused by Windows.
$d = New-Fake 'res-b3' 'dsbench-game.exe 2368x1332@240 stretch 1776x1332'; $log = Log-Of $d; $p = Start-Fake $d
$g = Start-Game 3; $set = Wait-Fake $d 'current=1776x1332@240'; Start-Sleep -Milliseconds 400; $line = Fake-Line $d; $l = Read-Log $log
Check 's6.3a' ($set -and (Fake-Has $d 'area=2368x1332') -and (Named $l 'apply') -match '-> applied \(stretched over the area\)$') 'a stretch: the desktop goes to 1776x1332, stretched over the 2368x1332 area' "$(Short (@(Named $l 'apply') + @(Named $l 'picture'))); display: $($line.Substring($line.LastIndexOf('|') + 1))"
[void]$g.WaitForExit(6000); $back = Wait-Fake $d 'current=2560x1440@240' $true 8; Start-Sleep -Milliseconds 300
Check 's6.3b' ($back -and -not ((Fake-Line $d) -match 'area=')) 'after the game the stretch is gone and the desktop is back' (Short (Named (Read-Log $log) 'revert' | Select-Object -Last 1))
[void](Close-Rust $p 3000); Stop-Hard $p
$d = New-Fake 'res-b3h' 'dsbench-game.exe 2368x1332@240 stretch 1776x1332' 'hide-stretch'; $log = Log-Of $d; $p = Start-Fake $d
$g = Start-Game 4; $set = Wait-Fake $d 'current=2368x1332@240' $true 5; Start-Sleep -Milliseconds 400; $l = Read-Log $log
Check 's6.3c' ($set -and (Named $l 'stretch-verify').Count -ge 2 -and (Named $l 'fallback') -match 'the plain area is set' -and (Named $l 'hint')) 'a stretch the driver does not show: looked at again 500 ms later, set once more, then the plain area with a hint' (Short (@(Named $l 'stretch-verify') + @(Named $l 'fallback') + @(Named $l 'hint')))
[void]$g.WaitForExit(6000); [void](Close-Rust $p 3000); Stop-Hard $p
$d = New-Fake 'res-b3r' 'dsbench-game.exe 2368x1332@240 stretch 1776x1332' 'refuse-stretch'; $log = Log-Of $d; $p = Start-Fake $d
$g = Start-Game 3; $set = Wait-Fake $d 'current=2368x1332@240' $true 5; Start-Sleep -Milliseconds 400; $l = Read-Log $log
Check 's6.3d' ($set -and (Named $l 'apply') -match 'the stretch FAILED' -and (Named $l 'hint')) 'a stretch Windows refuses: the plain area at once, with a hint' (Short (@(Named $l 'apply') + @(Named $l 'fallback') + @(Named $l 'hint')))
[void]$g.WaitForExit(6000); [void](Close-Rust $p 3000); Stop-Hard $p

# B4. What cannot be had: a rate the display does not offer, and a mode Windows refuses.
# (Part A plays a third case on the real display: this runner's driver refuses the temporary mode in both builds.)
$d = New-Fake 'res-b4' 'dsbench-game.exe 2368x1332@165'; $log = Log-Of $d; $p = Start-Fake $d
$g = Start-Game 3; Start-Sleep -Milliseconds 2000; $l = Read-Log $log
Check 's6.4a' (-not ((Fake-Line $d) -match 'current=2368') -and (Named $l 'apply') -match '-> unavailable ' -and (Named $l 'hint') -match '165 Hz') 'a rate the display lacks (165 Hz), named in the profile: no other rate is used, nothing is switched, and the user is told' (Short (@(Named $l 'apply') + @(Named $l 'hint')))
[void]$g.WaitForExit(6000); [void](Close-Rust $p 3000); Stop-Hard $p
$d = New-Fake 'res-b4r' 'dsbench-game.exe 2368x1332@240' 'refuse=2368x1332@240'; $log = Log-Of $d; $p = Start-Fake $d
$g = Start-Game 3; Start-Sleep -Milliseconds 2000; $l = Read-Log $log; $p.Refresh()
Check 's6.4b' (-not $p.HasExited -and (Named $l 'apply') -and -not (& $errs $d)) 'a mode Windows refuses: said in the log and to the user, the game still gets HDR, the app carries on' "$(Short (@(Named $l 'apply') + @(Named $l 'fallback') + @(Named $l 'hint') + @(Named $l 'tracked'))); display now: $((Fake-Line $d) -replace '^.*panel=', 'panel=')"
[void]$g.WaitForExit(6000); [void](Close-Rust $p 3000); Stop-Hard $p

# B5. The user changes the resolution mid-game: it is theirs, nothing is put back.
$d = New-Fake 'res-b5' 'dsbench-game.exe 2368x1332@240'; $log = Log-Of $d; $p = Start-Fake $d
$g = Start-Game 5; [void](Wait-Fake $d 'current=2368x1332@240'); Start-Sleep -Milliseconds 1200
Edit-Fake $d { param($t) ($t -replace 'current=\S+', 'current=1920x1080@240') -replace 'saved=\S+', 'saved=1920x1080@240' }
if (-not (Fake-Has $d 'saved=1920x1080@240')) { Edit-Fake $d { param($t) $t.TrimEnd() + " saved=1920x1080@240`r`n" } }
[void]$g.WaitForExit(8000); Start-Sleep -Seconds 5; $l = Read-Log $log
Check 's6.5b' ((Fake-Has $d 'current=1920x1080@240') -and ($l -match 'left alone|let go|not ours')) 'the user picks another resolution mid-game: the app lets go, and puts nothing back afterwards' "$(Short (@(Named $l 'mode-check') + @(Named $l 'keep-mode') + @(Named $l 'revert' | Select-Object -Last 1))); display now: $((Fake-Line $d) -replace '^.*panel=', 'panel=')"
[void](Close-Rust $p 3000); Stop-Hard $p

# B8. Killed mid-game: the next start puts the mode back.
$d = New-Fake 'res-b8' 'dsbench-game.exe 2368x1332@240'; $log = Log-Of $d; $p = Start-Fake $d; $state = Join-Path $d 'resolution.state'
$g = Start-Game 3; [void](Wait-Fake $d 'current=2368x1332@240'); Start-Sleep -Milliseconds 500; Stop-Hard $p; [void]$g.WaitForExit(6000)
$left = (Fake-Has $d 'current=2368x1332@240') -and (Test-Path $state); $n = @(Read-Log $log).Count
$p = Start-Fake $d; Start-Sleep -Milliseconds 800; $l = Since $log $n
Check 's6.8a' ($left -and (Fake-Has $d 'current=2560x1440@240') -and -not (Test-Path $state) -and (Named $l 'recover-mode') -and (Named $l 'startup-revert')) 'killed mid-game with the mode set: the next start takes it over and puts 2560x1440@240 back' "left set with a state file: $left; $(Short (@(Named $l 'recover-mode') + @(Named $l 'startup-revert') + @(Named $l 'revert')))"
[void](Close-Rust $p 3000); Stop-Hard $p
# A state file that is rubbish never stops the start.
[IO.File]::WriteAllBytes($state, [byte[]](0xFF, 0xFE, 0x7C, 0x7C, 0x00, 0x41)); $n = @(Read-Log $log).Count; $p = Start-Fake $d; Start-Sleep -Milliseconds 600; $l = Since $log $n; $p.Refresh()
Check 's6.8b' (-not $p.HasExited -and -not (& $errs $d) -and (Named $l 'recover-mode')) 'a resolution.state that is rubbish is said and dropped; the app starts' (Short (Named $l 'recover-mode'))
[void](Close-Rust $p 3000); Stop-Hard $p; Stop-Games
