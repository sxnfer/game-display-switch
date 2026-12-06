//! Display Switch (formerly HDR Switch): a tiny tray app. Windows HDR turns on while a game from your list runs
//! and goes back to SDR a few seconds after it closes. This is the Rust rewrite, so far its skeleton: one copy at
//! a time, the data folder, games.txt, the two logs, the tray icon and a way out. Nothing switches yet.
//!
//! Plain logic (parsing, log lines, the icon's pixels) builds on every platform so its checks run anywhere;
//! everything that calls Windows is behind `cfg(windows)`.

#![windows_subsystem = "windows"]
// Elsewhere than Windows only the checks are built: `main` does nothing there, so the plain logic has no caller.
#![cfg_attr(not(windows), allow(dead_code))]

mod clock;
mod contract;
mod data;
mod games;
mod guard;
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
use std::sync::OnceLock;

use switchlog::then;

/// The app's version, "1.2.3": the release's tag, or 0.0.0 for a build without one (see build.rs).
pub const VERSION: &str = env!("HDRSWITCH_VERSION");

/// What every part of the app shares: where its files are, and the two logs.
pub struct App {
    pub data: data::Data,
    pub guard: guard::Guard,
    pub log: switchlog::SwitchLog,
}

static APP: OnceLock<App> = OnceLock::new();

/// The running app. Set first thing in `main`.
pub fn app() -> &'static App {
    APP.get().expect("main sets APP before anything else runs")
}

// ---- unexpected errors ----
//
// An unexpected error mustn't end the app with HDR, a competitive resolution or NVIDIA scaling left switched on.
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
/// runs once; never panics. Today that is the icon; the engine adds putting the displays back.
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
    #[cfg(windows)]
    tray::remove_icon();
}

// ---- start and exit ----

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
use {
    std::ffi::c_void,
    std::ptr::null_mut,
    std::sync::atomic::AtomicPtr,
    windows::core::w,
    windows::Win32::Foundation::{HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0},
    windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, PostQuitMessage, MB_OK},
};

/// The lock that makes this the only running copy. Its name is the C# app's, so the two never run side by side.
#[cfg(windows)]
static ONLY_COPY: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

#[cfg(windows)]
fn main() {
    let data = data::locate(std::env::var_os("HDRSWITCH_DATA"));
    let (guard, log) = (
        guard::Guard::new(data.dir.join("error.log")),
        switchlog::SwitchLog::new(data.dir.join("display.log")),
    );
    let app = APP.get_or_init(|| App { data, guard, log });
    std::panic::set_hook(Box::new(on_panic));

    // Draws the flyout over made-up state into a PNG (ui/render.rs): checks its look. No lock, no icon, no files.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--render-flyout") {
        std::process::exit(ui::render(&args));
    }
    // Only the flyout, over made-up state, for tests that click it (ui/window.rs). No lock, no icon, no engine.
    if args.iter().any(|a| a == "--flyout-sample") {
        std::process::exit(ui::flyout_sample(&args));
    }

    // --updated: started by the old version during an update. Wait for it to exit instead of giving up.
    let patience = if std::env::args_os().any(|a| a == "--updated") { 15000 } else { 0 };
    // SAFETY: a constant name and no security attributes; the handle is kept for the life of the process.
    let only_copy = unsafe { CreateMutexW(None, false, w!(r"Local\HdrSwitch.SingleInstance")) }.expect("the single-instance lock");
    // SAFETY: the handle was made just above. A lock its last owner died holding (abandoned) is ours all the same.
    let mine = matches!(unsafe { WaitForSingleObject(only_copy, patience) }, WAIT_OBJECT_0 | WAIT_ABANDONED);
    if !mine {
        // SAFETY: constant strings, no owner window.
        unsafe { MessageBoxW(None, w!("Display Switch is already running."), w!("Display Switch"), MB_OK) };
        return;
    }
    ONLY_COPY.store(only_copy.0, Relaxed);

    if let Err(e) = std::fs::create_dir_all(&app.data.dir) {
        app.guard
            .error(&format!("Couldn't create {}", app.data.dir.display()), &e.to_string());
    }
    let mut list = games::Games::default();
    list.load(&app.data.dir.join("games.txt"), &app.guard);
    tray::create();
    // After the icon: a reader of the log takes this line as "the app is up".
    app.log.write(
        "start",
        &[switchlog::kv("version", VERSION), switchlog::kv("games", list.games.len())],
    );
    tray::run();
}

/// Exit, by the menu, WM_CLOSE or the end of the Windows session: put everything back, take the icon away, let
/// the next copy start. On the UI thread, which owns the lock; once only.
#[cfg(windows)]
pub fn exit() {
    static EXITING: AtomicBool = AtomicBool::new(false);
    if EXITING.swap(true, Relaxed) {
        return;
    }
    app().log.write("exit", &[then("putting back whatever is still switched")]);
    tray::remove_icon();
    // SAFETY: the handle is the lock `main` took on this thread; PostQuitMessage only ends this thread's loop.
    unsafe {
        let _ = ReleaseMutex(HANDLE(ONLY_COPY.load(Relaxed)));
        PostQuitMessage(0);
    }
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
