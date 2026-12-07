//! Display Switch (formerly HDR Switch): a tiny tray app. Windows HDR turns on while a game from your list runs
//! and goes back to SDR a few seconds after it closes. This is the Rust rewrite, so far its core: one copy at a
//! time, the data folder, games.txt, the two logs, the tray icon, the switch itself (engine.rs), Steam's Play
//! (steam.rs), the game scan (discover.rs), the recording hold (recording.rs), the competitive resolution
//! (resolution.rs, engine/modes.rs) with NVIDIA's scaling (nvidia.rs), the SDR brightness per game
//! (brightness.rs, engine/bright.rs), the flyout the tray icon opens (ui/), and the updates (updater.rs,
//! engine/update.rs). rust/README.md has the map.
//!
//! Plain logic (parsing, log lines, the icon's pixels, the flyout's layout) builds on every platform so its checks
//! run anywhere; everything that calls Windows is behind `cfg(windows)`.

#![windows_subsystem = "windows"]
// Elsewhere than Windows only the checks are built: `main` does nothing there, so the plain logic has no caller
// outside them, and every item would be reported unused.
#![cfg_attr(not(windows), allow(dead_code))]

mod brightness;
mod clock;
mod contract;
mod data;
mod discover;
mod engine;
mod games;
mod guard;
mod hdr;
mod nvidia;
mod recording;
mod resolution;
mod scan;
mod steam;
mod switchlog;
mod tray;
mod ui;
mod updater;

#[cfg(test)]
mod prop;
#[cfg(test)]
mod testkit;

use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe, PanicHookInfo};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use switchlog::then;

/// The app's version, "1.2.3": the release's tag, or 0.0.0 for a build without one (see build.rs).
pub const VERSION: &str = env!("HDRSWITCH_VERSION");
/// The app's name, as the tray, the notifications and screen readers give it.
pub const NAME: &str = "Display Switch";

/// What every part of the app shares: where its files are, the two logs, and what must be put back on any way out.
pub struct App {
    pub data: data::Data,
    pub guard: guard::Guard,
    pub log: switchlog::SwitchLog,
    /// The displays whose HDR this app turned on: the engine's own list, copied here whenever it changes, so a
    /// thread that is ending the app on an error can switch them back without the engine.
    pub owned: Mutex<Vec<hdr::Display>>,
    /// The competitive mode this app set, copied here the same way (D-031).
    pub mode: Mutex<Option<resolution::Held>>,
    /// The SDR brightness this app set (the display's id, the level before, the level set), copied here the same way.
    pub bright: Mutex<Option<(String, i32, i32)>>,
}

static APP: OnceLock<App> = OnceLock::new();

/// The running app. Set first thing in `main`.
pub fn app() -> &'static App {
    APP.get().expect("main sets APP before anything else runs")
}

// ---- unexpected errors ----
//
// An unexpected error mustn't end the app with HDR, a competitive resolution, NVIDIA scaling or an SDR brightness
// left switched on.
// On the UI thread, inside the message loop (clicks, timers, painting: nearly everything), it is logged and the
// app carries on, with no crash dialog. Anywhere else the app can't carry on, so it is logged, what the app
// switched is put back as far as that gets, and the process ends.

thread_local! {
    /// This thread is inside `carry_on`: a panic comes back to it.
    static CARRYING_ON: Cell<bool> = const { Cell::new(false) };
}

/// Runs one message's worth of work. A panic in it is logged (by the panic hook) and ends only that work: None.
pub fn carry_on<R>(work: impl FnOnce() -> R) -> Option<R> {
    let before = CARRYING_ON.replace(true); // a message can arrive inside another (a menu is open)
    let result = catch_unwind(AssertUnwindSafe(work)).ok();
    CARRYING_ON.set(before);
    result
}

/// What error.log says about a panic: its message, and the place in the code.
fn panic_details(info: &PanicHookInfo) -> String {
    let payload = info.payload();
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
    let place = info.location().map_or("an unknown place".to_string(), |l| {
        format!("{}:{}:{}", l.file(), l.line(), l.column())
    });
    format!("panic: {}\r\n   at {place}", message.unwrap_or("(no message)"))
}

fn on_panic(info: &PanicHookInfo) {
    let Some(app) = APP.get() else { return };
    if CARRYING_ON.get() {
        app.guard.error("Unexpected error", &panic_details(info));
        return;
    }
    app.guard.error("Unexpected error, closing", &panic_details(info));
    last_chance();
    std::process::exit(1);
}

