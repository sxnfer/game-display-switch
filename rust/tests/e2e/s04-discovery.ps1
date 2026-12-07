# Slice 4, game discovery. Made-up games are planted where each launcher keeps its own (this is a throwaway runner),
# then both builds scan the same machine and their games.txt files are compared byte for byte: on a first run, and
# on a later start after the user moved one game to the never list and deleted another.
$plant = New-DataDir 'planted'
function New-Exe([string]$path, [int]$kb) {
    New-Item -ItemType Directory -Force (Split-Path $path) | Out-Null
    $b = [byte[]]::new($kb * 1024); $b[0] = 0x4D; $b[1] = 0x5A
    [IO.File]::WriteAllBytes($path, $b)
}
$rustSteam = 'HKCU:\Software\HDR Switch Test\Steam'; $csSteam = 'HKCU:\Software\Valve\Steam'
$epicDir = Join-Path $env:ProgramData 'Epic\EpicGamesLauncher\Data\Manifests'
$gogKey = 'HKLM:\SOFTWARE\WOW6432Node\GOG.com\Games\990001'
$ubiKey = 'HKLM:\SOFTWARE\WOW6432Node\Ubisoft\Launch\Installs\990002'
$eaKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\DsPlantedEa'
$driveDir = 'C:\Games\Planted Drive Game'

