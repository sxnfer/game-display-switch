# The join: one app. The real engine with a made-up HDR display, the real flyout opened from the tray's window, and
# the updater's real download and signature code against a listener on this machine. Nothing here leaves the PC.
. (Join-Path $PSScriptRoot 'flyout.lib.ps1')
$list = @('# test', 'dsbench-game.exe  # Bench game')
$fake = '\\.\DISPLAY1|\\?\DISPLAY#FAKE#1|Fake HDR|hdr primary'
function Log-Of($d) { Join-Path $d 'display.log' }
function Since($log, [int]$n) { $l = @(Read-Log $log); if ($l.Count -gt $n) { $l[$n..($l.Count - 1)] } else { @() } }
function Short($lines) { (@($lines) | ForEach-Object { if ($_.Length -gt 24) { $_.Substring(24) } else { $_ } }) -join ' | ' }
function Fake-On($d) { (Get-Content (Join-Path $d 'displays.fake') -Raw) -match '\bon\b' }
# The joined app as the flyout helpers' "sample": its flyout writes flyout.trace in a test run.
function Start-Joined([string]$name, [string]$exe = $RustExe) {
    $d = New-DataDir $name
    [IO.File]::WriteAllLines((Join-Path $d 'games.txt'), $list); [IO.File]::WriteAllText((Join-Path $d 'displays.fake'), $fake + "`r`n")
    $p = Start-App $exe $d; [void](Wait-Lines (Log-Of $d) ' start version=' 1 15); Start-Sleep -Milliseconds 600
    $script:Sample = [pscustomobject]@{ P = $p; Dir = $d; Trace = (Join-Path $d 'flyout.trace'); Shown = ''; Ms = 0 }
    $script:Sample
}
$toggle = [E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestToggle'); $cmd = [E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestCommand')
$errs = { param($d) $e = Join-Path $d 'error.log'; if (Test-Path $e) { (Get-Content $e | Select-Object -First 4) -join ' / ' } else { '' } }
function Open-Flyout { $n = (Trace-Lines).Count; Post-Tray $Sample.P $toggle; $until = (Get-Date).AddSeconds(4); do { Start-Sleep -Milliseconds 100; $l = New-Lines $n } while (-not ($l -match '^shown ') -and (Get-Date) -lt $until); Start-Sleep -Milliseconds 500; $l }
Stop-Games; [void][E2E.Rect]::SetCursorPos(200, 200)
$key = 'HKCU:\Software\HDR Switch Test'; if (Test-Path $key) { Remove-ItemProperty $key -Name SdrDelay -ErrorAction SilentlyContinue }

# --- 1. The tray opens the flyout over the real engine --------------------------------------------------------------------
$s = Start-Joined 'join'; $log = Log-Of $s.Dir; $s.P.Refresh(); $threads0 = $s.P.Threads.Count
$g = Start-Game 60; [void](Wait-Lines $log ' hdr-on .*-> on' 1 5); Start-Sleep -Milliseconds 300
$l = Open-Flyout; $w = Flyout-Window; $named = @(Items | Where-Object { $_.Name -match 'Bench game|dsbench' } | ForEach-Object Name)
Check 'j.1a' (($l -match '^shown .* tab=live$') -and $w -and $w.Visible -and $named.Count -ge 1) 'a toggle sent to the tray''s window opens the flyout, on Live, naming the game the engine is tracking' "$($l -join ' | '); items naming the game: $(($named | Select-Object -First 3) -join ' ; ')"
Shot 'joined-live'; Show-Items 'the joined app, a game running'
$n = @(Read-Log $log).Count; $ok = Click (Find-Item '' '^Pause'); Start-Sleep -Milliseconds 400; $after = Since $log $n
$resume = @(Items | Where-Object { $_.Name -match '^Resume|^Paused' }).Count
Check 'j.1b' ($ok -and ($after -match ' pause ') -and -not (Fake-On $s.Dir) -and $resume -ge 1) 'a click on Pause in the flyout pauses the engine: the pause line, HDR back, and the flyout shows it' "$(Short $after); display: $((Get-Content (Join-Path $s.Dir 'displays.fake') -Raw).Trim()); items naming Paused or Resume: $resume"
$n = @(Read-Log $log).Count; $ok = Click (Find-Item '' '^Resume'); Start-Sleep -Milliseconds 400; $after = Since $log $n
Check 'j.1c' ($ok -and ($after -match ' resume ') -and (Fake-On $s.Dir)) 'Resume switches HDR on again for the game that still runs' (Short $after)

