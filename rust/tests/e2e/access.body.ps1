# UI slice u4, what a screen reader gets: the body, run by s12-access.ps1 in a process of its own with a time limit
# (a call into another process's window can wait for ever). Asks the flyout's window for its accessible object from
# this other process, as Narrator and NVDA do, and compares every answer with the flyout's own layout dump; listens
# for the events it raises; and holds the object while the flyout changes under it.
# How it sounds in Narrator or NVDA is the owner's to try.
. (Join-Path $PSScriptRoot 'lib.ps1'); . (Join-Path $PSScriptRoot 'flyout.lib.ps1')
trap { Write-Host "         ERROR: $_ $($_.ScriptStackTrace)"; Save-Results 'access'; exit 1 }
function Step([string]$what) { Write-Host "         .. $what" }
Add-Type -TypeDefinition @'
using System; using System.Collections.Concurrent; using System.Runtime.InteropServices; using System.Threading;
namespace E2E {
    // IAccessible, declared here so every call hands back its HRESULT instead of throwing.
    [ComImport, Guid("618736E0-3C3D-11CF-810C-00AA00389B71"), InterfaceType(ComInterfaceType.InterfaceIsDual)]
    public interface IAcc {
        [PreserveSig] int get_accParent([MarshalAs(UnmanagedType.IDispatch)] out object p);
        [PreserveSig] int get_accChildCount(out int n);
        [PreserveSig] int get_accChild([In, MarshalAs(UnmanagedType.Struct)] object id, [MarshalAs(UnmanagedType.IDispatch)] out object c);
        [PreserveSig] int get_accName([In, MarshalAs(UnmanagedType.Struct)] object id, [MarshalAs(UnmanagedType.BStr)] out string s);
        [PreserveSig] int get_accValue([In, MarshalAs(UnmanagedType.Struct)] object id, [MarshalAs(UnmanagedType.BStr)] out string s);
        [PreserveSig] int get_accDescription([In, MarshalAs(UnmanagedType.Struct)] object id, [MarshalAs(UnmanagedType.BStr)] out string s);
        [PreserveSig] int get_accRole([In, MarshalAs(UnmanagedType.Struct)] object id, [MarshalAs(UnmanagedType.Struct)] out object role);
        [PreserveSig] int get_accState([In, MarshalAs(UnmanagedType.Struct)] object id, [MarshalAs(UnmanagedType.Struct)] out object state);
        [PreserveSig] int get_accHelp([In, MarshalAs(UnmanagedType.Struct)] object id, [MarshalAs(UnmanagedType.BStr)] out string s);
        [PreserveSig] int get_accHelpTopic([MarshalAs(UnmanagedType.BStr)] out string file, [In, MarshalAs(UnmanagedType.Struct)] object id, out int topic);
        [PreserveSig] int get_accKeyboardShortcut([In, MarshalAs(UnmanagedType.Struct)] object id, [MarshalAs(UnmanagedType.BStr)] out string s);
        [PreserveSig] int get_accFocus([MarshalAs(UnmanagedType.Struct)] out object child);
        [PreserveSig] int get_accSelection([MarshalAs(UnmanagedType.Struct)] out object children);
        [PreserveSig] int get_accDefaultAction([In, MarshalAs(UnmanagedType.Struct)] object id, [MarshalAs(UnmanagedType.BStr)] out string s);
        [PreserveSig] int accSelect(int flags, [In, MarshalAs(UnmanagedType.Struct)] object id);
        [PreserveSig] int accLocation(out int left, out int top, out int width, out int height, [In, MarshalAs(UnmanagedType.Struct)] object id);
        [PreserveSig] int accNavigate(int dir, [In, MarshalAs(UnmanagedType.Struct)] object start, [MarshalAs(UnmanagedType.Struct)] out object end);
        [PreserveSig] int accHitTest(int x, int y, [MarshalAs(UnmanagedType.Struct)] out object child);
        [PreserveSig] int accDoDefaultAction([In, MarshalAs(UnmanagedType.Struct)] object id);
    }
    public static class Acc {
        [DllImport("oleacc.dll")] static extern int AccessibleObjectFromWindow(IntPtr hwnd, uint id, ref Guid iid, [MarshalAs(UnmanagedType.Interface)] out object acc);
        public static int Last;
        // The object stays in here: handed to PowerShell it comes back wrapped and no longer converts.
        static IAcc a;
        public static bool From(IntPtr hwnd) {
            Guid iid = new Guid("618736E0-3C3D-11CF-810C-00AA00389B71"); object o;
            Last = AccessibleObjectFromWindow(hwnd, 0xFFFFFFFC, ref iid, out o);   // OBJID_CLIENT
            a = Last == 0 ? o as IAcc : null; return a != null;
        }
        // One child's answers as "hresult|value" strings; nothing here throws.
        public static string[] Child(int id) {
            string name, value, desc, action; object role, state; int l, t, w, h;
            int h1 = a.get_accName(id, out name), h2 = a.get_accRole(id, out role), h3 = a.get_accState(id, out state);
            int h4 = a.get_accValue(id, out value), h5 = a.get_accDefaultAction(id, out action), h6 = a.accLocation(out l, out t, out w, out h, id);
            int h7 = a.get_accDescription(id, out desc);
            return new[] { H(h1) + "|" + name, H(h2) + "|" + role, H(h3) + "|" + state, H(h4) + "|" + value, H(h5) + "|" + action, H(h6) + "|" + l + "," + t + "," + w + "," + h, H(h7) + "|" + desc };
        }
        public static string H(int hr) { return hr == 0 ? "ok" : "0x" + hr.ToString("X8"); }
        public static string Hit(int x, int y) { object c; int hr = a.accHitTest(x, y, out c); return H(hr) + "|" + (c is int ? c.ToString() : c == null ? "nothing" : "object"); }
        public static string Focus() { object c; int hr = a.get_accFocus(out c); return H(hr) + "|" + (c is int ? c.ToString() : c == null ? "nothing" : "object"); }
        public static string Count() { int n; int hr = a.get_accChildCount(out n); return H(hr) + "|" + n; }
        public static string Do(int id) { return H(a.accDoDefaultAction(id)); }
        public static string GetChild(int id) { object c; int hr = a.get_accChild(id, out c); return H(hr) + "|" + (c == null ? "nothing" : "object"); }
    }
    // The events one process raises, heard as a screen reader hears them: an out-of-context hook on a thread of its
    // own that pumps messages.
    public static class Events {
        delegate void Proc(IntPtr hook, uint ev, IntPtr hwnd, int obj, int child, uint thread, uint time);
        [DllImport("user32.dll")] static extern IntPtr SetWinEventHook(uint min, uint max, IntPtr mod, Proc cb, uint pid, uint thread, uint flags);
        [DllImport("user32.dll")] static extern bool UnhookWinEvent(IntPtr hook);
        [DllImport("user32.dll")] static extern int GetMessageW(out MSG m, IntPtr hwnd, uint lo, uint hi);
        [DllImport("user32.dll")] static extern bool PostThreadMessageW(uint thread, uint msg, IntPtr w, IntPtr l);
        [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
        [StructLayout(LayoutKind.Sequential)] struct MSG { public IntPtr hwnd; public uint msg; public IntPtr w, l; public uint time; public int x, y; }
        public static readonly ConcurrentQueue<string> Heard = new ConcurrentQueue<string>();
        static Proc keep; static uint thread; static Thread worker;
        public static void Listen(uint pid) {
            var ready = new ManualResetEvent(false);
            worker = new Thread(() => {
                thread = GetCurrentThreadId();
                keep = (hook, ev, hwnd, obj, child, t, time) => Heard.Enqueue(ev.ToString("X4") + " " + obj + " " + child);
                IntPtr h = SetWinEventHook(0x8000, 0x8012, IntPtr.Zero, keep, pid, 0, 0);   // EVENT_OBJECT_*; WINEVENT_OUTOFCONTEXT
                ready.Set(); MSG m; while (GetMessageW(out m, IntPtr.Zero, 0, 0) > 0) { }
                UnhookWinEvent(h);
            });
            worker.IsBackground = true; worker.Start(); ready.WaitOne(3000);
        }
        public static void Stop() { if (worker != null) { PostThreadMessageW(thread, 0x0012, IntPtr.Zero, IntPtr.Zero); worker.Join(2000); worker = null; } }
        public static string[] Take() { var l = new System.Collections.Generic.List<string>(); string s; while (Heard.TryDequeue(out s)) l.Add(s); return l.ToArray(); }
    }
}
'@

# The dump's told lines: column 9 is the child id a screen reader uses ("-" for what it is not told about).
function Told { $f = "$($Sample.Trace).items"; if (-not (Test-Path $f)) { return @() }
    @(Get-Content $f | ForEach-Object { $c = $_ -split "`t"; if ($c.Count -ge 9 -and $c[8] -ne '-') { [pscustomobject]@{ Id = [int]$c[8]; Key = $c[0]; X = [int]$c[1]; Y = [int]$c[2]; W = [int]$c[3]; H = [int]$c[4]; Role = $c[5]; Name = $c[6]; In = $c[7] -eq 'in' } } } | Sort-Object Id) }
$msaa = @{ button = 0x2B; tab = 0x25; text = 0x29; check = 0x2C; radio = 0x2D; edit = 0x2A; slider = 0x33 }
function Val([string]$s) { ($s -split '\|', 2)[1] }
function Num([string]$s) { $v = Val $s; if ($v -match '^-?\d+$') { [int]$v } else { 0 } }   # a refused call has no number
# Every told item against what the accessible object says about that child id. Returns the differences.
function Compare-View([string]$view) {
    $told = Told; $wr = [E2E.Rect+R]::new(); [void][E2E.Rect]::GetWindowRect((Flyout-Window).Hwnd, [ref]$wr); $bad = @(); $lines = @()
    foreach ($t in $told) {
        $c = [E2E.Acc]::Child($t.Id); $state = (Num $c[2]); $off = ($state -band 0x10000) -ne 0
        $lines += "            $($t.Id) $($t.Key): name '$(Val $c[0])' role 0x$('{0:X}' -f (Num $c[1])) state 0x$('{0:X}' -f $state) value '$(Val $c[3])' action '$(Val $c[4])' at $(Val $c[5])"
        if ((Val $c[0]) -ne $t.Name) { $bad += "$view $($t.Key): name '$(Val $c[0])', dump '$($t.Name)'" }
        if ((Num $c[1]) -ne $msaa[$t.Role]) { $bad += "$view $($t.Key): role $(Val $c[1]), dump $($t.Role)" }
        if ((Val $c[5]) -ne "$($wr.L + $t.X),$($wr.T + $t.Y),$($t.W),$($t.H)" -and $t.In) { $bad += "$view $($t.Key): at $(Val $c[5]), dump $($wr.L + $t.X),$($wr.T + $t.Y),$($t.W),$($t.H)" }
        if ($off -eq $t.In) { $bad += "$view $($t.Key): offscreen bit $off, dump in=$($t.In)" }
        if ($t.Role -eq 'text' -and (Val $c[4])) { $bad += "$view $($t.Key): a text with an action '$(Val $c[4])'" }
        if ($t.Role -ne 'text' -and -not (Val $c[4]) -and -not ($state -band 1)) { $bad += "$view $($t.Key): a control with no default action" }
        if ($c -match '^0x') { $bad += "$view $($t.Key): $($c -join ' ; ')" }
    }
    Write-Host "         -- $view, as the accessible object tells it ($($told.Count) children)"; $lines | ForEach-Object { Write-Host $_ }
    [pscustomobject]@{ Bad = $bad; Count = $told.Count }
}
function Hit-All() { $wr = [E2E.Rect+R]::new(); [void][E2E.Rect]::GetWindowRect((Flyout-Window).Hwnd, [ref]$wr); $bad = @(); $all = Told
    foreach ($t in ($all | Where-Object In)) { $x = $t.X + [int]($t.W / 2); $y = $t.Y + [int]($t.H / 2)
        # A later told item over the same point wins (a switch inside its row), as in the C# hit test.
        $want = ($all | Where-Object { $_.In -and $x -ge $_.X -and $x -lt $_.X + $_.W -and $y -ge $_.Y -and $y -lt $_.Y + $_.H } | Select-Object -Last 1).Id
        $got = [E2E.Acc]::Hit($wr.L + $x, $wr.T + $y); if ($got -ne "ok|$want") { $bad += "$($t.Key) ($($t.Id)): hit test gave $got, expected $want" } }
    $bad }

[void][E2E.Rect]::SetCursorPos(200, 200)
$s = Start-Sample 'running' @('--stay'); Start-Sleep -Milliseconds 900
$w = Flyout-Window; [E2E.Events]::Listen([uint32]$s.P.Id)
$acc = [E2E.Acc]::From($w.Hwnd)
if (-not $acc) { Check 'u4.1a' $false 'the flyout hands a screen reader its accessible object' "AccessibleObjectFromWindow: $([E2E.Acc]::H([E2E.Acc]::Last))"; [E2E.Events]::Stop(); End-Sample; Save-Results 'access'; return }
Step 'the object is here; asking about the panel'
$root = [E2E.Acc]::Child(0)
Check 'u4.1a' ((Val $root[0]) -eq 'Display Switch' -and (Num $root[1]) -eq 0x12) 'the flyout hands a screen reader its accessible object: a dialog named Display Switch' "name '$(Val $root[0])', role $(Val $root[1]), state 0x$('{0:X}' -f (Num $root[2])), at $(Val $root[5]); the object for child 0: $([E2E.Acc]::GetChild(0)); for child 1: $([E2E.Acc]::GetChild(1))"

# --- 1-3. Every control and text on each tab: order, name, role, place, hit test -----------------------------------------
Step 'every child on three tabs'
$views = @(); $bad = @(); $hits = @()
$v = Compare-View 'live'; $bad += $v.Bad; $hits += Hit-All; $views += "live $([E2E.Acc]::Count()) (dump $($v.Count))"; $okCount = [E2E.Acc]::Count() -eq "ok|$($v.Count)"
[void](Click (Find-Item 'tab:settings')); $v = Compare-View 'settings'; $bad += $v.Bad; $hits += Hit-All; $views += "settings $([E2E.Acc]::Count()) (dump $($v.Count))"; $okCount = $okCount -and [E2E.Acc]::Count() -eq "ok|$($v.Count)"
[void](Click (Find-Item 'tab:games')); $v = Compare-View 'games'; $bad += $v.Bad; $hits += Hit-All; $views += "games $([E2E.Acc]::Count()) (dump $($v.Count))"; $okCount = $okCount -and [E2E.Acc]::Count() -eq "ok|$($v.Count)"
$offscreen = @(Told | Where-Object { -not $_.In }).Count
Check 'u4.1b' ($okCount -and $v.Count -gt 3) 'it has one child for every control and text the flyout tells, on each tab' ($views -join '; ')
Check 'u4.2' ($bad.Count -eq 0) 'each child has the name, role and place of the item in the layout; texts have no action, controls have one; rows scrolled out say offscreen' $(if ($bad.Count) { ($bad | Select-Object -First 12) -join ' ## ' } else { "no difference on three tabs; rows out of view on Games: $offscreen" })
Check 'u4.3' ($hits.Count -eq 0) 'a hit test at the middle of each child in view gives that child' $(($hits | Select-Object -First 8) -join ' ## ')
# The chosen tab says selected; a game's switch says checked or not, and its search box holds what was typed.
$tabs = Told | Where-Object Role -eq 'tab' | ForEach-Object { "$($_.Key)=0x$('{0:X}' -f (Num ([E2E.Acc]::Child($_.Id)[2])))" }
$sel = @(Told | Where-Object Role -eq 'tab' | Where-Object { (Num ([E2E.Acc]::Child($_.Id)[2])) -band 2 })
foreach ($ch in 'c', 'y') { Post 0x0102 ([int][char]$ch) 0; Start-Sleep -Milliseconds 250 }
$edit = Told | Where-Object Role -eq 'edit' | Select-Object -First 1; $typed = if ($edit) { Val ([E2E.Acc]::Child($edit.Id)[3]) }
Check 'u4.2b' ($sel.Count -eq 1 -and $sel[0].Key -eq 'tab:games' -and $typed -eq 'cy') 'the chosen tab says selected, and the search box''s value is what was typed' "tab states: $($tabs -join ', '); search value: '$typed'"
Key 0x1B

Step 'focus'
# --- 4. The keyboard focus ------------------------------------------------------------------------------------------------
[void][E2E.Events]::Take(); $n = (Trace-Lines).Count; Key 0x09; Key 0x09; Start-Sleep -Milliseconds 300; $after = New-Lines $n; $heard = [E2E.Events]::Take()
$ev = @($after | Where-Object { $_ -match '^event EVENT_OBJECT_FOCUS (\d+) ' }); $lastId = if ($ev.Count) { [int](($ev[-1] -split ' ')[2]) } else { -1 }
$focusEvents = @($heard | Where-Object { $_ -match '^8005 -4 ' }); $now = [E2E.Acc]::Focus()
$st = if ($lastId -gt 0) { (Num ([E2E.Acc]::Child($lastId)[2])) } else { 0 }
Check 'u4.4' ($ev.Count -eq 2 -and $focusEvents.Count -ge 2 -and $focusEvents[-1] -eq "8005 -4 $lastId" -and $now -eq "ok|$lastId" -and ($st -band 4)) 'each Tab raises a focus event for the child that took the focus, and the object names it as the focused child' "trace: $($ev -join ' | '); heard by a hook in this process: $($heard -join ', '); focused child: $now; its state 0x$('{0:X}' -f $st)"

Step 'actions'
# --- 5-6. A switch flipped, and a screen reader's own "press" ---------------------------------------------------------------
[void](Click (Find-Item 'tab:settings')); $sw1 = Told | Where-Object { $_.Role -eq 'check' -and $_.Name -match '^SDR while recording' } | Select-Object -First 1
if ($sw1) {
    $before = (Num ([E2E.Acc]::Child($sw1.Id)[2])); [void][E2E.Events]::Take(); $n = (Trace-Lines).Count
    $hr = [E2E.Acc]::Do($sw1.Id); Start-Sleep -Milliseconds 600; $after = New-Lines $n; $heard = [E2E.Events]::Take()
    $sw2 = Told | Where-Object { $_.Key -eq $sw1.Key } | Select-Object -First 1; $then = (Num ([E2E.Acc]::Child($sw2.Id)[2]))
    Check 'u4.6a' ($hr -eq 'ok' -and ($after -match '^sent SetSdrWhileRecording\((true|false)\)$')) 'the default action on a switch does what a click does' "accDoDefaultAction: $hr; $($after -join ' | ')"
    Write-Host "         its state: 0x$('{0:X}' -f $before) -> 0x$('{0:X}' -f $then) (the sample's made-up engine may not flip it); events heard: $($heard -join ', ')"
} else { Check 'u4.6a' $false 'the default action on a switch does what a click does' 'no "SDR while recording" switch among the told items' }
# With the focus on the switch, Space flips it and the change is announced (the C# announces the focused item only).
$guard = 0; do { Key 0x09; $guard++ } while ((Val ([E2E.Acc]::Focus())) -ne "$((Told | Where-Object { $_.Name -match '^Start with Windows' } | Select-Object -First 1).Id)" -and $guard -lt 40)
$f = (Num ([E2E.Acc]::Focus())); $before = (Num ([E2E.Acc]::Child($f)[2])); [void][E2E.Events]::Take(); $n = (Trace-Lines).Count
Key 0x20; Start-Sleep -Milliseconds 500; $after = New-Lines $n; $heard = [E2E.Events]::Take(); $then = (Num ([E2E.Acc]::Child($f)[2]))
Check 'u4.5' (($after -match '^sent SetStartWithWindows') -and ((($before -bxor $then) -band 0x10) -eq 0 -or ($heard -contains "800A -4 $f"))) 'Space on the focused switch sends its command; when its checked state changes, a state-change event is raised for it' "focused child $f after $guard Tabs; state 0x$('{0:X}' -f $before) -> 0x$('{0:X}' -f $then); trace: $($after -join ' | '); heard: $($heard -join ', ')"
[void](Click (Find-Item 'tab:live')); $pause = Told | Where-Object { $_.Name -match '^Pause' -and $_.Role -eq 'button' } | Select-Object -First 1
$n = (Trace-Lines).Count; $hr = if ($pause) { [E2E.Acc]::Do($pause.Id) } else { 'no Pause button told' }; Start-Sleep -Milliseconds 600; $after = New-Lines $n
Check 'u4.6b' ($hr -eq 'ok' -and ($after -contains 'sent SetPaused(true)')) 'the default action on Pause sends SetPaused(true)' "accDoDefaultAction($($pause.Id)): $hr; $($after -join ' | ')"

Step 'held across changes'
# --- 7. A screen reader that holds on while the flyout changes ----------------------------------------------------------------
$sync = [E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestSync'); $toggle = [E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestToggle')
$many = (Num ([E2E.Acc]::Count())); Post $sync 5 0; Start-Sleep -Milliseconds 600; $fewer = (Num ([E2E.Acc]::Count()))
$gone = [E2E.Acc]::Child(500); $neg = [E2E.Acc]::Child(-3)
Post $toggle 0 0; Start-Sleep -Milliseconds 900; $hidden = [E2E.Acc]::Child(1); $doHidden = [E2E.Acc]::Do(1); Start-Sleep -Milliseconds 300
$s.P.Refresh()
Check 'u4.7a' (-not $s.P.HasExited -and $gone[0] -eq '0x80070057|' -and $neg[0] -eq '0x80070057|') 'a child id that no longer exists is refused (E_INVALIDARG), and the app carries on, also when asked while hidden' "children: $many while a game runs, $fewer idle; id 500: $($gone[0]) ; id -3: $($neg[0]); child 1 while hidden: $($hidden[0]) ; action while hidden: $doHidden; running: $(-not $s.P.HasExited)"
Post $toggle 0 0; Start-Sleep -Milliseconds 900
Step 'a panic inside'
# A panic inside the accessible object.
$err = Join-Path $s.Dir 'error.log'; $had = if (Test-Path $err) { (Get-Content $err).Count } else { 0 }
Post ([E2E.Win]::RegisterWindowMessageW('HdrSwitch.TestPanic')) 2 0; Start-Sleep -Milliseconds 400
$first = [E2E.Acc]::Child(1); Start-Sleep -Milliseconds 300; $second = [E2E.Acc]::Child(1); $s.P.Refresh()
$errText = if (Test-Path $err) { (@(Get-Content $err) | Select-Object -Skip $had | Select-Object -First 3) -join ' / ' } else { '' }
Check 'u4.7b' (-not $s.P.HasExited -and $first[0] -eq '0x80004005|' -and $second[0] -match '^ok\|' -and $errText -match 'panic') 'a panic inside the accessible object is logged, that call fails (E_FAIL), the next one works and the app carries on' "the call: $($first[0]) ; the next: $($second[0]); running: $(-not $s.P.HasExited); error.log: $errText"

Step 'UI Automation'
# --- UI Automation, the way Narrator reads it (through Windows' own bridge) -------------------------------------------------------
# The native UI Automation client (what Narrator uses), declared by hand: only the slots used are named.
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
namespace E2E {
    [ComImport, Guid("30cbe57d-d9d0-452a-ab13-7ac5ac4825ee"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUia { void _1(); void _2(); void _3(); [PreserveSig] int ElementFromHandle(IntPtr hwnd, out IUiaEl el);
        void _5(); void _6(); void _7(); void _8(); void _9(); void _10(); void _11(); void _12(); void _13(); void _14(); void _15(); void _16(); void _17(); void _18();
        [PreserveSig] int CreateTrueCondition([MarshalAs(UnmanagedType.IUnknown)] out object cond); }
    [ComImport, Guid("d22108aa-8ac5-49a5-837b-37bbb3d7591e"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUiaEl { void _1(); void _2(); void _3(); [PreserveSig] int FindAll(int scope, [MarshalAs(UnmanagedType.IUnknown)] object cond, out IUiaArr found);
        void _5(); void _6(); void _7(); [PreserveSig] int GetCurrentPropertyValue(int id, [MarshalAs(UnmanagedType.Struct)] out object v); }
    [ComImport, Guid("14314595-b4bc-4055-95f2-58f2e42c9855"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUiaArr { [PreserveSig] int get_Length(out int n); [PreserveSig] int GetElement(int i, out IUiaEl el); }
    public static class Uia {
        static string P(IUiaEl e, int id) { object v; return e.GetCurrentPropertyValue(id, out v) == 0 && v != null ? v.ToString() : ""; }
        // The window's element and its descendants as "control type id:name"; first entry describes the root and its providers.
        public static string[] Tree(IntPtr hwnd) {
            var l = new System.Collections.Generic.List<string>();
            var u = (IUia)Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("ff48dba4-60ef-4201-aa87-54103eef594e")));
            IUiaEl root; int hr = u.ElementFromHandle(hwnd, out root); if (hr != 0 || root == null) { l.Add("ElementFromHandle 0x" + hr.ToString("X8")); return l.ToArray(); }
            l.Add(P(root, 30003) + ":" + P(root, 30005) + " [" + P(root, 30107) + "]");
            object cond; u.CreateTrueCondition(out cond); IUiaArr found; hr = root.FindAll(4, cond, out found); if (hr != 0 || found == null) { l.Add("FindAll 0x" + hr.ToString("X8")); return l.ToArray(); }
            int n; found.get_Length(out n); for (int i = 0; i < n; i++) { IUiaEl e; if (found.GetElement(i, out e) == 0 && e != null) l.Add(P(e, 30003) + ":" + P(e, 30005)); }
            return l.ToArray();
        }
    }
}
'@
$toldNow = @(Told); $tree = @([E2E.Uia]::Tree((Flyout-Window).Hwnd)); $kids = @($tree | Select-Object -Skip 1)
$missing = @($toldNow | Where-Object { $n = $_.Name; -not ($kids | Where-Object { ($_ -split ':', 2)[1] -eq $n }) } | ForEach-Object { $_.Name })
Check 'u4.8' ($tree.Count -gt 0 -and $tree[0] -match ':Display Switch ' -and $toldNow.Count -gt 0 -and $missing.Count -eq 0) 'UI Automation, which Narrator uses, finds every control and text by name through Windows'' bridge' "root $($tree[0]); $($kids.Count) elements for $($toldNow.Count) told items: $(($kids | Select-Object -First 16) -join ' | ')$(if ($missing.Count) { ' ## not found: ' + ($missing -join ', ') })"
try {
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    $el = [Windows.Automation.AutomationElement]::FromHandle((Flyout-Window).Hwnd)
    $old = $el.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
    Write-Host "         (the older managed UI Automation client, not what Narrator uses: $($old.Count) elements)"
} catch { Write-Host "         (the older managed UI Automation client: $_)" }
Step 'the process ends'
# The process goes away while the object is held: the caller gets an error, nothing else.
Copy-Item $s.Trace (Join-Path $Out 's12.trace.txt') -ErrorAction SilentlyContinue
End-Sample; Start-Sleep -Milliseconds 300; $dead = [E2E.Acc]::Count()
Write-Host "         after the flyout's process ended, the held object answers: $dead"
[E2E.Events]::Stop()
Save-Results 'access'
