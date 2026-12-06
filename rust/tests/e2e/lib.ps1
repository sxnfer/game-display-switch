# Shared by the end-to-end scripts: start either build, wait for a log line, close it, and keep a list of what was
# checked with the evidence. The Rust build always runs with HDRSWITCH_DATA pointing at a temporary folder; the C#
# build can only use the real %AppData%\HdrSwitch, so these scripts are for a CI runner or a VM, never a PC in use.
$ErrorActionPreference = 'Stop'
$script:Root = Resolve-Path (Join-Path $PSScriptRoot '..\..\..')
$script:RustExe = Join-Path $Root 'rust\target\release\HdrSwitch.exe'
$script:CsExe = Join-Path $Root 'HdrSwitch.exe'
$script:CsData = Join-Path $env:APPDATA 'HdrSwitch'
$script:Out = Join-Path $PSScriptRoot 'out'
$script:Results = [System.Collections.Generic.List[object]]::new()
New-Item -ItemType Directory -Force $Out | Out-Null

Add-Type -Namespace E2E -Name Win -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr FindWindowW(string cls, string title);
[DllImport("user32.dll", SetLastError = true)] public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
[DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hwnd, System.Text.StringBuilder s, int n);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hwnd, System.Text.StringBuilder s, int n);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern uint RegisterWindowMessageW(string name);
public delegate bool EnumProc(IntPtr hwnd, IntPtr l);
'@

function Check([string]$id, [bool]$ok, [string]$what, [string]$evidence = '') {
    $Results.Add([pscustomobject]@{ Id = $id; Ok = $ok; What = $what; Evidence = $evidence })
    $mark = if ($ok) { '  ok   ' } else { '  FAIL ' }
    Write-Host "$mark $id  $what"
    if ($evidence) { Write-Host "         $evidence" }
}

