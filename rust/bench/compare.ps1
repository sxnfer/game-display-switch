# Measures the C# build and the Rust build of Display Switch side by side on this machine, one at a time, and writes
# rust/bench/RESULTS.md. Every figure is taken -Runs times per build; the table shows the median and every run.
#
#   pwsh rust/bench/compare.ps1                 the full measurement: 3 runs, 10-minute idle windows (about 2 hours)
#   pwsh rust/bench/compare.ps1 -Quick          a trial: 1 run, 60-second windows (figures are not for the report)
#   -DetectOnly <n>                             only the detection latency, n game starts per build, with where the time goes
#   -SmallExe <path>                            also reports a second Rust exe built for size (opt-level "z"): its size,
#                                               start-up and process-list look, to show what the smaller build costs
#
# For a CI runner or a VM. The C# build can only use the real %AppData%\HdrSwitch and HKCU\Software\HDR Switch, so
# this script moves that folder aside first and puts it back at the end; the Rust build runs with HDRSWITCH_DATA
# pointing at a temporary folder and never touches either. It refuses to run outside CI unless told to.
param([int]$Runs = 3, [int]$IdleSeconds = 600, [int]$MemoryAt = 300, [int]$Starts = 5, [switch]$Quick, [switch]$OnMyOwnMachine, [string]$SmallExe = '', [int]$DetectOnly = 0)
$ErrorActionPreference = 'Stop'
if ($Quick) { $Runs = 1; $IdleSeconds = 60; $MemoryAt = 30; $Starts = 3 }
if (-not $env:CI -and -not $OnMyOwnMachine) { throw 'This starts the C# build, which uses your real settings folder. Run it on CI or in a VM, or pass -OnMyOwnMachine (the folder is moved aside and put back).' }