# --- 3. What the tabs send is saved where the C# saves it -------------------------------------------------------------------
[void](Click (Find-Item 'tab:settings')); $ok = Click (Find-Item 'delay:10'); Start-Sleep -Milliseconds 300
$delay = (Get-ItemProperty $key -ErrorAction SilentlyContinue).SdrDelay
Check 'j.3a' ($ok -and $delay -eq 10) 'the 10 s choice in Settings is saved in the registry (the test run''s key)' "SdrDelay under HDR Switch Test: $delay"
[void](Click (Find-Item 'delay:3'))
[void](Click (Find-Item 'tab:games')); Show-Items 'the joined app, Games'
# --- 2. Typing reaches the search box under the tray's loop -----------------------------------------------------------------
$rows0 = @(Items | Where-Object { $_.Key -like 'row:*' }).Count; $n = (Trace-Lines).Count
foreach ($ch in 'Z', 'Q') { Post 0x0100 ([int][char]$ch) 0; Start-Sleep -Milliseconds 120; Post 0x0101 ([int][char]$ch) 0xC0000001; Start-Sleep -Milliseconds 250 }
$rows1 = @(Items | Where-Object { $_.Key -like 'row:*' }).Count
Check 'j.2a' ($rows0 -ge 1 -and $rows1 -eq 0) 'key presses on Games reach the search box (the one loop turns them into characters): "zq" leaves no game' "rows before: $rows0, after typing: $rows1; $((New-Lines $n | Where-Object { $_ -notmatch '^layout ' }) -join ' | ')"
$n = (Trace-Lines).Count; Key 0x1B; $a1 = New-Lines $n; $still = (Flyout-Window).Visible
$sw1 = Items | Where-Object { $_.In -and $_.Key -like 'hdr:dsbench*' } | Select-Object -First 1; $ok = Click $sw1; Start-Sleep -Milliseconds 400
$games = [IO.File]::ReadAllText((Join-Path $s.Dir 'games.txt'))
Check 'j.3b' ($ok -and $games -match '(?m)^-dsbench-game\.exe') 'the game''s HDR switch in the library moves it to the never list in games.txt, as the C# writes it' "games.txt: $(($games -replace "`r`n", ' / ').Trim())"
[void](Click (Items | Where-Object { $_.In -and $_.Key -like 'hdr:dsbench*' } | Select-Object -First 1)); Start-Sleep -Milliseconds 300
$n = (Trace-Lines).Count; Key 0x1B; $a2 = New-Lines $n; Start-Sleep -Milliseconds 300; $s.P.Refresh()
Check 'j.2b' ($still -and ($a2 -contains 'hidden') -and -not (Flyout-Window).Visible -and -not $s.P.HasExited) 'Esc first clears the search, then hides the flyout; the app keeps running' "first Esc: $($a1 -join ' | ') ## second: $($a2 -join ' | '); running: $(-not $s.P.HasExited)"

# --- 6. Hidden again: nothing of the flyout's runs ---------------------------------------------------------------------------
Start-Sleep -Seconds 6; $s.P.Refresh(); $cpu0 = $s.P.TotalProcessorTime; $n = (Trace-Lines).Count; Start-Sleep -Seconds 15; $s.P.Refresh()
$cpu = ($s.P.TotalProcessorTime - $cpu0).TotalMilliseconds; $threads1 = $s.P.Threads.Count
Check 'j.6' ($cpu -le 150 -and (New-Lines $n).Count -eq 0 -and (Last-Timer) -ne 'timer on') 'with the flyout hidden and a game running: no flyout timer, nothing traced, under 1 % of a core (the benchmark measures it properly)' "CPU in 15 s: $cpu ms; threads: $threads0 before the flyout was ever opened, $threads1 now; last timer line: $(Last-Timer); private MB: $([math]::Round($s.P.PrivateMemorySize64 / 1MB, 1))"