/// The process is about to end of an error: do what must not be left undone, as `exit` would. From any thread;
/// runs once; never panics.
// Why not through the UI thread, as the C# app tries first: what to put back is shared (App::owned, App::mode, App::bright), so
// this thread can do it at once, also when the UI thread is the one that is stuck.
pub fn last_chance() {
    static DYING: AtomicBool = AtomicBool::new(false);
    let Some(app) = APP.get() else { return };
    if DYING.swap(true, Relaxed) {
        return;
    }
    app.log.write(
        "last-chance",
        &[then("the app is ending on an error: putting back whatever is still switched")],
    );
    engine::put_back(app);
    #[cfg(windows)]
    tray::remove_icon();
    // Last, after the displays: on the UI thread the flyout's window goes (a screen reader is then told it is gone);
    // on any other thread there is no window of its own to destroy, and the process ending takes it away.
    ui::stop();
}

// ---- start and exit ----

#[cfg(not(windows))]
fn main() {}

/// Exit, by the flyout, WM_CLOSE or the end of the Windows session: what the C# `ExitThreadCore` does, in its
/// order. The engine writes the exit line and puts everything back (if it is in the middle of something, what it
/// switched goes back without it); then the flyout's window goes, then the icon; then the lock is let go of so the
/// next copy can start, and the message loop ends. On the UI thread, which owns the lock; once only.
pub fn exit() {
    thread_local!(static EXITING: Cell<bool> = const { Cell::new(false) });
    if EXITING.replace(true) {
        return;
    }
    if engine::with(engine::Engine::exit).is_none() {
        if let Some(app) = APP.get() {
            engine::put_back(app);
        }
    }
    ui::stop();
    tray::remove_icon();
    // SAFETY: the handle is the lock `main` took on this thread; PostQuitMessage only ends this thread's loop.
    #[cfg(windows)]
    unsafe {
        let _ = ReleaseMutex(HANDLE(ONLY_COPY.load(Relaxed)));
        PostQuitMessage(0);
    }
}

#[cfg(windows)]
use {
    std::ffi::c_void,
    std::ptr::null_mut,
    std::sync::atomic::AtomicPtr,
    windows::core::{w, HSTRING},
    windows::Win32::Foundation::{HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0},
    windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, PostQuitMessage, MB_OK},
};

/// The lock that makes this the only running copy. Its name is the C# app's, so the two never run side by side.
#[cfg(windows)]
static ONLY_COPY: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

/// `--bench-scan <file>`: times 10 000 looks at the process list, the call the scan makes up to four times a
/// second, and writes the mean in microseconds per look to the file. Nothing else of the app is started.
#[cfg(windows)]
fn bench_scan(file: &std::ffi::OsStr) -> i32 {
    const LOOKS: u32 = 10_000;
    let mut procs = scan::Procs::new();
    let started = std::time::Instant::now();
    for _ in 0..LOOKS {
        procs.snapshot();
    }
    let mean = started.elapsed().as_secs_f64() * 1e6 / f64::from(LOOKS);
    let written = !procs.list.is_empty() && std::fs::write(file, format!("{mean:.2}\r\n")).is_ok();
    i32::from(!written)
}

