//! Finding a game quickly: the list of running programs, asked of Windows directly and compared with the game list
//! four times a second while no game runs; how old a program is when it is found; waiting for it to close; and the
//! screen its window is on. The rules are plain functions; what asks Windows is at the end.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::games::lowered;

/// No game runs yet: look for one four times a second.
pub const FAST_SCAN_MS: u32 = 250;
pub const SCAN_MS: u32 = 1000;
/// A game older than this when the switch came may have missed it.
pub const LATE_MS: i64 = 2000;

/// Milliseconds between two looks at the process list: four a second while a game is on the lists and none is
/// running, so a game not started through Steam is caught sooner; once a second otherwise.
pub fn scan_interval(games_on_lists: i32, games_running: i32, paused: bool) -> u32 {
    if games_on_lists > 0 && games_running <= 0 && !paused {
        FAST_SCAN_MS
    } else {
        SCAN_MS
    }
}

/// The once-a-second part of the scan is due (a timer tick may come a little early).
pub fn chores_due(now_ms: i64, last_ms: i64) -> bool {
    last_ms < 0 || now_ms - last_ms >= i64::from(SCAN_MS) - 50
}

/// A process's age in ms. real_seconds: from its start time, below 0 if Windows wouldn't say. absent_at_ms: when the
/// process list was last looked at without it in it, below 0 if it has been there since the first look. Then the
/// process is at most as old as the time since that look. -1: unknown.
pub fn age_ms(real_seconds: f64, now_ms: i64, absent_at_ms: i64) -> i64 {
    if real_seconds >= 0.0 {
        (real_seconds * 1000.0) as i64 // cut off, not rounded, as C#'s (long) does
    } else if absent_at_ms >= 0 {
        (now_ms - absent_at_ms).max(0)
    } else {
        -1
    }
}

/// Where `age_ms` has its answer from, for the log.
pub fn age_source(real_seconds: f64, absent_at_ms: i64) -> &'static str {
    if real_seconds >= 0.0 {
        "start-time"
    } else if absent_at_ms >= 0 {
        "first-seen(at-most)"
    } else {
        "none(running-before-the-first-look)"
    }
}

pub fn age_text(age_ms: i64) -> String {
    if age_ms < 0 {
        "unknown".to_string()
    } else {
        age_ms.to_string()
    }
}

/// The switch may have come too late for the game to see it: it had been running for more than LATE_MS, or for
/// nobody knows how long. Not when Steam's Play had switched before the game started.
pub fn late(age_ms: i64, prelaunched: bool) -> bool {
    !prelaunched && !(0..=LATE_MS).contains(&age_ms)
}

/// Whether a process of the game showing up is a new start of it: not when Steam's Play already counted as the
/// start (the switch and its notices came then), and not a second process of a game that is running.
pub fn new_launch(steam_started_it: bool, others_running: i32) -> bool {
    !steam_started_it && others_running <= 0
}

// ---- the process list ----
//
// The direct way: NtQuerySystemInformation(SystemProcessInformation), which is what a Toolhelp snapshot is made from
// (and what .NET's Process.GetProcesses asks). It fills one buffer with every process, in a single call; Toolhelp
// copies that into a section and then maps and unmaps it for every process read from it. The buffer is kept between
// looks, and so is each process's name: a process is known by its id and the time it started, so a look makes a
// string only for a process that is new.

/// The running programs, and what is kept between two looks at them.
pub struct Procs {
    /// (process id, name as the lists hold it), as the last look found them.
    pub list: Vec<(u32, Rc<str>)>,
    /// What Windows fills in. 64-bit words: the records in it hold 64-bit numbers.
    buf: Vec<u64>,
    known: HashMap<u32, Known>,
    /// "Game.exe" in UTF-16 → "game", so a look doesn't cut and lower-case a name it has seen before.
    names: HashMap<Vec<u16>, Rc<str>>,
    look: u32,
    /// Windows gives the list directly. False once it didn't: the Toolhelp snapshot from then on.
    direct: bool,
}

struct Known {
    created: u64,
    name: Rc<str>,
    seen: u32,
}