# --- 7a. A panic in the flyout while a game runs ------------------------------------------------------------------------------
[void](Open-Flyout); Post ([E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestPanic')) 0 0; Start-Sleep -Milliseconds 900; $s.P.Refresh()
$n = @(Read-Log $log).Count; $g.Kill(); $until = (Get-Date).AddSeconds(8); do { Start-Sleep -Milliseconds 200; $after = Since $log $n } while (-not ($after -match ' hdr-off .*-> off') -and (Get-Date) -lt $until)
Check 'j.7a' (-not $s.P.HasExited -and (& $errs $s.Dir) -match 'panic' -and -not (Flyout-Window).Visible -and ($after -match ' game-exit ') -and -not (Fake-On $s.Dir)) 'a panic in the flyout is logged and hides it; the engine carries on and puts HDR back when the game closes' "error.log: $(& $errs $s.Dir); then: $(Short $after)"
# --- 7b. Exit from Settings -----------------------------------------------------------------------------------------------------
$n = @(Read-Log $log).Count; $g = Start-Game 30; $until = (Get-Date).AddSeconds(5); do { Start-Sleep -Milliseconds 100 } while (-not ((Since $log $n) -match ' hdr-on .*-> on') -and (Get-Date) -lt $until)
$l = Open-Flyout; $w = Flyout-Window
Check 'j.7c' (($l -match '^shown ') -and $w -and $w.Visible) 'after that panic the flyout opens again' "$($l -join ' | '); window: $(if ($w) { "visible $($w.Visible)" } else { 'none' })"
$t0 = (Trace-Lines).Count; [void](Click (Find-Item 'tab:settings')); $exitItem = Find-Item 'exit'; if (-not $exitItem) { $exitItem = Find-Item '' '^Exit' }
$n = @(Read-Log $log).Count; $ok = Click $exitItem; $ended = $s.P.WaitForExit(5000); $after = Since $log $n
Check 'j.7b' ($ok -and $ended -and $s.P.ExitCode -eq 0 -and ($after -match ' exit ') -and -not (Fake-On $s.Dir) -and -not (Test-Path (Join-Path $s.Dir 'hdr.state'))) 'Exit in Settings, mid-game: the exit line, HDR back, the process ends with code 0' "the Exit item: $(if ($exitItem) { "$($exitItem.Key) at $($exitItem.X),$($exitItem.Y) in view $($exitItem.In)" } else { 'not found' }); ended: $ended, code: $(if ($ended) { $s.P.ExitCode }); log: $(Short $after); trace: $((New-Lines $t0 | Where-Object { $_ -notmatch '^layout ' }) -join ' | '); error.log: $(& $errs $s.Dir)"
if (-not $exitItem) { Show-Items 'settings, looking for Exit' }
Copy-Item $s.Trace (Join-Path $Out 's20.trace.txt') -ErrorAction SilentlyContinue
Stop-Hard $s.P; Stop-Games

# --- 5. The updater in the joined app, against a listener on this machine ---------------------------------------------------------
# A copy built as version 2.1.0 (a build without a version never updates). The listener serves the real 2.2.0
# release's checksum file and signature (the repository's fixture), so the built-in key accepts the offer; the exe
# it serves is not the real one, so the install must stop at the checksum and change nothing.
Add-Type -TypeDefinition @'
using System; using System.Collections.Concurrent; using System.Collections.Generic; using System.Net; using System.Threading;
namespace E2E { public static class Web {
    public static readonly ConcurrentDictionary<string, byte[]> Files = new ConcurrentDictionary<string, byte[]>();
    public static readonly ConcurrentQueue<string> Asked = new ConcurrentQueue<string>();
    static HttpListener l;
    public static void Start(int port) { l = new HttpListener(); l.Prefixes.Add("http://127.0.0.1:" + port + "/"); l.Start();
        var t = new Thread(() => { try { while (true) { var c = l.GetContext(); string path = c.Request.Url.AbsolutePath; Asked.Enqueue(path); byte[] b;
            if (Files.TryGetValue(path, out b)) { c.Response.ContentLength64 = b.Length; c.Response.OutputStream.Write(b, 0, b.Length); } else c.Response.StatusCode = 404;
            c.Response.Close(); } } catch { } }); t.IsBackground = true; t.Start(); }
    public static void Stop() { try { l.Stop(); } catch { } }
} }
'@
$v = Join-Path $Root 'rust\target\v210'; $old = $env:HDRSWITCH_VERSION; $env:HDRSWITCH_VERSION = '2.1.0'
try { Push-Location (Join-Path $Root 'rust'); & cargo build --release --quiet --target-dir $v 2>&1 | Select-Object -Last 3 | ForEach-Object { Write-Host "         $_" } } finally { Pop-Location; if ($null -ne $old) { $env:HDRSWITCH_VERSION = $old } else { Remove-Item Env:HDRSWITCH_VERSION } }
$built = Join-Path $v 'release\HdrSwitch.exe'
if (-not (Test-Path $built)) { Check 'j.5' $false 'a copy with a version could be built for the update checks' "no $built" }
else {
    $port = 47000 + (Get-Random -Maximum 900); $base = "http://127.0.0.1:$port"; [E2E.Web]::Start($port)
    $fx = Join-Path $Root 'rust\tests\fixtures\release-v2.2.0'
    $json = (Get-Content (Join-Path $fx 'latest.json') -Raw) -replace 'https://github\.com/[^"]*?/releases/download/[^/"]+/', "$base/"
    $sums = [Text.Encoding]::ASCII.GetBytes("# version 2.2.0`r`n63d7b98c56f298ece9d79ffecc7f891ab4670d1e516f8ad6a85afce43b98d1e9  HdrSwitch.exe`r`n")
    $sig = [IO.File]::ReadAllBytes((Join-Path $fx 'SHA256SUMS.txt.sig'))
    [E2E.Web]::Files['/releases/latest'] = [Text.Encoding]::UTF8.GetBytes($json); [E2E.Web]::Files['/SHA256SUMS.txt'] = $sums; [E2E.Web]::Files['/SHA256SUMS.txt.sig'] = $sig
    [E2E.Web]::Files['/HdrSwitch.exe'] = [IO.File]::ReadAllBytes($built)   # not the exe the release signed
    # Its own copy of the exe, so a swap (which must not happen) could not touch the build.
    $home1 = New-DataDir 'join-exe'; $exe = Join-Path $home1 'HdrSwitch.exe'; Copy-Item $built $exe; $hash0 = (Get-FileHash $exe).Hash
    $s = Start-Joined 'join-upd' $exe; [IO.File]::WriteAllText((Join-Path $s.Dir 'update.url'), "$base/")
    $snap = Join-Path $s.Dir 'snapshot.txt'; $ver = (Read-Log (Log-Of $s.Dir) | Where-Object { $_ -match ' start version=' } | Select-Object -First 1)
    Post-Tray $s.P $cmd 6; Start-Sleep -Seconds 4; Post-Tray $s.P $cmd 0; Start-Sleep -Milliseconds 500
    $asked1 = @(); $x = ''; while ([E2E.Web]::Asked.TryDequeue([ref]$x)) { $asked1 += $x }
    $text = if (Test-Path $snap) { Get-Content $snap -Raw } else { '' }; $upd = ($text -split "`r?`n" | Where-Object { $_ -match 'update|2\.2\.0' } | ForEach-Object { $_.Trim() }) -join ' '
    Check 'j.5a' ($text -match '2\.2\.0' -and ($asked1 -contains '/SHA256SUMS.txt.sig')) 'a 2.1.0 copy asks the listener, checks the real 2.2.0 signature with the built-in key, and offers the update' "$(Short $ver); asked for: $($asked1 -join ' '); snapshot: $upd"
    Post-Tray $s.P $cmd 7; Start-Sleep -Seconds 6; Post-Tray $s.P $cmd 0; Start-Sleep -Milliseconds 500; $s.P.Refresh()
    $asked2 = @(); while ([E2E.Web]::Asked.TryDequeue([ref]$x)) { $asked2 += $x }
    $text = if (Test-Path $snap) { Get-Content $snap -Raw } else { '' }; $upd = ($text -split "`r?`n" | Where-Object { $_ -match 'update|checksum|Failed|step' } | ForEach-Object { $_.Trim() }) -join ' '
    Check 'j.5b' (-not $s.P.HasExited -and ($asked2 -contains '/HdrSwitch.exe') -and (Get-FileHash $exe).Hash -eq $hash0 -and -not (Test-Path (Join-Path $home1 'HdrSwitch.old.exe')) -and $text -match 'checksum') 'installing it downloads the exe, finds it is not the one the release signed, and changes nothing' "asked for: $($asked2 -join ' '); exe unchanged: $((Get-FileHash $exe).Hash -eq $hash0); snapshot: $upd; error.log: $(& $errs $s.Dir)"
    [void](Close-Rust $s.P 3000); Stop-Hard $s.P
    # A forged signature is not offered at all.
    $bad = [byte[]]$sig.Clone(); $i = [int]($bad.Length / 2); $bad[$i] = if ($bad[$i] -eq 0x41) { 0x42 } else { 0x41 }; [E2E.Web]::Files['/SHA256SUMS.txt.sig'] = $bad
    $s = Start-Joined 'join-upd2' $exe; [IO.File]::WriteAllText((Join-Path $s.Dir 'update.url'), "$base/"); $snap = Join-Path $s.Dir 'snapshot.txt'
    Post-Tray $s.P $cmd 6; Start-Sleep -Seconds 4; Post-Tray $s.P $cmd 0; Start-Sleep -Milliseconds 500
    $text = if (Test-Path $snap) { Get-Content $snap -Raw } else { '' }
    Check 'j.5c' ((& $errs $s.Dir) -match "not offered: the release's signature doesn't match" -and $text -notmatch '2\.2\.0') 'with one character of the signature changed, the release is not offered, and the log says why' "error.log: $(& $errs $s.Dir)"
    [void](Close-Rust $s.P 3000); Stop-Hard $s.P; [E2E.Web]::Stop()
}