function New-DataDir([string]$name) {
    $d = Join-Path ([IO.Path]::GetTempPath()) ("dse2e-$name-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Force $d | Out-Null
    $d
}

# Starts a build. $data: the Rust build's data folder (ignored for C#, which has no such switch).
function Start-App([string]$exe, [string]$data, [string[]]$arguments = @()) {
    $old = $env:HDRSWITCH_DATA
    try {
        if ($data) { $env:HDRSWITCH_DATA = $data } else { Remove-Item Env:HDRSWITCH_DATA -ErrorAction SilentlyContinue }
        $a = @{ FilePath = $exe; PassThru = $true }
        if ($arguments.Count) { $a.ArgumentList = $arguments }
        $p = Start-Process @a
        $null = $p.Handle   # keeps the handle, so ExitCode can be read after it exits
        $p
    } finally {
        if ($null -ne $old) { $env:HDRSWITCH_DATA = $old } else { Remove-Item Env:HDRSWITCH_DATA -ErrorAction SilentlyContinue }
    }
}

function Read-Log([string]$path) {
    if (-not (Test-Path $path)) { return @() }
    # The app may be appending: open for shared reading.
    $fs = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite')
    try { $r = [IO.StreamReader]::new($fs); @(($r.ReadToEnd() -split "`r?`n") | Where-Object { $_ }) } finally { $fs.Dispose() }
}

# The lines of a log that match, waiting until there are at least $count of them or the time is up.
function Wait-Lines([string]$path, [string]$regex, [int]$count = 1, [double]$seconds = 5) {
    $until = (Get-Date).AddSeconds($seconds)
    do {
        $m = @(Read-Log $path | Where-Object { $_ -match $regex })
        if ($m.Count -ge $count) { return $m }
        Start-Sleep -Milliseconds 100
    } while ((Get-Date) -lt $until)
    $m
}

function Get-Windows([int]$processId) {
    $found = [System.Collections.Generic.List[object]]::new()
    $cb = [E2E.Win+EnumProc] {
        param($h, $l)
        $owner = 0
        [void][E2E.Win]::GetWindowThreadProcessId($h, [ref]$owner)
        if ($owner -eq $processId) {
            $t = [Text.StringBuilder]::new(256); $c = [Text.StringBuilder]::new(256)
            [void][E2E.Win]::GetWindowTextW($h, $t, 256); [void][E2E.Win]::GetClassNameW($h, $c, 256)
            $found.Add([pscustomobject]@{ Hwnd = $h; Title = $t.ToString(); Class = $c.ToString(); Visible = [E2E.Win]::IsWindowVisible($h) })
        }
        $true
    }
    [void][E2E.Win]::EnumWindows($cb, [IntPtr]::Zero)
    $found
}

# The "already running" box: a visible dialog titled Display Switch, owned by that process.
function Wait-Box([int]$processId, [double]$seconds = 5) {
    $until = (Get-Date).AddSeconds($seconds)
    do {
        $w = Get-Windows $processId | Where-Object { $_.Visible -and $_.Title -eq 'Display Switch' -and $_.Class -eq '#32770' }
        if ($w) { return $w }
        Start-Sleep -Milliseconds 100
    } while ((Get-Date) -lt $until)
    $null
}

# Asks the Rust build to exit as its Exit item does: WM_CLOSE to its tray window.
function Close-Rust([System.Diagnostics.Process]$p, [int]$ms = 2000) {
    $w = Get-Windows $p.Id | Where-Object { $_.Class -eq 'HdrSwitch.Tray' } | Select-Object -First 1
    if (-not $w) { return $false }
    [void][E2E.Win]::PostMessageW($w.Hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
    $p.WaitForExit($ms)
}

function Stop-Hard($p) { if ($p -and -not $p.HasExited) { try { $p.Kill(); [void]$p.WaitForExit(5000) } catch {} } }

function Stop-AllCopies { Get-Process HdrSwitch -ErrorAction SilentlyContinue | ForEach-Object { try { $_.Kill(); [void]$_.WaitForExit(5000) } catch {} } }

function Save-Results([string]$name) {
    $Results | ForEach-Object { "{0}`t{1}`t{2}`t{3}" -f $(if ($_.Ok) { 'ok' } else { 'FAIL' }), $_.Id, $_.What, $_.Evidence } | Set-Content (Join-Path $Out "$name.tsv") -Encoding utf8
}

# A stand-in game: a windowless exe that sleeps for the seconds given as its argument. Built once with the C#
# compiler that ships with PowerShell; named as the benchmark's dummy game.
function Get-DummyGame {
    $exe = Join-Path $Out 'dsbench-game.exe'
    if (-not (Test-Path $exe)) {
        # The C# compiler that ships with Windows, as build.cmd uses (PowerShell 7's Add-Type cannot write an exe).
        $src = Join-Path $Out 'dsbench-game.cs'
        'public static class G { public static void Main(string[] a) { System.Threading.Thread.Sleep(1000 * (a.Length > 0 ? int.Parse(a[0]) : 5)); } }' | Set-Content $src -Encoding ascii
        & "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe /optimize+ "/out:$exe" $src | Out-Null
        if (-not (Test-Path $exe)) { throw 'the stand-in game could not be built' }
    }
    $exe
}

# What a log says, without what differs from run to run: each line as its name, its keys in order and its outcome,
# with numbers masked. Two builds that decide the same things in the same order give the same list.
function Get-Shape([string[]]$lines, [string[]]$dropNames = @()) {
    foreach ($l in $lines) {
        if ($l -notmatch '^\S+ \S+ (\S+)(.*)$') { continue }
        $name = $Matches[1]; $rest = $Matches[2]
        if ($dropNames -contains $name) { continue }
        $outcome = ''
        $i = $rest.IndexOf(' -> ')
        if ($i -ge 0) { $outcome = ' -> ' + ($rest.Substring($i + 4) -replace '\d+', 'N'); $rest = $rest.Substring(0, $i) }
        $keys = [regex]::Matches($rest, '(?:^| )([A-Za-z][A-Za-z0-9]*)=(?:"[^"]*"|\S*)') | ForEach-Object { $_.Groups[1].Value }
        "$name [$($keys -join ' ')]$outcome"
    }
}

function Get-Time([string]$line) { [datetime]::ParseExact($line.Substring(0, 23), 'yyyy-MM-dd HH:mm:ss.fff', $null) }

function Start-Game([int]$seconds) { $g = Start-Process (Get-DummyGame) -ArgumentList $seconds -PassThru; $null = $g.Handle; $g }
function Post-Tray([System.Diagnostics.Process]$p, [uint32]$msg, [int]$w = 0, [int]$l = 0) {
    $t = Get-Windows $p.Id | Where-Object { $_.Class -eq 'HdrSwitch.Tray' } | Select-Object -First 1
    [void][E2E.Win]::PostMessageW($t.Hwnd, $msg, [IntPtr]$w, [IntPtr]$l)
}
function Stop-Games { Get-Process dsbench-game -ErrorAction SilentlyContinue | ForEach-Object { try { $_.Kill(); [void]$_.WaitForExit(3000) } catch {} } }