// SYSTEM_PROCESS_INFORMATION: NextEntryOffset at 0, CreateTime at 0x20, then ImageName, a UNICODE_STRING (its length
// in bytes, and after the pointer-aligned gap its buffer), BasePriority in a pointer-sized slot, and
// UniqueProcessId. The same on 32-bit and 64-bit Windows, with the pointer's size.
const POINTER: usize = size_of::<usize>();
const OFF_CREATED: usize = 0x20;
const OFF_NAME_LENGTH: usize = 0x38;
const OFF_NAME_BUFFER: usize = 0x38 + POINTER;
const OFF_PID: usize = 0x38 + 3 * POINTER;
const MIN_ENTRY: usize = 0x38 + 4 * POINTER;

/// A number of 2, 4 or 8 bytes at a byte offset of the buffer. None outside it, or across two of its words (no
/// field of a record lies like that).
fn field(buf: &[u64], at: usize, bytes: usize) -> Option<u64> {
    let (word, shift) = (*buf.get(at / 8)?, at % 8);
    match bytes {
        8 if shift == 0 => Some(word),
        2 | 4 if shift + bytes <= 8 => Some((word >> (shift * 8)) & ((1 << (bytes * 8)) - 1)),
        _ => None,
    }
}

impl Procs {
    pub fn new() -> Procs {
        Procs {
            list: Vec::with_capacity(512),
            buf: Vec::new(),
            known: HashMap::new(),
            names: HashMap::new(),
            look: 0,
            direct: true,
        }
    }

    /// Reads the buffer Windows filled into `list`. `base`: the address Windows was given for the buffer, which
    /// the names in it point into. False, with nothing in `list`, if it doesn't read as a process list.
    fn read(&mut self, base: u64) -> bool {
        self.list.clear();
        self.look = self.look.wrapping_add(1);
        if self.read_records(base).is_none() {
            self.list.clear();
            return false;
        }
        if self.known.len() > self.list.len() + 256 {
            // Processes that have ended: forgotten in one go, now and then.
            let look = self.look;
            self.known.retain(|_, known| known.seen == look);
        }
        true
    }

    fn read_records(&mut self, base: u64) -> Option<()> {
        let mut at = 0;
        loop {
            if at + MIN_ENTRY > self.buf.len() * 8 {
                return None;
            }
            let next = field(&self.buf, at, 4)?;
            let created = field(&self.buf, at + OFF_CREATED, 8)?;
            let pid = field(&self.buf, at + OFF_PID, POINTER)? as u32;
            let name = match self.known.get_mut(&pid) {
                Some(known) if known.created == created => {
                    known.seen = self.look;
                    known.name.clone()
                }
                _ => {
                    let name = self.name_at(base, at, pid)?;
                    let known = Known {
                        created,
                        name: name.clone(),
                        seen: self.look,
                    };
                    self.known.insert(pid, known);
                    name
                }
            };
            self.list.push((pid, name));
            if next == 0 {
                return Some(());
            }
            if next > i32::MAX as u64 {
                return None;
            }
            at += next as usize;
        }
    }

    /// The name of the record at `at`, which Windows keeps elsewhere in the same buffer.
    fn name_at(&mut self, base: u64, at: usize, pid: u32) -> Option<Rc<str>> {
        let bytes = field(&self.buf, at + OFF_NAME_LENGTH, 2)? as usize;
        let pointer = field(&self.buf, at + OFF_NAME_BUFFER, POINTER)?;
        let units: Vec<u16> = if bytes > 0 && pointer != 0 {
            let from = pointer.checked_sub(base)? as usize;
            let unit = |i| field(&self.buf, from + 2 * i, 2).map(|unit| unit as u16);
            (0..bytes / 2).map(unit).collect::<Option<_>>()?
        } else if pid == 0 {
            "[System Process]".encode_utf16().collect() // the idle process has no name; Toolhelp calls it this
        } else {
            Vec::new()
        };
        Some(self.name(&units))
    }

    /// "Game.exe" → "game", remembered.
    fn name(&mut self, units: &[u16]) -> Rc<str> {
        if let Some(name) = self.names.get(units) {
            return name.clone();
        }
        if self.names.len() > 4096 {
            self.names.clear();
        }
        let name: Rc<str> = lowered(&String::from_utf16_lossy(units)).into();
        self.names.insert(units.to_vec(), name.clone());
        name
    }
}

#[cfg(windows)]
pub use win::{age_seconds, watch_exit, window_screen, windowed_pids, Watch};

#[cfg(windows)]
mod win {
    use std::collections::HashSet;
    use std::ffi::c_void;

