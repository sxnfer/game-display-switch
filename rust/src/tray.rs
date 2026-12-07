//! The tray icon: the app's mark, its tooltip and notifications. A click of either button opens or closes the
//! flyout, as in the C# app (Exit is in the flyout's Settings). Its hidden window is also where the engine's timers
//! tick and where Windows and other threads leave word for it, and its message loop is the UI thread's only one:
//! the flyout's window is served by it too. The icon's pixels and the tooltip's text are plain code; the window is
//! Windows' own business.

use crate::ui::colour::{AMBER, GREY};

/// The pause shortcut, as the app writes it.
pub const HOTKEY_TEXT: &str = "Ctrl+Alt+H";

/// The icon at `size` pixels a side, top row first, four bytes a pixel: blue, green, red, alpha (not multiplied
/// in). The mark is a rounded square with an H on it, amber with a black H while HDR is on, grey with a white H in
/// SDR. The H is three whole-pixel bars rather than a letter from a font, so it is as crisp at 16 px as at 20, 24
/// and 32.
///
/// The square's corners are the "continuous" ones the C# app draws (Theme.Round): one Bézier per corner that
/// starts 1.28 radii out, with a radius of 0.3 of the side. Its edge is smoothed by counting how much of each pixel
/// the shape covers, which is close to GDI+'s smoothing but not the same numbers.
pub fn icon_pixels(size: usize, on: bool) -> Vec<u8> {
    let (fill, bars) = if on { (AMBER, [0, 0, 0]) } else { (GREY, [255, 255, 255]) };
    let fill = [fill.r, fill.g, fill.b];
    let side = size as f64;
    let reach = (side * 0.3 * 1.28).min(side / 2.0); // where a corner's curve starts, measured from the corner
    let handle = reach * 0.2766;
    let inside = |x: f64, y: f64| {
        // The four corners are the same curve: fold the point into the top left one.
        let (u, v) = (x.min(side - x), y.min(side - y));
        if u >= reach || v >= reach {
            return true;
        }
        // The curve runs from (0, reach) to (reach, 0) and its x only grows: find where it passes u, compare v.
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..24 {
            let t: f64 = (lo + hi) / 2.0;
            if 3.0 * (1.0 - t) * t * t * handle + t * t * t * reach < u {
                lo = t;
            } else {
                hi = t;
            }
        }
        v >= (1.0 - lo).powi(3) * reach + 3.0 * (1.0 - lo).powi(2) * lo * handle
    };

    let mut pixels = vec![0u8; size * size * 4];
    let mut set = |x: usize, y: usize, colour: [u8; 3], alpha: u8| {
        if x < size && y < size {
            pixels[(y * size + x) * 4..][..4].copy_from_slice(&[colour[2], colour[1], colour[0], alpha]);
        }
    };
    for y in 0..size {
        for x in 0..size {
            let covered = (0..16)
                .filter(|i| inside(x as f64 + (i % 4) as f64 / 4.0 + 0.125, y as f64 + (i / 4) as f64 / 4.0 + 0.125))
                .count();
            if covered > 0 {
                set(x, y, fill, (covered * 255 / 16) as u8);
            }
        }
    }
    // The bars: two uprights and the bar between them, in whole pixels.
    let thick = ((side / 8.0 + 0.5) as usize).max(2);
    let (margin, top) = ((side * 0.25 + 0.5) as usize, (side * 0.22 + 0.5) as usize);
    let mut bar = |left: usize, top: usize, width: usize, height: usize| {
        for y in top..top + height {
            for x in left..left + width {
                set(x, y, bars, 255);
            }
        }
    };
    bar(margin, top, thick, size.saturating_sub(2 * top));
    bar(size.saturating_sub(margin + thick), top, thick, size.saturating_sub(2 * top));
    bar(margin, size.saturating_sub(thick) / 2, size.saturating_sub(2 * margin), thick);
    pixels
}