$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
$rustExe = Join-Path $root 'rust\target\release\HdrSwitch.exe'
$csExe = Join-Path $root 'HdrSwitch.exe'
foreach ($e in $rustExe, $csExe) { if (-not (Test-Path $e)) { throw "Build both first (cargo build --release in rust\, build.cmd in the root): $e is missing." } }
$work = Join-Path ([IO.Path]::GetTempPath()) ('dsbench-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force $work | Out-Null
$csData = Join-Path $env:APPDATA 'HdrSwitch'
$aside = "$csData.dsbench-aside"
$list = @('# benchmark', 'dsbench-game.exe  # Bench game')

# The stand-in game: a windowless exe that sleeps for the seconds given.
$game = Join-Path $work 'dsbench-game.exe'
'public static class G { public static void Main(string[] a) { System.Threading.Thread.Sleep(1000 * (a.Length > 0 ? int.Parse(a[0]) : 5)); } }' | Set-Content (Join-Path $work 'game.cs') -Encoding ascii
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe /optimize+ "/out:$game" (Join-Path $work 'game.cs') | Out-Null

function Median([double[]]$v) { if (-not $v -or $v.Count -eq 0) { return [double]::NaN }; $s = @($v | Sort-Object); if ($s.Count % 2) { $s[($s.Count - 1) / 2] } else { ($s[$s.Count / 2 - 1] + $s[$s.Count / 2]) / 2 } }
function Stop-All { Get-Process HdrSwitch, dsbench-game -ErrorAction SilentlyContinue | ForEach-Object { try { $_.Kill(); [void]$_.WaitForExit(5000) } catch {} } }
function Read-Shared([string]$path) { if (-not (Test-Path $path)) { return @() }; $fs = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite'); try { @(([IO.StreamReader]::new($fs).ReadToEnd() -split "`r?`n") | Where-Object { $_ }) } finally { $fs.Dispose() } }
function Time-Of([string]$line) { [datetime]::ParseExact($line.Substring(0, 23), 'yyyy-MM-dd HH:mm:ss.fff', $null) }
function Wait-Line([string]$log, [string]$regex, [int]$count, [double]$seconds) {
    $until = (Get-Date).AddSeconds($seconds)
    do { $m = @(Read-Shared $log | Where-Object { $_ -match $regex }); if ($m.Count -ge $count) { return $m }; Start-Sleep -Milliseconds 50 } while ((Get-Date) -lt $until)
    $m
}

# One build, ready to start: its exe, its data folder with a games.txt (so no first-run scan), its log.
function New-Side([string]$name) {
    if ($name -eq 'Rust') { $d = Join-Path $work ('rust-' + [guid]::NewGuid().ToString('N').Substring(0, 6)); New-Item -ItemType Directory -Force $d | Out-Null; $exe = $rustExe }
    else { $d = $csData; Remove-Item $d -Recurse -Force -ErrorAction SilentlyContinue; New-Item -ItemType Directory -Force $d | Out-Null; $exe = $csExe }
    [IO.File]::WriteAllLines((Join-Path $d 'games.txt'), $list)
    [pscustomobject]@{ Name = $name; Exe = $exe; Dir = $d; Log = (Join-Path $d 'display.log') }
}
function Start-Side($side) {
    $old = $env:HDRSWITCH_DATA
    try {
        if ($side.Name -eq 'Rust') { $env:HDRSWITCH_DATA = $side.Dir } else { Remove-Item Env:HDRSWITCH_DATA -ErrorAction SilentlyContinue }
        $p = Start-Process $side.Exe -PassThru; $null = $p.Handle; $p
    } finally { if ($null -ne $old) { $env:HDRSWITCH_DATA = $old } else { Remove-Item Env:HDRSWITCH_DATA -ErrorAction SilentlyContinue } }
}

$rows = [System.Collections.Generic.List[object]]::new()
$small = [System.Collections.Generic.List[string]]::new()
function Note([string]$metric, [string]$unit, [string]$build, [double]$value, [bool]$lowerIsBetter = $true) {
    $rows.Add([pscustomobject]@{ Metric = $metric; Unit = $unit; Build = $build; Value = $value; Lower = $lowerIsBetter })
    Write-Host ("  {0,-46} {1,-5} {2,12} {3}" -f $metric, $build, ([math]::Round($value, 3)), $unit)
}

# A window of idling: CPU time over the whole window, memory, handles and threads at $MemoryAt seconds in.
function Measure-Idle($side, [System.Diagnostics.Process]$p, [string]$what) {
    $p.Refresh(); $cpu0 = $p.TotalProcessorTime; $sw = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Seconds $MemoryAt; $p.Refresh()
    Note "Private bytes, $what" 'MB' $side.Name ($p.PrivateMemorySize64 / 1MB)
    Note "Working set, $what" 'MB' $side.Name ($p.WorkingSet64 / 1MB)
    Note "Handles, $what" '' $side.Name $p.HandleCount
    Note "Threads, $what" '' $side.Name $p.Threads.Count
    Start-Sleep -Seconds ($IdleSeconds - $MemoryAt); $p.Refresh()
    $ms = ($p.TotalProcessorTime - $cpu0).TotalMilliseconds
    Note "CPU, $what" '% of one core' $side.Name (100.0 * $ms / $sw.Elapsed.TotalMilliseconds)
    Note "CPU time, $what" "ms per $IdleSeconds s" $side.Name $ms
}

function Measure-Run($side) {
    Stop-All
    # Start-up: from the process starting to its "start" line, which both builds write once the tray icon is up.
    $p = Start-Side $side
    $line = Wait-Line $side.Log ' start version=' 1 30 | Select-Object -First 1
    if (-not $line) { throw "$($side.Name) did not start (no start line in $($side.Log))" }
    Note 'Start-up (process start to tray icon registered)' 'ms' $side.Name ((Time-Of $line) - $p.StartTime).TotalMilliseconds
    Start-Sleep -Seconds 35   # past the 30 s background game scan both builds run after starting
    Measure-Idle $side $p 'idle, no game (250 ms look)'
    # Detection: the stand-in game starts -> the build's hdr-on line (written at the HDR call, switched or skipped).
    $lat = @()
    for ($i = 1; $i -le $Starts; $i++) {
        Start-Sleep -Milliseconds (Get-Random -Maximum 1000)   # so a start does not fall in step with the build's look
        $g = Start-Process $game -ArgumentList 2 -PassThru; $null = $g.Handle
        $on = Wait-Line $side.Log ' hdr-on ' $i 10 | Select-Object -Last 1
        if ($on) { $lat += ((Time-Of $on) - $g.StartTime).TotalMilliseconds }
        [void]$g.WaitForExit(8000); Start-Sleep -Seconds 5   # past the 3 s wait back
    }
    if ($lat.Count) { Note 'Detection (game start to HDR call), median of starts' 'ms' $side.Name (Median $lat); Write-Host "    each: $(($lat | ForEach-Object { [int]$_ }) -join ', ') ms" }
    $g = Start-Process $game -ArgumentList ($IdleSeconds + 60) -PassThru
    [void](Wait-Line $side.Log ' tracked ' ($Starts + 1) 10); Start-Sleep -Seconds 5
    Measure-Idle $side $p 'with a game running (1 s look)'
    Stop-All
}

# The cost of one look at the process list, as each build's own compiled code does it. The Rust build has a switch
# for it. The C# build has none and must not be changed, so its exe is loaded as a library into Windows PowerShell
# (the same .NET Framework it runs on) and its Proc.Snapshot(list) is called through a delegate from compiled code.
function Measure-Scan {
    $out = Join-Path $work 'scan-rust.txt'
    $old = $env:HDRSWITCH_DATA; $env:HDRSWITCH_DATA = (Join-Path $work 'scan-data')
    try { $p = Start-Process $rustExe -ArgumentList '--bench-scan', $out -PassThru; [void]$p.WaitForExit(300000) } finally { if ($null -ne $old) { $env:HDRSWITCH_DATA = $old } else { Remove-Item Env:HDRSWITCH_DATA -ErrorAction SilentlyContinue } }
    Note 'One look at the process list (mean of 10,000)' 'µs' 'Rust' ([double]::Parse((Get-Content $out -Raw).Trim(), [Globalization.CultureInfo]::InvariantCulture))
    $ps = Join-Path $work 'scan-cs.ps1'; $csOut = Join-Path $work 'scan-cs.txt'
    @'
param($exe, $out)
$asm = [Reflection.Assembly]::LoadFile($exe)
$listType = [Collections.Generic.List[Collections.Generic.KeyValuePair[int,string]]]
$m = $asm.GetType('HdrSwitch.Proc').GetMethod('Snapshot', [Reflection.BindingFlags]'Public,NonPublic,Static', $null, [Type[]]@($listType), $null)
$d = [Delegate]::CreateDelegate([Action[Collections.Generic.List[Collections.Generic.KeyValuePair[int,string]]]], $m)
Add-Type -TypeDefinition 'using System; using System.Collections.Generic; using System.Diagnostics;
public static class DsBench { public static double Run(Action<List<KeyValuePair<int,string>>> look, int n) {
  var list = new List<KeyValuePair<int,string>>(400); for (int i = 0; i < 200; i++) look(list);
  var sw = Stopwatch.StartNew(); for (int i = 0; i < n; i++) look(list); sw.Stop();
  if (list.Count == 0) throw new Exception("empty process list"); return sw.Elapsed.TotalMilliseconds * 1000.0 / n; } }'
[DsBench]::Run($d, 10000).ToString('0.00', [Globalization.CultureInfo]::InvariantCulture) | Set-Content $out
'@ | Set-Content $ps -Encoding ascii
    & "$env:WINDIR\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File $ps $csExe $csOut
    Note 'One look at the process list (mean of 10,000)' 'µs' 'C#' ([double]::Parse((Get-Content $csOut -Raw).Trim(), [Globalization.CultureInfo]::InvariantCulture))
}

$hadData = Test-Path $csData
try {
    Stop-All
    if ($DetectOnly -gt 0) {
        # Detection alone, with many starts: the 250 ms look makes single figures scatter over a quarter second.
        if (Test-Path $aside) { throw "$aside exists from an earlier run that did not finish: put it back by hand first." }
        if ($hadData) { Move-Item $csData $aside }
        $out = [System.Collections.Generic.List[string]]::new()
        $stat = { param([double[]]$v) $m = ($v | Measure-Object -Average).Average; $sd = [math]::Sqrt((($v | ForEach-Object { ($_ - $m) * ($_ - $m) }) | Measure-Object -Sum).Sum / [math]::Max(1, $v.Count - 1)); "n=$($v.Count) mean $('{0:N1}' -f $m) median $('{0:N1}' -f (Median $v)) min $('{0:N0}' -f ($v | Measure-Object -Minimum).Minimum) max $('{0:N0}' -f ($v | Measure-Object -Maximum).Maximum) sd $('{0:N1}' -f $sd) se $('{0:N1}' -f ($sd / [math]::Sqrt($v.Count)))" }
        foreach ($round in 1, 2) { foreach ($name in $(if ($round % 2) { 'C#', 'Rust' } else { 'Rust', 'C#' })) {
            Stop-All; $side = New-Side $name; $p = Start-Side $side; [void](Wait-Line $side.Log ' start version=' 1 30); Start-Sleep -Seconds 35
            $total = @(); $age = @(); $after = @()
            for ($i = 1; $i -le [int]($DetectOnly / 2); $i++) {
                Start-Sleep -Milliseconds (Get-Random -Maximum 1000)
                $g = Start-Process $game -ArgumentList 1 -PassThru; $null = $g.Handle
                $on = Wait-Line $side.Log ' hdr-on ' $i 10 | Select-Object -Last 1; $seen = Read-Shared $side.Log | Where-Object { $_ -match ' scan-detected ' } | Select-Object -Last 1
                if ($on -and $seen) { $total += ((Time-Of $on) - $g.StartTime).TotalMilliseconds; if ($seen -match 'ageMs=(\d+)') { $age += [double]$Matches[1] }; $after += ((Time-Of $on) - (Time-Of $seen)).TotalMilliseconds }
                [void]$g.WaitForExit(8000); Start-Sleep -Seconds 4
            }
            $out.Add("$name, round ${round}: game start to hdr-on line: $(& $stat $total)"); $out.Add("$name, round ${round}: the app's own ageMs at detection: $(& $stat $age)"); $out.Add("$name, round ${round}: scan-detected line to hdr-on line: $(& $stat $after)")
            $out.Add("$name, round ${round}: each total: $(($total | ForEach-Object { [int]$_ }) -join ' ')")
            Stop-All
        } }
        Write-Host "DETECT-BEGIN"; $out | ForEach-Object { Write-Host $_ }; Write-Host "DETECT-END"
        Stop-All; Remove-Item $csData -Recurse -Force -ErrorAction SilentlyContinue; if ($hadData -and (Test-Path $aside)) { Move-Item $aside $csData }
        exit 0
    }
    if (Test-Path $aside) { throw "$aside exists from an earlier run that did not finish: put it back by hand first." }
    if ($hadData) { Move-Item $csData $aside }
    Write-Host "Display Switch, C# and Rust side by side: $Runs run(s), $IdleSeconds s idle windows, $((Get-Process).Count) processes running"
    Note 'Size of HdrSwitch.exe' 'bytes' 'C#' (Get-Item $csExe).Length
    Note 'Size of HdrSwitch.exe' 'bytes' 'Rust' (Get-Item $rustExe).Length
    for ($run = 1; $run -le $Runs; $run++) {
        foreach ($name in $(if ($run % 2) { 'C#', 'Rust' } else { 'Rust', 'C#' })) {   # alternate who goes first
            Write-Host ""; Write-Host "== run $run of $Runs, $name"
            Measure-Run (New-Side $name)
        }
        Write-Host ""; Write-Host "== run $run of $Runs, the process-list look"
        Measure-Scan
    }
    if ($SmallExe -and (Test-Path $SmallExe)) { try {
# A failure here must not lose two hours of figures: it is reported and the results are still written.
        Write-Host ""; Write-Host "== the Rust build made for size"
        $small.Add("Size: $('{0:N0}' -f (Get-Item $SmallExe).Length) bytes (the normal Rust build: $('{0:N0}' -f (Get-Item $rustExe).Length); C#: $('{0:N0}' -f (Get-Item $csExe).Length)).")
        $ups = @(); for ($i = 0; $i -lt 5; $i++) { Stop-All; $side = New-Side 'Rust'; $side.Exe = $SmallExe; $p = Start-Side $side; $line = Wait-Line $side.Log ' start version=' 1 30 | Select-Object -First 1; if ($line) { $ups += ((Time-Of $line) - $p.StartTime).TotalMilliseconds }; Stop-All }
        $small.Add("Start-up, median of $($ups.Count): $('{0:N1}' -f (Median $ups)) ms.")
        $out = Join-Path $work 'scan-small.txt'; $old = $env:HDRSWITCH_DATA; $env:HDRSWITCH_DATA = (Join-Path $work 'scan-data')
        try { $p = Start-Process $SmallExe -ArgumentList '--bench-scan', $out -PassThru; [void]$p.WaitForExit(300000) } finally { if ($null -ne $old) { $env:HDRSWITCH_DATA = $old } else { Remove-Item Env:HDRSWITCH_DATA -ErrorAction SilentlyContinue } }
        if (Test-Path $out) { $small.Add("One look at the process list: $((Get-Content $out -Raw).Trim()) µs.") }
        $small | ForEach-Object { Write-Host "  $_" }
    } catch { $small.Add("(not measured: $_)"); Write-Host "  the size build could not be measured: $_" } }
} finally {
    Stop-All
    Remove-Item $csData -Recurse -Force -ErrorAction SilentlyContinue
    if ($hadData -and (Test-Path $aside)) { Move-Item $aside $csData }
}

# --- RESULTS.md ---------------------------------------------------------------------------------------------------------
$os = Get-CimInstance Win32_OperatingSystem; $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$head = (& git -C $root rev-parse HEAD).Trim()
$csCommit = (& git -C $root log -1 --format=%H -- '*.cs' build.cmd app.manifest).Trim()
$fmt = { param([double]$v) if ([double]::IsNaN($v)) { 'n/a' } elseif ([math]::Abs($v) -ge 1000) { '{0:N0}' -f $v } elseif ([math]::Abs($v) -ge 10) { '{0:N1}' -f $v } else { '{0:N2}' -f $v } }
$md = [System.Collections.Generic.List[string]]::new()
$md.Add('# Display Switch: the C# build and the Rust build, measured side by side'); $md.Add('')
$md.Add("Written by ``rust/bench/compare.ps1``$(if ($Quick) { ' **in -Quick mode: a trial, not a measurement**' }). Both release builds ran on the same machine, one at a time, $Runs time(s) each; the table shows the median, and every run is listed below it."); $md.Add('')
$md.Add("- Machine: $($cpu.Name.Trim()), $($cpu.NumberOfLogicalProcessors) logical processors, $([math]::Round($os.TotalVisibleMemorySize / 1MB, 1)) GB RAM$(if ($env:GITHUB_ACTIONS) { ' (a GitHub Actions windows-latest runner: a shared virtual machine with no HDR display and no game)' })")
$md.Add("- Windows: $($os.Caption) $($os.Version) (build $($os.BuildNumber))")
$md.Add("- Rust build: commit ``$head``, $((& rustc --version) 2>$null)")
$md.Add("- C# build: the C# sources as of commit ``$csCommit``, built by ``build.cmd`` (.NET Framework 4.8)")
$md.Add("- Idle windows: $IdleSeconds s each; memory, handles and threads read $MemoryAt s in; $((Get-Process).Count) processes running on the machine"); $md.Add('')
$md.Add('| Measure | C# | Rust | Unit | Rust compared with C# |'); $md.Add('| --- | ---: | ---: | --- | --- |')
$detail = [System.Collections.Generic.List[string]]::new()
$order = @($rows | ForEach-Object { "$($_.Metric)|$($_.Unit)" } | Select-Object -Unique)
foreach ($g in ($rows | Group-Object { "$($_.Metric)|$($_.Unit)" } | Sort-Object { [array]::IndexOf($order, $_.Name) })) {
    $c = @($g.Group | Where-Object Build -eq 'C#' | ForEach-Object Value); $r = @($g.Group | Where-Object Build -eq 'Rust' | ForEach-Object Value)
    $mc = Median $c; $mr = Median $r; $first = $g.Group[0]
    $verdict = if ([double]::IsNaN($mc) -or [double]::IsNaN($mr)) { 'n/a' } elseif ($mc -eq $mr) { 'the same' } elseif ($mc -eq 0 -or $mr -eq 0) { if (($mr -lt $mc) -eq $first.Lower) { 'better' } else { '**worse**' } } else {
        $ratio = if ($mr -lt $mc) { $mc / $mr } else { $mr / $mc }
        if ($ratio -lt 1.05) { $ratio = 0 }
        $word = if (($mr -lt $mc) -eq $first.Lower) { 'better' } else { '**worse**' }
        if ($ratio -eq 0) { 'about the same (within 5 %)' } else { "$word, $('{0:N1}' -f $ratio)x" } }
    $md.Add("| $($first.Metric) | $(& $fmt $mc) | $(& $fmt $mr) | $($first.Unit) | $verdict |")
    $detail.Add("| $($first.Metric) | $(($c | ForEach-Object { & $fmt $_ }) -join ' / ') | $(($r | ForEach-Object { & $fmt $_ }) -join ' / ') | $($first.Unit) |")
}
$md.Add(''); $md.Add('## Every run'); $md.Add(''); $md.Add('| Measure | C# runs | Rust runs | Unit |'); $md.Add('| --- | --- | --- | --- |'); $detail | ForEach-Object { $md.Add($_) }
if ($small.Count) { $md.Add(''); $md.Add('## The Rust build made for size (`opt-level = "z"`), for comparison'); $md.Add(''); $small | ForEach-Object { $md.Add("- $_") } }
$md.Add(''); $md.Add('## How each figure is taken'); $md.Add('')
$md.Add('- **Size**: the release exe on disk.')
$md.Add('- **Start-up**: from the process''s start time to the timestamp of its `start` line in `display.log`, which both builds write once the tray icon is registered. The file cache is warm (the exe was just built), so this is a warm start.')
$md.Add('- **CPU**: the process''s own processor time over the window, as a share of one core. Windows counts it in steps of 15.6 ms.')
$md.Add('- **One look at the process list**: the Rust build''s `--bench-scan`; for the C# build, its own `Proc.Snapshot(list)` called 10,000 times from compiled code after loading the unchanged exe as a library.')
$md.Add('- **Detection**: from the stand-in game''s process start time to the build''s `hdr-on` line. With no HDR display that line says the switch was skipped; it is written at the moment the HDR call would be made.')
$results = Join-Path $PSScriptRoot $(if ($Quick) { 'RESULTS.quick.md' } else { 'RESULTS.md' })
$md | Set-Content $results -Encoding utf8
Write-Host ""; Write-Host "RESULTS-BEGIN"; $md | ForEach-Object { Write-Host $_ }; Write-Host "RESULTS-END"