# Steam: a library with one game (two exes: the larger is the game) and one manifest that is not readable as one.
$steamDir = Join-Path $plant 'Steam'
New-Exe (Join-Path $steamDir 'steamapps\common\PlantedSteam\psteam.exe') 300
New-Exe (Join-Path $steamDir 'steamapps\common\PlantedSteam\tools\psteam-helper.exe') 20
[IO.File]::WriteAllText((Join-Path $steamDir 'steamapps\appmanifest_990101.acf'), "`"AppState`"`n{`n`t`"appid`"`t`t`"990101`"`n`t`"name`"`t`t`"Planted Steam Game`"`n`t`"installdir`"`t`t`"PlantedSteam`"`n}`n")
[IO.File]::WriteAllText((Join-Path $steamDir 'steamapps\appmanifest_990102.acf'), "this is not a manifest {{{ `"name`"")
[IO.File]::WriteAllText((Join-Path $steamDir 'steamapps\libraryfolders.vdf'), "`"libraryfolders`"`n{`n`t`"0`"`n`t{`n`t`t`"path`"`t`t`"$($steamDir.Replace('\', '\\'))`"`n`t}`n`t`"1`"`n`t{`n`t`t`"path`"`t`t`"Q:\\NoSuchDrive\\SteamLibrary`"`n`t}`n}`n")
foreach ($k in $rustSteam, $csSteam) { Remove-Item $k -Recurse -Force -ErrorAction SilentlyContinue; New-Item $k -Force | Out-Null; Set-ItemProperty $k -Name SteamPath -Value $steamDir -Type String }
# Epic: one game, and one item that is not JSON.
$epicGame = Join-Path $plant 'Epic\PlantedEpic'
New-Exe (Join-Path $epicGame 'Binaries\pepic.exe') 200
New-Exe (Join-Path $epicGame 'bigger-but-not-it.exe') 400
New-Item -ItemType Directory -Force $epicDir | Out-Null
[IO.File]::WriteAllText((Join-Path $epicDir 'dsplanted1.item'), "{`n  `"FormatVersion`": 0,`n  `"LaunchExecutable`": `"Binaries/pepic.exe`",`n  `"InstallLocation`": `"$($epicGame.Replace('\', '\\'))`",`n  `"DisplayName`": `"Planted Epic Game`",`n  `"AppCategories`": [`"public`", `"games`", `"applications`"]`n}`n")
[IO.File]::WriteAllText((Join-Path $epicDir 'dsplanted2.item'), '{ "DisplayName": "Broken", "InstallLocation": ')
# GOG, Ubisoft Connect, the EA app (through the installed-programs list), a folder on a drive.
$gogGame = Join-Path $plant 'GOG\PlantedGog'; New-Exe (Join-Path $gogGame 'pgog.exe') 150
New-Item $gogKey -Force | Out-Null
Set-ItemProperty $gogKey -Name path -Value $gogGame; Set-ItemProperty $gogKey -Name exe -Value (Join-Path $gogGame 'pgog.exe'); Set-ItemProperty $gogKey -Name gameName -Value 'Planted GOG Game'
$ubiGame = Join-Path $plant 'Ubisoft\Planted Ubisoft Game'; New-Exe (Join-Path $ubiGame 'pubi.exe') 150
New-Item $ubiKey -Force | Out-Null; Set-ItemProperty $ubiKey -Name InstallDir -Value ($ubiGame + '\')
$eaGame = Join-Path $plant 'EA\PlantedEa'; New-Exe (Join-Path $eaGame 'pea.exe') 150
New-Item $eaKey -Force | Out-Null
Set-ItemProperty $eaKey -Name Publisher -Value 'Electronic Arts, Inc.'; Set-ItemProperty $eaKey -Name DisplayName -Value 'Planted EA Game'; Set-ItemProperty $eaKey -Name InstallLocation -Value "`"$eaGame`""
New-Exe (Join-Path $driveDir 'pdrive.exe') 150
New-Exe (Join-Path $driveDir 'UnityCrashHandler64.exe') 500

$planted = 'psteam.exe', 'pepic.exe', 'pgog.exe', 'pubi.exe', 'pea.exe', 'pdrive.exe'
function Wait-Listed([string]$file, [string[]]$exes, [int]$seconds) {
    $until = (Get-Date).AddSeconds($seconds)
    do {
        if (Test-Path $file) { $t = try { [IO.File]::ReadAllText($file) } catch { '' }; if (-not ($exes | Where-Object { $t -notmatch "(?m)^$([regex]::Escape($_))\s" })) { return $true } }
        Start-Sleep -Milliseconds 300
    } while ((Get-Date) -lt $until)
    $false
}
function Hex([string]$file) { if (Test-Path $file) { (Get-FileHash $file -Algorithm SHA256).Hash.Substring(0, 16) + " ($((Get-Item $file).Length) bytes)" } else { 'no file' } }
function Lines-Of([string]$file) { if (Test-Path $file) { @(Get-Content $file) } else { @() } }

try {
    # --- 1. A first run ----------------------------------------------------------------------------------------------
    $d = New-DataDir 'disc'
    $rg = Join-Path $d 'games.txt'; $cg = Join-Path $CsData 'games.txt'
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-App $RustExe $d
    $rustFound = Wait-Listed $rg $planted 180; $rustTook = [math]::Round($sw.Elapsed.TotalSeconds, 1)
    Start-Sleep -Seconds 2
    Copy-Item $rg (Join-Path $Out 's04.first.rust.games.txt') -ErrorAction SilentlyContinue
    $re = Join-Path $d 'error.log'; $rustAlive = -not $p.HasExited
    [void](Close-Rust $p 4000)   # one copy at a time: the two builds share the single-instance mutex

    Remove-Item $cg, (Join-Path $CsData 'display.log'), (Join-Path $CsData 'error.log') -ErrorAction SilentlyContinue
    $sw.Restart()
    $cs = Start-App $CsExe $null
    $csFound = Wait-Listed $cg $planted 180; $csTook = [math]::Round($sw.Elapsed.TotalSeconds, 1)
    Start-Sleep -Seconds 2
    Copy-Item $cg (Join-Path $Out 's04.first.cs.games.txt') -ErrorAction SilentlyContinue
    Stop-Hard $cs

    $rl = @(Lines-Of $rg); $cl = @(Lines-Of $cg)
    Write-Host '         -- Rust games.txt'; $rl | ForEach-Object { Write-Host "            $_" }; Write-Host '         -- C# games.txt'; $cl | ForEach-Object { Write-Host "            $_" }
    $want = [ordered]@{ 'psteam.exe' = 'Steam: Planted Steam Game'; 'pepic.exe' = 'Epic: Planted Epic Game'; 'pgog.exe' = 'GOG: Planted GOG Game'; 'pubi.exe' = 'Ubisoft: Planted Ubisoft Game'; 'pea.exe' = 'EA: Planted EA Game'; 'pdrive.exe' = 'Planted Drive Game' }
    $missing = @($want.Keys | Where-Object { $e = $_; -not ($rl | Where-Object { $_ -match "^$([regex]::Escape($e))\s+# $([regex]::Escape($want[$e]))$" }) })
    Check 's4.4' ($rustFound -and $missing.Count -eq 0) 'a first run finds the game planted at each launcher (Steam, Epic, GOG, Ubisoft Connect, EA, a drive folder) under its label' "took $rustTook s; $(($rl | Where-Object { $_ -match '^p(steam|epic|gog|ubi|ea|drive)\.exe' }) -join ' | '); missing: $($missing -join ', ')"
    $wrong = @($rl | Where-Object { $_ -match 'psteam-helper|UnityCrashHandler|Broken' })
    Check 's4.4b' ($wrong.Count -eq 0) 'the helper exe, the crash handler and the broken item are not listed' ($wrong -join ' | ')
    $same = $rustFound -and $csFound -and ((Get-FileHash $rg).Hash -eq (Get-FileHash $cg).Hash)
    $diff = @(Compare-Object @($cl + '') @($rl + '') | ForEach-Object { "$($_.SideIndicator -replace '<=', 'C# only:' -replace '=>', 'Rust only:') $($_.InputObject)" })
    Check 's4.1' $same 'after a first run the Rust build''s games.txt is byte for byte the C# build''s on the same machine' "Rust $(Hex $rg), $($rl.Count) lines, in $rustTook s; C# $(Hex $cg), $($cl.Count) lines, in $csTook s; $($diff | Select-Object -First 8 | ForEach-Object { $_ } | Join-String -Separator ' ## ')"
    $ce = Join-Path $CsData 'error.log'
    $strip = { param($f) @(Lines-Of $f | ForEach-Object { if ($_.Length -gt 21) { $_.Substring(21) } else { $_ } }) }
    $rErr = @(& $strip $re); $cErr = @(& $strip $ce)
    Copy-Item $re (Join-Path $Out 's04.rust.error.log') -ErrorAction SilentlyContinue; Copy-Item $ce (Join-Path $Out 's04.cs.error.log') -ErrorAction SilentlyContinue
    Check 's4.5' (($rErr -join "`n") -eq ($cErr -join "`n") -and $rustAlive) 'what the scan could not read is reported in error.log with the same text in both builds, and the app carries on' "Rust: $($rErr -join ' ## ') |||| C#: $($cErr -join ' ## ')"

    # --- 3. Scan for games, asked for by the flyout's command ------------------------------------------------------------
    $p = Start-App $RustExe $d; [void](Wait-Lines (Join-Path $d 'display.log') ' start version=' 2 15); Start-Sleep -Milliseconds 800
    $cmd = [E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestCommand')
    Post-Tray $p $cmd 3
    $snap = Join-Path $d 'snapshot.txt'
    $until = (Get-Date).AddSeconds(3); do { Start-Sleep -Milliseconds 50 } while (-not (Test-Path $snap) -and (Get-Date) -lt $until)
    $during = if (Test-Path $snap) { (Get-Content $snap -Raw) -match 'scanning: true,' } else { $false }
    # A listed game that starts while the scan runs is still noticed at once.
    [IO.File]::AppendAllText($rg, "dsbench-game.exe                    # Bench game`r`n"); Start-Sleep -Milliseconds 700
    Post-Tray $p $cmd 3; Start-Sleep -Milliseconds 100
    $g = Start-Game 3; $t0 = $g.StartTime
    $det = Wait-Lines (Join-Path $d 'display.log') ' scan-detected .*exe=dsbench-game' 1 4 | Select-Object -First 1
    $lat = if ($det) { [int]((Get-Time $det) - $t0).TotalMilliseconds } else { -1 }
    $done = $false; $until = (Get-Date).AddSeconds(180)
    do { Start-Sleep -Milliseconds 500; Remove-Item $snap -ErrorAction SilentlyContinue; Post-Tray $p $cmd 0; Start-Sleep -Milliseconds 300; if ((Test-Path $snap) -and ((Get-Content $snap -Raw) -match 'scanning: false,')) { $done = $true } } while (-not $done -and (Get-Date) -lt $until)
    Check 's4.3' ($during -and $done) 'Scan for games: the flyout is told a scan runs, then that it ended' "scanning while it ran: $during; ended: $done"
    Check 's4.6' ($det -and $lat -le 400) 'a listed game that starts while a scan runs is noticed within 400 ms' "latency: $lat ms; $det"
    [void]$g.WaitForExit(6000); Start-Sleep -Seconds 4

    # --- 9. Exit while a scan runs -----------------------------------------------------------------------------------------
    $before = Hex $rg
    Post-Tray $p $cmd 3; Start-Sleep -Milliseconds 150
    $sw.Restart(); $closed = Close-Rust $p 4000; $ms = [int]$sw.Elapsed.TotalMilliseconds
    Check 's4.9' ($closed -and $ms -le 2000 -and (Hex $rg) -eq $before) 'Exit while a scan runs: gone within 2 s, games.txt as it was' "closed: $closed in $ms ms; games.txt $before -> $(Hex $rg)"

    # --- 2. A later start: the user's choices stay ----------------------------------------------------------------------------
    # The user moved the Steam game to the never list and deleted the drive game's line. The same edit for both builds.
    $edit = { param($file)
        $l = @(Lines-Of $file | Where-Object { $_ -notmatch '^(pdrive|dsbench-game)\.exe' } | ForEach-Object { if ($_ -match '^psteam\.exe') { '-psteam.exe' } else { $_ } })
        [IO.File]::WriteAllLines($file, $l) }
    Copy-Item (Join-Path $Out 's04.first.rust.games.txt') $rg -Force; & $edit $rg
    Copy-Item (Join-Path $Out 's04.first.cs.games.txt') $cg -Force; & $edit $cg
    $p = Start-App $RustExe $d; [void](Wait-Lines (Join-Path $d 'display.log') ' start version=' 3 15); $t0 = Get-Date
    Start-Sleep -Seconds 20
    $early = (Get-Content $rg -Raw) -match '(?m)^pdrive\.exe'
    $back = Wait-Listed $rg @('pdrive.exe') 180; $after = [math]::Round(((Get-Date) - $t0).TotalSeconds, 1)
    Start-Sleep -Seconds 2; [void](Close-Rust $p 4000)
    $cs = Start-App $CsExe $null; $csBack = Wait-Listed $cg @('pdrive.exe') 240; Start-Sleep -Seconds 2; Stop-Hard $cs
    Copy-Item $rg (Join-Path $Out 's04.later.rust.games.txt') -ErrorAction SilentlyContinue; Copy-Item $cg (Join-Path $Out 's04.later.cs.games.txt') -ErrorAction SilentlyContinue
    $rl = Lines-Of $rg; $cl = Lines-Of $cg
    $never = @($rl | Where-Object { $_ -match '^-\s*psteam\.exe' }).Count -eq 1 -and -not ($rl | Where-Object { $_ -match '^psteam\.exe' })
    Check 's4.2a' (-not $early -and $back -and $after -ge 28 -and $never) 'a later start scans about 30 s after starting: a new game is added, a game on the never list stays there' "not yet at 20 s: $(-not $early); added after $after s; never list kept: $never; $(($rl | Where-Object { $_ -match 'psteam|pdrive' }) -join ' | ')"
    $diff = @(Compare-Object @($cl + '') @($rl + '') | ForEach-Object { "$($_.SideIndicator -replace '<=', 'C# only:' -replace '=>', 'Rust only:') $($_.InputObject)" })
    Check 's4.2b' ($back -and $csBack -and ((Get-FileHash $rg).Hash -eq (Get-FileHash $cg).Hash)) 'after that later start the two builds'' games.txt are byte for byte the same again' "Rust $(Hex $rg); C# $(Hex $cg); $($diff | Select-Object -First 8 | Join-String -Separator ' ## ')"
} finally {
    Stop-AllCopies; Stop-Games
    Remove-Item $rustSteam, $csSteam, $gogKey, $ubiKey, $eaKey -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item (Join-Path $epicDir 'dsplanted*.item') -Force -ErrorAction SilentlyContinue
    Remove-Item 'C:\Games\Planted Drive Game' -Recurse -Force -ErrorAction SilentlyContinue
}