/// The icon's mask for Windows: a bit per pixel, set where the pixel shows what is behind the icon, each row
/// filled up to a whole 16 bits.
pub fn icon_mask(pixels: &[u8], size: usize) -> Vec<u8> {
    let row = size.div_ceil(16) * 2;
    let mut mask = vec![0u8; row * size];
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        if pixel[3] == 0 {
            mask[i / size * row + i % size / 8] |= 0x80 >> (i % size % 8);
        }
    }
    mask
}

/// The tooltip: the app's name and version, and under it what the app is doing.
// Why: the C# app cuts the text at 63 UTF-16 units (62 and "…"), the limit of .NET's NotifyIcon.Text. Here a
// character outside the BMP is never cut in half.
pub fn tooltip(version: &str, status: &str) -> String {
    let text = format!("{} {version}\n{status}", crate::NAME);
    if text.encode_utf16().count() <= 63 {
        return text;
    }
    let mut units = 0;
    let kept: String = text
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 62
        })
        .collect();
    kept + "…"
}

// What other threads and Windows' own notices tell the UI thread: posted to the icon's window as one message, so
// the engine hears of them between two pieces of its work and never in the middle of one.
/// A watched game's process ended (the value is its process id).
pub const EXITED: usize = 1;
/// A list in the data folder was saved.
pub const FILES_CHANGED: usize = 2;
pub const DISPLAY_CHANGED: usize = 3;
/// The PC sleeps, wakes or changes its power source (the value is Windows' PBT_ number).
pub const POWER: usize = 4;
/// The session was locked, unlocked, connected … (the value is Windows' WTS_ number).
pub const SESSION: usize = 5;
/// Steam marked a game as running: Play was pressed (the value is Steam's app id).
pub const STEAM_STARTED: usize = 6;
/// The game scan's thread is done: what it found is to be merged.
pub const SCANNED: usize = 7;
/// The look for an update is done: what it found is to be offered.
pub const UPDATE_CHECKED: usize = 8;
/// The update was downloaded and is being checked.
pub const UPDATE_VERIFYING: usize = 9;
/// The update's download and check are done.
pub const UPDATE_DOWNLOADED: usize = 10;

/// `--open`'s timer: the flyout opens half a second after the start. Not one of the engine's (engine.rs has 1-11).
pub const OPEN: usize = 12;
pub const OPEN_MS: u32 = 500;