#[cfg(windows)]
fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let data = data::locate(std::env::var_os("HDRSWITCH_DATA"));
    // A test facility, as --flyout-sample: only in a test run.
    if let Some(at) = args.iter().position(|a| a == "--bench-scan").filter(|_| data.test) {
        std::process::exit(args.get(at + 1).map_or(2, |file| bench_scan(file)));
    }
    let (guard, log) = (
        guard::Guard::new(data.dir.join("error.log")),
        switchlog::SwitchLog::new(data.dir.join("display.log")),
    );
    let (owned, mode, bright) = (Mutex::new(Vec::new()), Mutex::new(None), Mutex::new(None));
    let app = APP.get_or_init(|| App {
        data,
        guard,
        log,
        owned,
        mode,
        bright,
    });
    std::panic::set_hook(Box::new(on_panic));

    // Draws the flyout over made-up state into a PNG (ui/render.rs): checks its look. No lock, no icon, no files.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--render-flyout") {
        std::process::exit(ui::render(&args));
    }
    // Only the flyout, over made-up state, for tests that click it (ui/window.rs). No lock, no icon, no engine.
    // A test facility: without HDRSWITCH_DATA it does nothing, and the app starts as usual.
    if app.data.test && args.iter().any(|a| a == "--flyout-sample") {
        std::process::exit(ui::flyout_sample(&args));
    }

    // --updated: started by the old version during an update. Wait for it to exit instead of giving up.
    let updated = args.iter().any(|a| a == "--updated");
    let patience = if updated { 15000 } else { 0 };
    // SAFETY: a constant name and no security attributes; the handle is kept for the life of the process.
    let only_copy = unsafe { CreateMutexW(None, false, w!(r"Local\HdrSwitch.SingleInstance")) }.expect("the single-instance lock");
    // SAFETY: the handle was made just above. A lock its last owner died holding (abandoned) is ours all the same.
    let mine = matches!(unsafe { WaitForSingleObject(only_copy, patience) }, WAIT_OBJECT_0 | WAIT_ABANDONED);
    if !mine {
        let (text, title) = (HSTRING::from(format!("{NAME} is already running.")), HSTRING::from(NAME));
        // SAFETY: strings that outlive the call, no owner window.
        unsafe { MessageBoxW(None, &text, &title, MB_OK) };
        return;
    }
    ONLY_COPY.store(only_copy.0, Relaxed);

    if let Err(e) = std::fs::create_dir_all(&app.data.dir) {
        app.guard
            .error(&format!("Couldn't create {}", app.data.dir.display()), &e.to_string());
    }
    // What an update left behind: the previous exe can only go once it has exited.
    if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(std::path::Path::parent) {
        updater::clean_up(dir);
    }
    tray::create();
    engine::start(app);
    ui::start(engine::host());
    if updated {
        tray::notify(&format!("Updated to {VERSION}."));
    }
    // --open: the flyout shows half a second after the start (development, screenshots).
    if args.iter().any(|a| a == "--open") {
        tray::set_timer(tray::OPEN, tray::OPEN_MS);
    }
    tray::run();
    ui::stop(); // already gone after an exit; not after a WM_QUIT from elsewhere
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{starts_like, text_of, TempDir, SECONDS};

    #[test]
    fn version_is_three_numbers() {
        let parts: Vec<&str> = VERSION.split('.').collect();
        assert!(parts.len() == 3 && parts.iter().all(|p| p.parse::<u32>().is_ok()), "{VERSION}");
    }

    #[test]
    fn a_panic_in_the_message_loop_is_logged_and_the_app_carries_on() {
        // PanicHookInfo can't be made by hand, and the hook is the whole process's: this check's hook stands in
        // for the app's, and only looks at a panic of this check's own thread.
        static SEEN: OnceLock<(bool, String)> = OnceLock::new();
        thread_local!(static MINE: Cell<bool> = const { Cell::new(false) });
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if MINE.get() {
                let _ = SEEN.set((CARRYING_ON.get(), panic_details(info)));
            } else {
                before(info);
            }
        }));

        assert_eq!(Some(3), carry_on(|| 3), "work that goes well gives its result");
        MINE.set(true);
        let line = line!() + 1;
        let result = carry_on(|| -> u32 { panic!("no {} display", "HDR") });
        MINE.set(false);
        assert_eq!(None, result, "a panic ends that work, and goes no further");
        assert!(!CARRYING_ON.get(), "the thread is as it was");
        let (carrying_on, details) = SEEN.get().expect("the hook ran");
        assert!(carrying_on, "the hook knows the app carries on: it logs, and closes nothing");
        assert!(details.starts_with("panic: no HDR display\r\n   at "), "the message: {details}");
        assert!(details.contains(&format!("main.rs:{line}:")), "the file and line: {details}");

        let dir = TempDir::new();
        guard::Guard::new(dir.join("error.log")).error("Unexpected error", details);
        let log = text_of(&dir.join("error.log"));
        assert!(
            starts_like(&log, SECONDS) && log[SECONDS.len()..].starts_with("  Unexpected error\r\npanic: no HDR display\r\n   at "),
            "time, where, message, place: {log}"
        );
        assert!(
            log.contains(&format!("main.rs:{line}:")) && log.ends_with("\r\n\r\n"),
            "and a blank line after the entry: {log}"
        );
    }
}