    use super::Procs;
    use windows::core::BOOL;
    use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, RECT, STATUS_INFO_LENGTH_MISMATCH};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFOEXW, MONITOR_DEFAULTTONULL};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, RegisterWaitForSingleObject, UnregisterWait, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, WT_EXECUTEONLYONCE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GW_OWNER,
    };

    impl Procs {
        /// All running processes into `list`: a light look, kept cheap because it runs up to four times a second.
        /// Windows is asked for its process list directly; if it won't give it that way, the Toolhelp snapshot is
        /// used from then on.
        pub fn snapshot(&mut self) {
            if self.direct && self.snapshot_direct() {
                return;
            }
            self.direct = false;
            self.snapshot_toolhelp();
        }

        /// False if Windows didn't give the list this way (nothing is in `list` then).
        fn snapshot_direct(&mut self) -> bool {
            self.list.clear();
            for attempt in 0.. {
                if self.buf.is_empty() {
                    self.buf = vec![0; 512 * 1024 / 8];
                }
                let mut needed = 0u32;
                // SAFETY: the buffer is as many bytes as the call is told, aligned for the records Windows writes,
                // and outlives the call; `needed` is a plain number.
                let status = unsafe {
                    NtQuerySystemInformation(
                        SystemProcessInformation,
                        self.buf.as_mut_ptr().cast(),
                        (self.buf.len() * 8) as u32,
                        &mut needed,
                    )
                };
                if status.0 == 0 {
                    break;
                }
                if status != STATUS_INFO_LENGTH_MISMATCH || attempt >= 4 {
                    return false;
                }
                // More processes and threads than fit: what is needed now, and room for some more to start.
                let bytes = (self.buf.len() * 16).max(needed as usize + 64 * 1024);
                self.buf = vec![0; bytes.div_ceil(8)];
            }
            self.read(self.buf.as_ptr() as u64)
        }

        /// The process list from a Toolhelp snapshot: a section Windows fills, read one process per call.
        fn snapshot_toolhelp(&mut self) {
            self.list.clear();
            // SAFETY: plain arguments; the snapshot handle is closed below.
            let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
                return;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            // SAFETY: `entry` says its own size and outlives each call; the handle is the snapshot just made.
            let mut more = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
            while more {
                let exe = &entry.szExeFile;
                let name = self.name(&exe[..exe.iter().position(|&c| c == 0).unwrap_or(exe.len())]);
                self.list.push((entry.th32ProcessID, name));
                // SAFETY: as above.
                more = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
            }
            // SAFETY: the handle was made above and is closed once.
            let _ = unsafe { CloseHandle(snapshot) };
        }
    }

    /// A running game whose exit Windows tells the app about, until `stop`.
    pub struct Watch {
        process: HANDLE,
        wait: HANDLE,
    }

    /// Has Windows post `EXITED` with the process id to the UI thread when the process ends. None if Windows
    /// doesn't allow it (a game that runs as administrator or behind anti-cheat): its exit is then noticed by the
    /// once-a-second process scan.
    pub fn watch_exit(pid: u32) -> Option<Watch> {
        // SAFETY: plain arguments; the handle is closed in `stop`, or here if the wait can't be set up.
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok()?;
        let mut wait = HANDLE::default();
        // SAFETY: `exited` is a function for the life of the process, and its context is the process id itself,
        // not a pointer to anything.
        let registered = unsafe {
            RegisterWaitForSingleObject(
                &mut wait,
                process,
                Some(exited),
                Some(pid as usize as *const c_void),
                INFINITE,
                WT_EXECUTEONLYONCE,
            )
        };
        if registered.is_err() {
            // SAFETY: the handle opened above, closed once.
            let _ = unsafe { CloseHandle(process) };
            return None;
        }
        Some(Watch { process, wait })
    }

    /// On one of Windows' own threads: only passes the news on.
    unsafe extern "system" fn exited(context: *mut c_void, _timed_out: u8) {
        crate::tray::post(crate::tray::EXITED, context as isize);
    }

    impl Watch {
        pub fn stop(self) {
            // SAFETY: both handles came from `watch_exit` and are given up here, once (`self` is consumed).
            unsafe {
                let _ = UnregisterWait(self.wait);
                let _ = CloseHandle(self.process);
            }
        }
    }

    /// How long the process has been running, in seconds, or -1 if Windows won't say: a game that runs elevated or
    /// behind anti-cheat can't be opened. (0 would read as "just started".)
    // Why: the C# app asks .NET's Process.StartTime, which opens the process for limited information and reads
    // GetProcessTimes, so both builds can open the same processes and say the same "ageFrom".
    pub fn age_seconds(pid: u32) -> f64 {
        // SAFETY: plain arguments; the handle is closed below.
        let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
            return -1.0;
        };
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: four FILETIMEs for Windows to fill in; the handle is the one just opened, closed once.
        let (read, now) = unsafe {
            let read = GetProcessTimes(process, created, exited, kernel, user).is_ok();
            let _ = CloseHandle(process);
            (read, GetSystemTimeAsFileTime())
        };
        if !read {
            return -1.0;
        }
        let ticks = |t: FILETIME| (i64::from(t.dwHighDateTime) << 32) | i64::from(t.dwLowDateTime);
        ((ticks(now) - ticks(times[0])) as f64 / 1e7).max(0.0) // a tick is 100 ns
    }

    /// Calls `each` with every top-level window.
    fn each_window<F: FnMut(HWND)>(mut each: F) {
        unsafe extern "system" fn call<F: FnMut(HWND)>(window: HWND, each: LPARAM) -> BOOL {
            // SAFETY: `each` is the address of the closure below, which lives until EnumWindows returns.
            unsafe { (*(each.0 as *mut F))(window) };
            true.into()
        }
        // SAFETY: `call::<F>` reads its parameter as the `F` it is given here, on this thread, during this call.
        let _ = unsafe { EnumWindows(Some(call::<F>), LPARAM(&raw mut each as isize)) };
    }

    /// The screen (\\.\DISPLAY2) of a process's largest visible window, or None while it has none.
    pub fn window_screen(pid: u32) -> Option<String> {
        let (mut best, mut best_area) = (HWND::default(), 0i64);
        each_window(|window| {
            let (mut owner, mut rect) = (0u32, RECT::default());
            // SAFETY: `window` is the one Windows is listing; the out-values are plain and outlive the calls.
            let shown = unsafe {
                GetWindowThreadProcessId(window, Some(&mut owner));
                owner == pid && IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() && GetWindowRect(window, &mut rect).is_ok()
            };
            let (width, height) = (
                i64::from(rect.right) - i64::from(rect.left),
                i64::from(rect.bottom) - i64::from(rect.top),
            );
            // Not a splash's tiny helper.
            if shown && width >= 320 && height >= 200 && width * height > best_area {
                (best, best_area) = (window, width * height);
            }
        });
        if best.is_invalid() {
            return None;
        }
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` says its own size and is the longer form of the struct GetMonitorInfoW takes; a window
        // on no monitor gives a null monitor, which GetMonitorInfoW refuses.
        let found = unsafe { GetMonitorInfoW(MonitorFromWindow(best, MONITOR_DEFAULTTONULL), &mut info.monitorInfo) }.as_bool();
        let device = &info.szDevice;
        found.then(|| String::from_utf16_lossy(&device[..device.iter().position(|&c| c == 0).unwrap_or(device.len())]))
    }

    /// The processes with a main window: a visible top-level window that no other window owns, as .NET's
    /// Process.MainWindowHandle counts one, but found in one pass over the windows instead of one per process.
    pub fn windowed_pids() -> HashSet<u32> {
        let mut pids = HashSet::new();
        each_window(|window| {
            let mut owner = 0u32;
            // SAFETY: `window` is the one Windows is listing; `owner` is a plain number.
            let main = unsafe {
                IsWindowVisible(window).as_bool()
                    && GetWindow(window, GW_OWNER).is_err()
                    && GetWindowThreadProcessId(window, Some(&mut owner)) != 0
            };
            if main {
                pids.insert(owner);
            }
        });
        pids
    }

    /// The process list asked from Windows directly is the one a Toolhelp snapshot gives: the same ids under the
    /// same names. Programs start and end between the two looks, so a few may differ; this one is in both.
    #[test]
    fn process_list_matches_toolhelp() {
        let (mut direct, mut toolhelp) = (Procs::new(), Procs::new());
        assert!(direct.snapshot_direct(), "Windows gives the list directly");
        toolhelp.snapshot_toolhelp();
        assert!(toolhelp.list.len() > 10, "Toolhelp lists the processes ({})", toolhelp.list.len());
        let ids: HashSet<u32> = direct.list.iter().map(|p| p.0).collect();
        assert_eq!(direct.list.len(), ids.len(), "each id once");
        let set = |procs: &Procs| -> HashSet<String> { procs.list.iter().map(|(pid, name)| format!("{pid}:{name}")).collect() };
        let (a, b) = (set(&direct), set(&toolhelp));
        let differ: Vec<&String> = a.symmetric_difference(&b).collect();
        assert!(
            differ.len() <= 6,
            "the same processes under the same names; these differ: {differ:?}"
        );
        let name_of = |procs: &Procs, pid: u32| procs.list.iter().find(|p| p.0 == pid).map(|p| p.1.to_string());
        let me = std::process::id();
        assert!(name_of(&toolhelp, me).is_some(), "Toolhelp lists this process");
        assert_eq!(name_of(&toolhelp, me), name_of(&direct, me), "this process, under the same name");
        assert_eq!(
            name_of(&toolhelp, 0),
            name_of(&direct, 0),
            "the idle process, under Toolhelp's name for it"
        );
        assert_eq!(name_of(&toolhelp, 4), name_of(&direct, 4), "the System process");

        // The second look and every one after it: the names are known by then.
        assert!(direct.snapshot_direct());
        assert!(
            set(&direct).symmetric_difference(&a).count() <= 6,
            "the next look gives the same list"
        );
        direct.snapshot();
        assert!(
            direct.direct && direct.list.len() > 10,
            "and the scan's own call takes the direct way"
        );
    }
}

// ---- elsewhere than Windows: made-up programs, for the checks ----

#[cfg(not(windows))]
pub use sim::{age_seconds, watch_exit, window_screen, windowed_pids, Watch};

#[cfg(not(windows))]
pub mod sim {
    use std::cell::RefCell;
    use std::collections::HashSet;

    use super::Procs;
    use crate::games::lowered;

    /// A program a check says is running.
    #[derive(Clone, Default)]
    pub struct Program {
        pub pid: u32,
        pub exe: &'static str,
        /// Seconds since it started; below 0: Windows won't open it, so its age is unknown and its exit unwatched.
        pub age: f64,
        /// The screen its window is on.
        pub screen: Option<&'static str>,
    }

    thread_local! {
        /// Each check has its own: checks run on threads of their own.
        pub static RUNNING: RefCell<Vec<Program>> = RefCell::default();
    }

    fn program(pid: u32) -> Option<Program> {
        RUNNING.with_borrow(|running| running.iter().find(|p| p.pid == pid).cloned())
    }

    impl Procs {
        pub fn snapshot(&mut self) {
            self.list = RUNNING.with_borrow(|running| running.iter().map(|p| (p.pid, lowered(p.exe).into())).collect());
        }
    }

    pub struct Watch;

    impl Watch {
        pub fn stop(self) {}
    }

    pub fn watch_exit(pid: u32) -> Option<Watch> {
        program(pid).filter(|p| p.age >= 0.0).map(|_| Watch)
    }

    pub fn age_seconds(pid: u32) -> f64 {
        program(pid).map_or(-1.0, |p| p.age)
    }

    pub fn window_screen(pid: u32) -> Option<String> {
        program(pid)?.screen.map(str::to_string)
    }

    pub fn windowed_pids() -> HashSet<u32> {
        RUNNING.with_borrow(|running| running.iter().filter(|p| p.screen.is_some()).map(|p| p.pid).collect())
    }
}

/// The names of the programs with a window, from the list as it was last looked at: for "add a program".
pub fn windowed_names(list: &[(u32, Rc<str>)], windowed: &HashSet<u32>) -> Vec<String> {
    const SKIP: [&str; 10] = [
        "explorer",
        "hdrswitch",
        "applicationframehost",
        "textinputhost",
        "systemsettings",
        "shellexperiencehost",
        "searchhost",
        "startmenuexperiencehost",
        "lockapp",
        "notepad",
    ];
    let mut names: Vec<String> = list
        .iter()
        .filter(|(pid, name)| windowed.contains(pid) && !SKIP.contains(&&**name))
        .map(|(_, name)| name.to_string())
        .collect();
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop;

    #[test]
    fn scan_is_fast_only_while_no_game_runs() {
        assert_eq!(
            250,
            scan_interval(1, 0, false),
            "a game on the lists, none running: four looks a second"
        );
        assert_eq!(250, scan_interval(40, 0, false), "many games, none running");
        assert_eq!(1000, scan_interval(1, 1, false), "a game runs: once a second");
        assert_eq!(1000, scan_interval(40, 3, false), "games run");
        assert_eq!(
            1000,
            scan_interval(0, 0, false),
            "nothing on the lists: once a second (the scan itself does nothing then)"
        );
        assert_eq!(1000, scan_interval(5, 0, true), "paused: nothing would switch, once a second");
        assert_eq!(FAST_SCAN_MS, scan_interval(1, 0, false), "the fast rate is the constant");
        assert_eq!(SCAN_MS, scan_interval(1, 2, false), "the slow rate is the constant");
    }

    #[test]
    fn scan_chores_stay_once_a_second() {
        assert!(chores_due(0, -1), "never done: due");
        assert!(!chores_due(1250, 1000), "250 ms after the last time: not due");
        assert!(!chores_due(1750, 1000), "750 ms after: not due");
        assert!(chores_due(2000, 1000), "a second after: due");
        assert!(chores_due(1985, 1000), "a tick that came a little early still counts");
        let (mut done, mut last) = (0, -1);
        for t in (0..10000).step_by(250) {
            if chores_due(t, last) {
                done += 1;
                last = t;
            }
        }
        assert_eq!(10, done, "ten seconds of fast looks: ten rounds of chores");
    }

    #[test]
    fn age_uses_first_seen_when_the_start_time_is_unknown() {
        assert_eq!(3200, age_ms(3.2, 50000, 49900), "the start time, when Windows gives it");
        assert_eq!(0, age_ms(0.0, 50000, -1), "started this instant is an age of 0, not unknown");
        assert_eq!(
            250,
            age_ms(-1.0, 50000, 49750),
            "can't be opened, new since the last look: at most the time since that look"
        );
        assert_eq!(
            7000,
            age_ms(-1.0, 50000, 43000),
            "can't be opened, first seen 7 s ago (put on the list while running)"
        );
        assert_eq!(0, age_ms(-1.0, 100, 200), "never negative");
        assert_eq!(
            -1,
            age_ms(-1.0, 50000, -1),
            "can't be opened and there since the first look: unknown"
        );
        assert_eq!("unknown", age_text(-1), "unknown is written as a word");
        assert_eq!("0", age_text(0), "0 is a number: just started");
        assert_eq!("1234", age_text(1234), "a number otherwise");
        assert_eq!("start-time", age_source(1.5, 100), "source: the start time");
        assert_eq!("first-seen(at-most)", age_source(-1.0, 100), "source: first seen");
        assert_eq!("none(running-before-the-first-look)", age_source(-1.0, -1), "source: none");
    }

    #[test]
    fn late_is_said_after_two_seconds_or_an_unknown_time() {
        assert!(!late(0, false), "just started");
        assert!(!late(250, false), "found by the next fast look");
        assert!(!late(2000, false), "exactly two seconds: not yet");
        assert!(late(2001, false), "more than two seconds");
        assert!(late(3500, false), "3.5 s: was silent under the old 5 s rule");
        assert!(late(-1, false), "unknown age (running before the first look): possibly late");
        assert!(!late(60000, true), "Steam's Play switched before it started: never late");
        assert!(!late(-1, true), "pre-launched and unknown: not late");
        // An elevated game caught as it starts: no start time, but new since the last look.
        assert!(
            !late(age_ms(-1.0, 10250, 10000), false),
            "can't be opened, new since the look 250 ms ago: not late"
        );
        assert!(
            late(age_ms(-1.0, 20000, 10000), false),
            "can't be opened, on the lists only 10 s after it was first seen: late"
        );
    }

    #[test]
    fn notices_new_launch() {
        assert!(new_launch(false, 0), "a process appears, nothing of the game ran: a new start");
        assert!(!new_launch(true, 0), "Steam's Play was the start: its process isn't another");
        assert!(!new_launch(false, 1), "a second process of a running game");
    }

    // A game not started through Steam was found up to a second late; the fix looks four times a second, but only
    // while that can find something, and everything else the scan does must stay once a second (4feec3b).
    #[test]
    fn prop_sw_scan_is_fast_only_while_waiting_for_a_game() {
        prop::for_all(
            "the scan is fast only while games are listed, none runs and the app isn't paused",
            0,
            |g| (g.int(-1, 40) as i32, g.int(-1, 4) as i32, g.int(0, 1) == 1),
            |&(listed, running, paused)| {
                let ms = scan_interval(listed, running, paused);
                let waiting = listed > 0 && running <= 0 && !paused;
                (ms != if waiting { FAST_SCAN_MS } else { SCAN_MS }).then(|| format!("{ms} ms"))
            },
        );
        prop::for_all(
            "however fast the timer ticks, the once-a-second chores run about once a second",
            0,
            |g| g.list(2, 80, |g| if g.bool() { g.int(235, 265) } else { g.int(985, 1015) }),
            |gaps| {
                let (mut now, mut last) = (5000, -1);
                for gap in gaps {
                    now += gap;
                    if !chores_due(now, last) {
                        if now - last >= i64::from(SCAN_MS) {
                            return Some(format!("not done for {} ms", now - last));
                        }
                        continue;
                    }
                    if last >= 0 && now - last < i64::from(SCAN_MS) - 50 {
                        return Some(format!("done again after {} ms", now - last));
                    }
                    last = now;
                }
                None
            },
        );
    }

    // A process whose start time Windows won't give (elevated, anti-cheat) was taken for one that had just started:
    // unknown was 0, so "restart the game" was never said for it (4feec3b). An unknown age is unknown, never young;
    // "late" is said after two seconds or an unknown time, and never when Steam's Play had switched before the start.
    #[test]
    fn prop_sw_an_unknown_age_is_never_young() {
        prop::for_all(
            "an age nobody knows is unknown, not 0, and counts as late; a known one is late after two seconds",
            0,
            |g| {
                let real = if g.one_in(3) {
                    -1.0
                } else {
                    let (short, long) = (g.double(0.0, 5.0), g.double(0.0, 600.0));
                    g.pick(&[0.0, short, long])
                };
                let now = g.int(0, 600_000);
                let absent = if g.one_in(3) { -1 } else { g.int(0, 600_000) };
                (real, now, absent, g.one_in(4))
            },
            |&(real, now, absent, prelaunched)| {
                let age = age_ms(real, now, absent);
                if real < 0.0 && absent < 0 {
                    if age >= 0 {
                        return Some(format!("nothing is known about its start, but its age is {age} ms"));
                    }
                    if age_text(age) != "unknown" || !age_source(real, absent).starts_with("none") {
                        return Some("the log doesn't call it unknown".to_string());
                    }
                } else if age < 0 {
                    return Some("its start is known, but its age is unknown".to_string());
                } else if real >= 0.0 && age != (real * 1000.0) as i64 {
                    return Some(format!("Windows gives the start time, but the age is {age}"));
                } else if real < 0.0 && age != (now - absent).max(0) {
                    return Some(format!("at most the time since the look without it, but the age is {age}"));
                }
                let expected = !prelaunched && !(0..=2000).contains(&age); // two seconds, not the five it used to be
                (late(age, prelaunched) != expected)
                    .then(|| format!("age {}, prelaunched {prelaunched}: late is {}", age_text(age), !expected))
            },
        );
    }

    // ---- the process list ----

    /// A process list as Windows fills it in at `BASE`: the records one after another, each followed by its name.
    const BASE: u64 = 0x7000_0000;

    fn records(processes: &[(u32, u64, &str)]) -> Vec<u64> {
        let mut bytes: Vec<u8> = Vec::new();
        for (i, &(pid, created, name)) in processes.iter().enumerate() {
            let units: Vec<u16> = name.encode_utf16().collect();
            let start = bytes.len();
            let size = (MIN_ENTRY + units.len() * 2).div_ceil(8) * 8 + 8;
            bytes.resize(start + size, 0);
            let mut put = |at: usize, value: &[u8]| bytes[start + at..start + at + value.len()].copy_from_slice(value);
            put(0, &(if i + 1 == processes.len() { 0 } else { size as u32 }).to_le_bytes());
            put(OFF_CREATED, &created.to_le_bytes());
            put(OFF_NAME_LENGTH, &(units.len() as u16 * 2).to_le_bytes());
            let pointer = if units.is_empty() { 0 } else { BASE + (start + MIN_ENTRY) as u64 };
            put(OFF_NAME_BUFFER, &pointer.to_le_bytes()[..POINTER]);
            put(OFF_PID, &u64::from(pid).to_le_bytes()[..POINTER]);
            for (k, unit) in units.iter().enumerate() {
                put(MIN_ENTRY + 2 * k, &unit.to_le_bytes());
            }
        }
        bytes.as_chunks::<8>().0.iter().map(|&word| u64::from_le_bytes(word)).collect()
    }

    fn look(procs: &mut Procs, processes: &[(u32, u64, &str)]) -> Vec<(u32, String)> {
        procs.buf = records(processes);
        assert!(procs.read(BASE), "it reads as a process list");
        procs.list.iter().map(|(pid, name)| (*pid, name.to_string())).collect()
    }

    fn named(list: &[(u32, &str)]) -> Vec<(u32, String)> {
        list.iter().map(|&(pid, name)| (pid, name.to_string())).collect()
    }

    #[test]
    fn the_process_list_is_read_as_windows_fills_it_in() {
        let mut procs = Procs::new();
        let first = [
            (0, 0, ""),
            (4, 10, "System"),
            (4120, 500, "Cs2.EXE"),
            (4121, 501, "steamwebhelper.exe"),
        ];
        assert_eq!(
            named(&[(0, "[system process]"), (4, "system"), (4120, "cs2"), (4121, "steamwebhelper")]),
            look(&mut procs, &first),
            "every process, under the name the lists use; the idle process under Toolhelp's name for it"
        );

        // A process is known by its id and the time it started: its name is not read again.
        let renamed = [(0, 0, ""), (4, 10, "System"), (4120, 500, "other.exe")];
        assert_eq!(
            named(&[(0, "[system process]"), (4, "system"), (4120, "cs2")]),
            look(&mut procs, &renamed),
            "a process seen before keeps the name it had"
        );
        let reused = [(4120, 900, "Notepad.exe")];
        assert_eq!(
            named(&[(4120, "notepad")]),
            look(&mut procs, &reused),
            "an id used again by a later process is a new process"
        );
        assert_eq!(
            1,
            procs.list.iter().filter(|p| Rc::ptr_eq(&p.1, &procs.known[&4120].name)).count(),
            "one string, shared"
        );
    }

    #[test]
    fn processes_that_ended_are_forgotten_now_and_then() {
        let mut procs = Procs::new();
        let many: Vec<(u32, u64, &str)> = (0..300).map(|i| (i * 4, u64::from(i), "a.exe")).collect();
        assert_eq!(300, look(&mut procs, &many).len());
        look(&mut procs, &many[..40]);
        assert_eq!(40, procs.known.len(), "more than 256 ended: forgotten in one go");
        look(&mut procs, &many[..10]);
        assert_eq!(40, procs.known.len(), "a few ended: kept until there are many");
    }

    #[test]
    fn a_buffer_that_is_no_process_list_gives_no_processes() {
        let mut procs = Procs::new();
        let good = records(&[(4, 10, "System"), (4120, 500, "cs2.exe")]);
        for (what, damage) in [
            (
                "cut short inside a record",
                &(|b: &mut Vec<u64>| b.truncate(3)) as &dyn Fn(&mut Vec<u64>),
            ),
            ("the next record lies outside it", &|b| b[0] = 0x4000),
            ("the next record lies before this one", &|b| b[0] = 0x8000_0000),
            ("a name that points outside it", &|b| b[OFF_NAME_BUFFER / 8] = BASE + 0x10_0000),
            ("a name that points before it", &|b| b[OFF_NAME_BUFFER / 8] = 8),
            ("empty", &|b| b.clear()),
        ] {
            procs.known.clear();
            procs.buf = good.clone();
            damage(&mut procs.buf);
            assert!(!procs.read(BASE) && procs.list.is_empty(), "{what}");
        }
        assert_eq!(None, field(&[0; 2], 6, 4), "a number never spans two words");
        assert_eq!(Some(0xBEEF), field(&[0xBEEF_0000_0000_0000], 6, 2));
    }

    #[test]
    fn programs_with_a_window_are_offered_by_name() {
        let list: Vec<(u32, Rc<str>)> = [
            (1, "spotify"),
            (2, "explorer"),
            (3, "discord"),
            (4, "svchost"),
            (5, "discord"),
            (6, "notepad"),
        ]
        .map(|(pid, name)| (pid, Rc::from(name)))
        .into();
        let windowed: HashSet<u32> = [1, 2, 3, 5, 6, 99].into();
        assert_eq!(
            vec!["discord", "spotify"],
            windowed_names(&list, &windowed),
            "sorted, each once, without Windows' own windows and those without one"
        );
    }
}