#[cfg(windows)]
pub use win::{close, create, kill_timer, notify, post, register_hotkey, remove_icon, run, set_timer, show};

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::Relaxed};
    use std::sync::{Mutex, PoisonError};

    use crate::engine;
    use windows::core::{w, HSTRING};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
    use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_H};
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NONE, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIcon, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics, KillTimer, PostMessageW,
        RegisterClassW, RegisterWindowMessageW, SetTimer, TranslateMessage, HICON, MSG, SM_CXSMICON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
        WM_CLOSE, WM_DISPLAYCHANGE, WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONUP, WM_POWERBROADCAST, WM_RBUTTONUP, WM_TIMER,
        WM_WTSSESSION_CHANGE, WNDCLASSW,
    };

    /// What the icon sends its window when the mouse does something on it.
    const FROM_ICON: u32 = WM_APP + 1;
    /// `post`'s message: one of the codes above, and its value.
    const POSTED: u32 = WM_APP + 2;
    const ICON_ID: u32 = 1;
    const HOTKEY_ID: i32 = 1;

    // The window and its icons, for the calls that come from elsewhere: last_chance on any thread, and Explorer
    // starting again. Handles are plain numbers to Windows; they are never read as pointers here.
    static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
    static ICON_OFF: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
    static ICON_ON: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
    static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
    static TEST_PANIC: AtomicU32 = AtomicU32::new(0);
    static TEST_COMMAND: AtomicU32 = AtomicU32::new(0);
    static TEST_TOGGLE: AtomicU32 = AtomicU32::new(0);
    // What the icon shows now: for the icon put back when Explorer starts again, and so only a change is sent on.
    static HDR_ON: AtomicBool = AtomicBool::new(false);
    static TIP: Mutex<String> = Mutex::new(String::new());

    /// Makes the hidden window that owns the icon and puts the icon in the tray. The app runs on without an icon
    /// when there is no taskbar to put it in (Explorer isn't running yet, or never will on a build machine): it is
    /// added when the taskbar says it is there.
    pub fn create() {
        let app = crate::app();
        // SAFETY: plain calls with constant strings and a class struct that lives until RegisterClassW returns;
        // `window_proc` is a function for the whole life of the process.
        let window = unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None).expect("this exe's module handle").into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: w!("HdrSwitch.Tray"),
                ..Default::default()
            };
            RegisterClassW(&class);
            TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
            if app.data.test {
                TEST_PANIC.store(RegisterWindowMessageW(w!("HdrSwitch.TestPanic")), Relaxed);
                TEST_COMMAND.store(RegisterWindowMessageW(w!("HdrSwitch.TestCommand")), Relaxed);
                TEST_TOGGLE.store(RegisterWindowMessageW(w!("HdrSwitch.TestToggle")), Relaxed);
            }
            // A top-level window that is never shown, not a message-only one: only top-level windows are told that
            // the taskbar was created, that the display changed and that the session is ending.
            let (style, ex_style) = (WINDOW_STYLE(0), WINDOW_EX_STYLE(0));
            let window = CreateWindowExW(
                ex_style,
                w!("HdrSwitch.Tray"),
                &HSTRING::from(crate::NAME),
                style,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
            .expect("the tray icon's window");
            // Lock, unlock and the like are only told to a window that asks. Without them only a log line is lost.
            let _ = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
            window
        };
        WINDOW.store(window.0, Relaxed);

        // SAFETY: GetSystemMetrics takes a constant.
        let size = match unsafe { GetSystemMetrics(SM_CXSMICON) } {
            size if size > 0 => size as usize,
            _ => 16,
        };
        for (on, icon) in [(false, &ICON_OFF), (true, &ICON_ON)] {
            let pixels = super::icon_pixels(size, on);
            let mask = super::icon_mask(&pixels, size);
            // SAFETY: both buffers hold `size` rows of the layout CreateIcon is told (1 and 32 bits a pixel, rows
            // filled to 16 bits), and it copies them before it returns.
            match unsafe { CreateIcon(None, size as i32, size as i32, 1, 32, mask.as_ptr(), pixels.as_ptr()) } {
                Ok(made) => icon.store(made.0, Relaxed),
                Err(e) => app.guard.error("Couldn't make the tray icon", &e.to_string()),
            }
        }
        // What UpdateTray shows with no game running and HDR off, until the engine says what is so.
        *TIP.lock().unwrap_or_else(PoisonError::into_inner) = super::tooltip(crate::VERSION, "Waiting for a game");
        add_icon();
    }

    fn window() -> HWND {
        HWND(WINDOW.load(Relaxed))
    }

    /// Copies text into one of the icon's fixed fields, cut so that the zero after it stays.
    fn put(field: &mut [u16], text: &str) {
        let room = field.len() - 1;
        for (to, from) in field[..room].iter_mut().zip(text.encode_utf16()) {
            *to = from;
        }
    }

    fn icon_data() -> NOTIFYICONDATAW {
        let icon = if HDR_ON.load(Relaxed) { &ICON_ON } else { &ICON_OFF };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window(),
            uID: ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: FROM_ICON,
            hIcon: HICON(icon.load(Relaxed)),
            ..Default::default()
        };
        put(&mut data.szTip, &TIP.lock().unwrap_or_else(PoisonError::into_inner));
        data
    }

    fn add_icon() {
        // SAFETY: the struct is whole and lives for the call. A failure is no error: see `create`.
        let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &icon_data()) };
    }

    /// Takes the icon out of the tray, from any thread. Without it a dead app's icon stays until the mouse passes.
    pub fn remove_icon() {
        // SAFETY: the struct is whole and lives for the call; Windows finds the icon by its window and id.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data()) };
    }

    /// The icon (amber while HDR is on somewhere) and its tooltip. Explorer is only told of a change.
    pub fn show(on: bool, tip: &str) {
        {
            let mut shown = TIP.lock().unwrap_or_else(PoisonError::into_inner);
            if HDR_ON.swap(on, Relaxed) == on && *shown == tip {
                return;
            }
            *shown = tip.to_string();
        }
        // SAFETY: the struct is whole and lives for the call.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon_data()) };
    }

    /// A notification from the icon, as the C# app's ShowBalloonTip(3000, "Display Switch", text, None).
    pub fn notify(text: &str) {
        let mut data = icon_data();
        data.uFlags |= NIF_INFO;
        data.dwInfoFlags = NIIF_NONE;
        data.Anonymous.uTimeout = 3000;
        put(&mut data.szInfoTitle, crate::NAME);
        put(&mut data.szInfo, text);
        // SAFETY: the struct is whole and lives for the call. Without a tray there is nobody to tell.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    /// Starts one of the engine's timers, or gives a running one a new length. It ticks until `kill_timer`.
    pub fn set_timer(id: usize, ms: u32) {
        // SAFETY: the window is this thread's; with no callback the tick comes to it as WM_TIMER.
        unsafe { SetTimer(Some(window()), id, ms, None) };
    }

    pub fn kill_timer(id: usize) {
        // SAFETY: as above. A timer that isn't running is no error here.
        let _ = unsafe { KillTimer(Some(window()), id) };
    }

    /// Tells the UI thread something, from any thread: it hears of it when it next has nothing to do.
    pub fn post(code: usize, value: isize) {
        // SAFETY: posting takes plain numbers; a window that is gone (the app is closing) just fails the call.
        let _ = unsafe { PostMessageW(Some(window()), POSTED, WPARAM(code), LPARAM(value)) };
    }

    /// Asks the app to exit, as Windows' WM_CLOSE: from inside a piece of the engine's work, which exit needs done.
    pub fn close() {
        // SAFETY: posting takes plain numbers.
        let _ = unsafe { PostMessageW(Some(window()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }

    /// Ctrl+Alt+H pauses and resumes. False if another program has the combination already.
    pub fn register_hotkey() -> bool {
        // SAFETY: the window is this thread's; Windows takes the registration away again when the window goes.
        unsafe { RegisterHotKey(Some(window()), HOTKEY_ID, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, u32::from(VK_H.0)) }.is_ok()
    }

    /// Hands out messages until the app exits: the tray's and the flyout's, which both live on this thread.
    pub fn run() {
        let mut message = MSG::default();
        // GetMessageW answers 0 for WM_QUIT and -1 for an error; either ends the loop.
        // SAFETY: `message` is a whole MSG for GetMessageW to fill in.
        while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
            // SAFETY: `message` is the one GetMessageW just filled in. TranslateMessage makes the WM_CHAR that typing
            // into the flyout's search needs.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // A panic must never unwind into Windows: it is caught here and logged, and the app carries on.
        crate::carry_on(|| handle(window, message, wparam, lparam)).unwrap_or(LRESULT(0))
    }

    fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match message {
            WM_CLOSE => crate::exit(),
            // WM_QUERYENDSESSION is left to Windows, which answers yes: another app may still cancel the shutdown.
            // Once the session does end, the process is killed soon after this returns: everything goes back now.
            WM_ENDSESSION if wparam.0 != 0 => crate::exit(),
            WM_TIMER if wparam.0 == super::OPEN => {
                kill_timer(super::OPEN);
                crate::ui::toggle();
            }
            WM_TIMER => {
                engine::with(|e| e.on_timer(wparam.0));
            }
            WM_HOTKEY if wparam.0 == HOTKEY_ID as usize => {
                engine::with(|e| e.set_paused(!e.paused));
            }
            POSTED => {
                engine::with(|e| e.posted(wparam.0, lparam.0));
            }
            // Windows sends these three, sometimes from inside a call the engine itself is making (switching HDR
            // changes the display): they are put in the queue, and Windows gets the answer it would get anyway.
            WM_DISPLAYCHANGE | WM_POWERBROADCAST | WM_WTSSESSION_CHANGE => {
                let code = match message {
                    WM_DISPLAYCHANGE => super::DISPLAY_CHANGED,
                    WM_POWERBROADCAST => super::POWER,
                    _ => super::SESSION,
                };
                post(code, wparam.0 as isize);
                // SAFETY: the arguments are the ones Windows gave this window procedure.
                return unsafe { DefWindowProcW(window, message, wparam, lparam) };
            }
            // Either button, as the C# app's MouseUp.
            FROM_ICON if matches!(lparam.0 as u32, WM_LBUTTONUP | WM_RBUTTONUP) => crate::ui::toggle(),
            // Explorer started again: the tray is new and has no icons in it.
            _ if message == TASKBAR_CREATED.load(Relaxed) && message != 0 => add_icon(),
            // For the end-to-end tests, and only in a test run: an error where the app must carry on (0), or on
            // another thread, where it must put things back and close.
            _ if message == TEST_PANIC.load(Relaxed) && message != 0 => match wparam.0 {
                0 => panic!("a test's error on the UI thread"),
                _ => {
                    std::thread::spawn(|| panic!("a test's error on another thread"));
                }
            },
            // Also only in a test run: a command as the flyout sends it (see engine::test_command), and a click on
            // the tray icon.
            _ if message == TEST_COMMAND.load(Relaxed) && message != 0 => engine::test_command(crate::app(), wparam.0, lparam.0),
            _ if message == TEST_TOGGLE.load(Relaxed) && message != 0 => crate::ui::toggle(),
            // SAFETY: the arguments are the ones Windows gave this window procedure.
            _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
        LRESULT(0)
    }
}

// ---- elsewhere than Windows: what the engine asked the tray for, kept for the checks to look at ----

#[cfg(not(windows))]
pub use sim::{close, kill_timer, notify, post, register_hotkey, remove_icon, set_timer, show};

#[cfg(not(windows))]
pub mod sim {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    thread_local! {
        /// The icon is amber, and its tooltip.
        pub static SHOWN: RefCell<(bool, String)> = RefCell::default();
        pub static NOTIFIED: RefCell<Vec<String>> = RefCell::default();
        /// The timers that tick: id → milliseconds.
        pub static TIMERS: RefCell<BTreeMap<usize, u32>> = RefCell::default();
        /// Another program has Ctrl+Alt+H.
        pub static HOTKEY_TAKEN: Cell<bool> = const { Cell::new(false) };
        /// The app was asked to exit (`close`), and the icon was taken away (`remove_icon`).
        pub static CLOSED: Cell<bool> = const { Cell::new(false) };
        pub static REMOVED: Cell<bool> = const { Cell::new(false) };
    }

    pub fn close() {
        CLOSED.set(true);
    }

    pub fn remove_icon() {
        REMOVED.set(true);
    }

    pub fn show(on: bool, tip: &str) {
        SHOWN.set((on, tip.to_string()));
    }

    pub fn notify(text: &str) {
        NOTIFIED.with_borrow_mut(|said| said.push(text.to_string()));
    }

    pub fn set_timer(id: usize, ms: u32) {
        TIMERS.with_borrow_mut(|timers| timers.insert(id, ms));
    }

    pub fn kill_timer(id: usize) {
        TIMERS.with_borrow_mut(|timers| timers.remove(&id));
    }

    pub fn register_hotkey() -> bool {
        !HOTKEY_TAKEN.get()
    }

    /// Word from another thread has no window to go to here: a check hands it to the engine itself.
    pub fn post(_code: usize, _value: isize) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (red, green, blue, alpha) of one pixel.
    fn at(pixels: &[u8], size: usize, x: usize, y: usize) -> [u8; 4] {
        let p = &pixels[(y * size + x) * 4..][..4];
        [p[2], p[1], p[0], p[3]]
    }

    #[test]
    fn icon_is_a_rounded_square_with_an_h() {
        let off = icon_pixels(16, false);
        assert_eq!(16 * 16 * 4, off.len(), "four bytes a pixel");
        for (x, y) in [(0, 0), (15, 0), (0, 15), (15, 15)] {
            assert_eq!(0, at(&off, 16, x, y)[3], "the corner at {x},{y} is clear");
        }
        assert_eq!([142, 142, 147, 255], at(&off, 16, 8, 2), "grey inside, fully there");
        assert_eq!([142, 142, 147, 255], at(&off, 16, 0, 8), "and out to the middle of each side");
        let edge = at(&off, 16, 1, 1)[3];
        assert!(edge > 0 && edge < 255, "the curve's edge is smoothed: {edge}");

        // MakeIcon's bars at 16 px: 2 thick, uprights at x 4-5 and 10-11 from y 4 to 11, the crossbar at y 7-8.
        let white = [255, 255, 255, 255];
        for y in 0..16 {
            for x in 0..16 {
                let upright = (4..12).contains(&y) && ((4..6).contains(&x) || (10..12).contains(&x));
                let crossbar = (7..9).contains(&y) && (4..12).contains(&x);
                assert_eq!(upright || crossbar, at(&off, 16, x, y) == white, "the H at {x},{y}");
            }
        }

        let on = icon_pixels(16, true);
        assert_eq!([255, 170, 0, 255], at(&on, 16, 8, 2), "amber while HDR is on");
        assert_eq!([0, 0, 0, 255], at(&on, 16, 4, 4), "with a black H");
        assert_eq!(0, at(&on, 16, 0, 0)[3], "and the same shape");

        for size in [20, 24, 32, 1, 2] {
            let pixels = icon_pixels(size, false);
            assert!(
                pixels.len() == size * size * 4 && at(&pixels, size, size / 2, size / 2)[3] == 255,
                "any size the system asks for: {size}"
            );
        }
    }

    #[test]
    fn icon_mask_marks_the_clear_pixels() {
        let pixels = icon_pixels(16, false);
        let mask = icon_mask(&pixels, 16);
        assert_eq!(16 * 2, mask.len(), "16 pixels: two bytes a row");
        assert_eq!(0x80, mask[0] & 0x80, "the top left corner shows what is behind");
        assert_eq!(0x01, mask[1] & 0x01, "and the top right one");
        assert_eq!([0, 0], mask[16..18], "a row through the middle hides it all");
        assert_eq!(
            20 * 4,
            icon_mask(&icon_pixels(20, false), 20).len(),
            "20 pixels: rows filled up to 32 bits"
        );
    }

    #[test]
    fn tooltip_stays_within_the_limit() {
        assert_eq!(
            "Display Switch 0.0.0\nWaiting for a game",
            tooltip("0.0.0", "Waiting for a game"),
            "name and version, then the status"
        );
        let exact = tooltip("1.2.3", &"x".repeat(63 - 21));
        assert!(
            exact.encode_utf16().count() == 63 && exact.ends_with('x'),
            "63 characters still fit"
        );
        let long = tooltip("1.2.3", &"x".repeat(63 - 20));
        assert_eq!(63, long.encode_utf16().count(), "one more is cut back to 63");
        assert!(
            long.ends_with("x…") && long.starts_with("Display Switch 1.2.3\nxxx"),
            "the first 62 and an ellipsis"
        );
        let pair = tooltip("1.2.3", &format!("{}\u{1f3ae}tail", "x".repeat(40)));
        assert!(
            pair.ends_with("x…") && pair.encode_utf16().count() == 62,
            "a character that takes two units is not cut in half"
        );
    }
}
