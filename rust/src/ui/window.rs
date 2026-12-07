//! The flyout's window: one popup of its own class, drawn with Direct2D, handing the mouse, the keys, the time and
//! Windows' changes to `flyout.rs` and showing what it says. Its state lives in a thread-local on the UI thread.
//!
//! An HWND render target, not a swap chain: the window is an ordinary opaque one, as the C# form is, so Windows 11
//! gives it its rounded corners, border and shadow itself (DWMWA_WINDOW_CORNER_PREFERENCE, CS_DROPSHADOW), and
//! Windows 10 its square corners and shadow; a swap chain would need DirectComposition for the same and gain nothing.
//!
//! One timer: it runs only while the flyout shows and something moves (every 10 ms, which Windows makes ~16) or
//! waits (the scroll bar fading, the slider's save, the countdown); otherwise it is killed. The C# app steps its
//! springs on a DwmFlush thread instead; a WM_TIMER is coarser but needs no thread. Its messages come through the
//! tray's message loop (`tray::run`), the UI thread's only one.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::io::Write;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Instant;

use windows::core::{w, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;
use windows::Win32::Graphics::Direct2D::{
    ID2D1HwndRenderTarget, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, EnumDisplayMonitors, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, ScreenToClient, HDC, HMONITOR,
    MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, TOOLTIPS_CLASSW, TTDT_INITIAL, TTF_IDISHWND, TTF_SUBCLASS, TTM_ADDTOOLW,
    TTM_DELTOOLW, TTM_SETDELAYTIME, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DOWN,
    VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, GetForegroundWindow, KillTimer, LoadCursorW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow,
    SystemParametersInfoW, CS_DROPSHADOW, HWND_TOPMOST, IDC_ARROW, OBJID_CLIENT, SPI_GETCLIENTAREAANIMATION, SPI_GETWHEELSCROLLLINES,
    SPI_SETCLIENTAREAANIMATION, SPI_SETHIGHCONTRAST, SPI_SETWORKAREA, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNORMAL,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WA_INACTIVE, WINDOW_STYLE, WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_DWMCOLORIZATIONCOLORCHANGED, WM_ERASEBKGND, WM_GETOBJECT, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_SETTINGCHANGE, WM_SIZE, WM_SYSCOLORCHANGE, WM_THEMECHANGED, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use super::access::{self, WM_ACCESS, WM_ACCESS_CALL};
use super::colour::{self, Palette};
use super::flyout::{Flyout, Key, Launch, Measure};
use super::motion;
use super::paint::{Frame, Painter};
use super::panel::{flyout_screen, Rect};
use super::render::{arg, dress, dump, has};
use super::sample::{self, sample};
use crate::contract::Host;

const WM_MOUSELEAVE: u32 = 0x02A3; // in the windows crate's Controls, as WM_MOUSELEAVE; it is a plain message
const TIMER: usize = 1;
const FRAME_MS: u32 = 10; // USER_TIMER_MINIMUM: Windows makes it a tick of ~16 ms

/// What a test run adds (`--flyout-sample`, or the app with HDRSWITCH_DATA set): a trace of what happened, whether
/// it stays alive after a close, and the messages a test posts to toggle it, give it another state, and make it
/// panic.
struct Test {
    trace: Option<String>,
    stay: bool,
    toggle: u32,
    sync: u32,
    panic: u32,
}

impl Test {
    fn new(trace: Option<String>, stay: bool) -> Test {
        // SAFETY: registers names; plain constants.
        unsafe {
            Test {
                trace,
                stay,
                toggle: RegisterWindowMessageW(w!("HdrSwitch.TestToggle")),
                sync: RegisterWindowMessageW(w!("HdrSwitch.TestSync")),
                panic: RegisterWindowMessageW(w!("HdrSwitch.TestPanic")),
            }
        }
    }
}

struct Window {
    hwnd: HWND,
    flyout: Flyout,
    painter: Option<Rc<Painter>>,
    k: f32,                                // the scale the fonts are made for
    target: Option<ID2D1HwndRenderTarget>, // made when it shows, let go when it hides
    palette: Palette,
    theme: Option<String>, // a made-up Windows (`--theme`): the palette doesn't follow the real one
    rounded: bool,         // Windows draws the corners and the border (Windows 11)
    monitor: HMONITOR,     // the one it opened on: it stays there until it closes …
    screen: String,        // … found again by its name
    timer: Option<u32>,    // the timer's interval now, in ms; None: no timer
    last_tick: f64,
    tooltip: HWND,
    tip: Option<String>,
    tracking: bool,      // Windows will say when the mouse leaves
    high_surrogate: u16, // the first half of a character typed in two
    test: Option<Test>,
    rebuilds: u64,        // the flyout's rebuilds the trace has seen
    placed: Option<Rect>, // where the window was put last; None: hidden
    dirty: bool,          // something may look different: paint again
}

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
    /// What Windows said while the state was in use (a message sent from inside `after`, such as the deactivation
    /// SetWindowPos or SetForegroundWindow can cause): handled as soon as it is free, never dropped.
    static LATER: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    /// `stop` was called while the state was in use (Exit, clicked in the flyout): the window goes once it is free.
    static STOP: Cell<bool> = const { Cell::new(false) };
}

/// A message that changes what the flyout should do, whenever it arrives.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Event {
    Deactivated, // another window took the foreground
    Close,       // Alt+F4
    Motion,      // Windows' "Animation effects" changed
    Screen,      // the working area or the displays changed
    Colours,     // light or dark mode, the accent colour, high contrast, the theme
}

/// The event a message is, if it is one.
fn event(msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<Event> {
    match msg {
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => Some(Event::Deactivated),
        WM_CLOSE => Some(Event::Close),
        WM_SETTINGCHANGE => {
            // SAFETY: with WM_SETTINGCHANGE, lParam is null or a string Windows keeps alive for the message.
            let area = (lparam.0 != 0).then(|| unsafe { PCWSTR(lparam.0 as *const u16).to_string() }.unwrap_or_default());
            let what = wparam.0 as u32;
            if what == SPI_SETCLIENTAREAANIMATION.0 {
                Some(Event::Motion)
            } else if what == SPI_SETWORKAREA.0 {
                Some(Event::Screen)
            } else if what == SPI_SETHIGHCONTRAST.0 || area.as_deref() == Some("ImmersiveColorSet") {
                Some(Event::Colours)
            } else {
                None
            }
        }
        WM_DWMCOLORIZATIONCOLORCHANGED | WM_SYSCOLORCHANGE | WM_THEMECHANGED => Some(Event::Colours),
        WM_DISPLAYCHANGE => Some(Event::Screen),
        _ => None,
    }
}

/// Windows' "Animation effects" setting, read now.
fn read_motion() {
    let mut on = windows::core::BOOL(1);
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL into the local.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut _ as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    motion::set_reduced(read.is_ok() && !on.as_bool());
}

/// Seconds since the flyout started: the time the springs and the countdown run on.
fn seconds() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Once, at start-up: makes the window, hidden. Nothing shows until `toggle`. In a test run what it shows, sends
/// and would open is written to flyout.trace in the data folder (and what it lays out to flyout.trace.items), as
/// `--flyout-sample --trace` does, and nothing is opened.
pub fn start(host: Host) {
    if let Err(e) = make(host) {
        crate::app().guard.error("Making the flyout's window", &e.to_string());
        return;
    }
    let data = &crate::app().data;
    if data.test {
        let trace = data.dir.join("flyout.trace").to_string_lossy().into_owned();
        WINDOW.with_borrow_mut(|w| {
            if let Some(w) = w {
                w.test = Some(Test::new(Some(trace), true));
            }
        });
    }
}

fn make(host: Host) -> windows::core::Result<()> {
    // SAFETY: COM for this (the UI) thread, for ShellExecute; already initialised is fine. Plain constants and
    // locals are handed to the window functions, and the class outlives every window of it.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW, // the shadow Windows gives menus and flyouts
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("HdrSwitch.Flyout"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        // WS_EX_TOOLWINDOW: no taskbar button and no Alt+Tab entry.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("HdrSwitch.Flyout"),
            &HSTRING::from(crate::NAME),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )?;
        // Windows 11: rounded corners (8 px) with Windows' own border. Windows 10 refuses: square, and the border
        // is painted.
        let round = DWMWCP_ROUND;
        let rounded = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const c_void,
            size_of_val(&round) as u32,
        )
        .is_ok();
        let controls = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_WIN95_CLASSES,
        };
        let _ = InitCommonControlsEx(&controls);
        let tooltip = CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            None,
            WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
            0,
            0,
            0,
            0,
            Some(hwnd),
            None,
            Some(instance),
            None,
        )
        .unwrap_or_default();
        // The C# flyout's ToolTip waits 600 ms.
        SendMessageW(tooltip, TTM_SETDELAYTIME, Some(WPARAM(TTDT_INITIAL as usize)), Some(LPARAM(600)));

        let none: Measure = Box::new(|_, _, _| (0, 0)); // no fonts before it opens on a monitor
        let empty = Rect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        let palette = colour::load();
        WINDOW.set(Some(Window {
            hwnd,
            flyout: Flyout::new(host, 1.0, none, empty, empty),
            painter: None,
            k: 0.0,
            target: None,
            palette,
            theme: None,
            rounded,
            monitor: HMONITOR::default(),
            screen: String::new(),
            timer: None,
            last_tick: 0.0,
            tooltip,
            tip: None,
            tracking: false,
            high_surrogate: 0,
            test: None,
            rebuilds: 0,
            placed: None,
            dirty: false,
        }));
    }
    Ok(())
}

/// The tray icon was clicked: open, or close if it is open.
pub fn toggle() {
    guarded(|| {
        with(|w| {
            if w.flyout.toggle_opens() {
                w.before_open();
            }
            w.flyout.toggle();
            w.dirty = true;
        });
    });
}

/// Something changed: rebuilt if it shows, else nothing.
pub fn sync() {
    guarded(|| {
        with(|w| {
            w.flyout.sync();
            w.dirty = true;
        });
    });
}

/// The engine's door into the flyout: a panic in it is the flyout's (D-011). It is logged, the flyout hides, and
/// the engine, whose work was done before it called, carries on.
fn guarded(work: impl FnOnce()) {
    if crate::carry_on(work).is_none() {
        if let Some(hwnd) = WINDOW.with(|cell| Some(cell.try_borrow().ok()?.as_ref()?.hwnd)) {
            hide_after_panic(hwnd);
        }
    }
}

/// On exit: the window goes, at once or, when Exit was clicked in it, as soon as that click is handled. On another
/// thread (the last-chance path) there is no window of this thread's to destroy, and nothing is done.
pub fn stop() {
    let state = WINDOW.with(|cell| cell.try_borrow_mut().map(|mut state| state.take()));
    let Ok(state) = state else {
        STOP.set(true);
        return;
    };
    access::forget();
    if let Some(w) = state {
        // SAFETY: the window is this thread's own; its state is already out of the thread-local.
        unsafe {
            let _ = DestroyWindow(w.hwnd);
        }
    }
}

/// Runs work on the window's state at this moment, then shows what it changed and starts what it opened. Called
/// again from inside (a message Windows sends while the state is in use) it does nothing.
fn with<R>(work: impl FnOnce(&mut Window) -> R) -> Option<R> {
    let (mut work, mut result) = (Some(work), None);
    run(&mut |w| result = work.take().map(|work| work(w)));
    drain();
    result
}

/// `with`'s part that isn't generic: the work, then what it changed. False: the state was in use, or there is no
/// window. (Not generic, so `drain` can call it without making a new copy of `with` for every closure.)
fn run(work: &mut dyn FnMut(&mut Window)) -> bool {
    let done = WINDOW.with(|cell| {
        let mut state = cell.try_borrow_mut().ok()?;
        let w = state.as_mut()?;
        let was = w.flyout.visible;
        w.flyout.now = seconds();
        work(w);
        let launches = w.after(was);
        let quiet = w.test.as_ref().is_some_and(|t| t.trace.is_some());
        Some((launches, quiet, w.hwnd, std::mem::take(&mut w.flyout.events)))
    });
    let Some((launches, quiet, hwnd, events)) = done else {
        return false;
    };
    // Outside the state: a screen reader's in-context hook may ask the flyout at once.
    access::raise(hwnd, &events);
    // Outside the state: starting a program can pump messages.
    for launch in launches {
        if !quiet {
            start_program(&launch);
        }
    }
    if STOP.take() {
        stop();
    }
    true
}

/// A look at the flyout for a screen reader's question, if this is its window and the flyout is free: "not
/// connected" once the window has gone, E_FAIL while the flyout is in the middle of something. Always on the UI
/// thread (`access.rs` brings every call there). Nothing is changed and nothing is called out while it looks.
pub fn read<R>(hwnd: HWND, look: impl FnOnce(&Flyout) -> R) -> windows::core::Result<R> {
    use windows::Win32::Foundation::{CO_E_OBJNOTCONNECTED, E_FAIL};
    WINDOW.with(|cell| {
        let state = cell.try_borrow().map_err(|_| E_FAIL)?;
        match state.as_ref() {
            Some(w) if w.hwnd == hwnd => Ok(look(&w.flyout)),
            _ => Err(CO_E_OBJNOTCONNECTED.into()),
        }
    })
}

/// What arrived while the state was in use, in the order it came, including what arrives while this runs.
fn drain() {
    while let Some(e) = LATER.with(|q| {
        let mut q = q.borrow_mut();
        (!q.is_empty()).then(|| q.remove(0))
    }) {
        let handled = run(&mut |w| {
            w.on(e, true);
            w.dirty = true;
        });
        if !handled {
            // In use again (drained from inside a message): put back for the outer call, which drains after.
            LATER.with(|q| q.borrow_mut().insert(0, e));
            return;
        }
    }
}

/// Starts Notepad, Explorer, or the log as Windows opens it. A failure goes to error.log, as the C# app's does.
fn start_program(launch: &Launch) {
    let (file, args) = (
        HSTRING::from(launch.program.as_str()),
        launch.argument.as_deref().map(HSTRING::from),
    );
    let args = args.as_ref().map_or(PCWSTR::null(), |a| PCWSTR(a.as_ptr()));
    // SAFETY: the strings live through the call; no window is handed over.
    let started = unsafe { ShellExecuteW(None, w!("open"), &file, args, PCWSTR::null(), SW_SHOWNORMAL) };
    if started.0 as isize <= 32 {
        crate::app().guard.error(
            &format!("Couldn't open {}", launch.argument.as_deref().unwrap_or(&launch.program)),
            &format!("ShellExecute answered {}", started.0 as isize),
        );
    }
}

impl Window {
    /// Before it opens: Windows' animation setting, its colours, and the monitor under the mouse with its scale
    /// and fonts.
    fn before_open(&mut self) {
        read_motion();
        if self.theme.is_none() {
            self.palette = colour::load();
        }
        self.screen.clear(); // it opens on the monitor under the mouse
        self.read_monitor();
        let (mut x, mut y) = (96u32, 96u32);
        // SAFETY: the monitor handle was just given by Windows; the DPI goes into locals.
        let dpi = unsafe { GetDpiForMonitor(self.monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
        self.scale(if dpi.is_ok() && x > 0 { x as f32 / 96.0 } else { 1.0 });
    }

    /// The fonts for a scale: made again only when it changed.
    fn scale(&mut self, k: f32) {
        if self.painter.is_some() && k == self.k {
            return;
        }
        match Painter::new(k) {
            Ok(p) => {
                let p = Rc::new(p);
                let m = p.clone();
                self.flyout
                    .set_scale(k, Box::new(move |text, font, wrap| m.measure(text, font, wrap)));
                self.painter = Some(p);
                self.k = k;
                self.target = None;
            }
            Err(e) => crate::app().guard.error("Making the flyout's fonts", &e.to_string()),
        }
    }

    /// The monitor's working area and bounds, read afresh (the taskbar may have moved): the one it opened on while
    /// that one is still there, else the one under the mouse (`flyout_screen`). Not the one under the mouse while
    /// it shows: moving the mouse to another monitor must not carry it there at this monitor's scale.
    fn read_monitor(&mut self) {
        unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
            // SAFETY: list is the Vec handed to EnumDisplayMonitors below, alive through the enumeration.
            unsafe { (*(list.0 as *mut Vec<HMONITOR>)).push(m) };
            BOOL(1)
        }
        let info = |m: HMONITOR| {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            // SAFETY: MONITORINFOEXW starts with MONITORINFO, and its size says which one it is.
            let ok = unsafe { GetMonitorInfoW(m, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) }.as_bool();
            let name = String::from_utf16_lossy(&info.szDevice).trim_end_matches('\0').to_string();
            ok.then_some((m, name, info.monitorInfo))
        };
        let mut all: Vec<HMONITOR> = Vec::new();
        let mut at = POINT::default();
        // SAFETY: the list and the point are locals that outlive the calls; the callback only pushes to the list.
        let under = unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut all as *mut Vec<HMONITOR> as isize));
            let _ = GetCursorPos(&mut at);
            MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST)
        };
        let all: Vec<_> = all.into_iter().filter_map(info).collect();
        let Some(under) = info(under) else { return };
        let names: Vec<String> = all.iter().map(|(_, name, _)| name.clone()).collect();
        let opened_on = (!self.screen.is_empty()).then_some(self.screen.as_str());
        let name = flyout_screen(opened_on, &names, &under.1).to_string();
        let (monitor, name, info) = all.into_iter().find(|(_, n, _)| *n == name).unwrap_or(under);
        (self.monitor, self.screen) = (monitor, name);
        let rect = |r: RECT| Rect {
            x: r.left,
            y: r.top,
            width: r.right - r.left,
            height: r.bottom - r.top,
        };
        self.flyout.work = rect(info.rcWork);
        self.flyout.bounds = rect(info.rcMonitor);
    }

    /// After every message: the window where the flyout says, shown or hidden, the timer as it needs, the
    /// tooltip, and the trace. Returns the programs to start.
    fn after(&mut self, was: bool) -> Vec<Launch> {
        let hwnd = self.hwnd;
        let shows = self.flyout.visible;
        let at = self.flyout.place();
        // SAFETY: the window is this thread's own; every call takes plain values.
        unsafe {
            if shows && (!was || self.placed != Some(at)) {
                // Size and place in one move, so a window that grows upwards doesn't first grow down. The messages
                // this sends come back while the state is in use and go to Windows' default handling: the render
                // target follows the size here instead of at WM_SIZE.
                let flags = if was { SWP_NOZORDER | SWP_NOACTIVATE } else { SWP_SHOWWINDOW };
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), at.x, at.y, at.width, at.height, flags);
                if !was {
                    // As the C# Open: Activate and SetForegroundWindow, once, no retry. Refused (another app holds
                    // the foreground lock), the flyout shows without the foreground, and only a toggle closes it.
                    let foreground = SetForegroundWindow(hwnd).as_bool();
                    self.flyout.trace.push(format!("foreground {foreground}"));
                }
                let resized = self.placed.is_none_or(|p| (p.width, p.height) != (at.width, at.height));
                if let (true, Some(target)) = (resized, &self.target) {
                    let size = D2D_SIZE_U {
                        width: at.width.max(1) as u32,
                        height: at.height.max(1) as u32,
                    };
                    if target.Resize(&size).is_err() {
                        self.target = None;
                    }
                }
                self.placed = Some(at);
            }
            if shows && std::mem::take(&mut self.dirty) {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            if was && !shows {
                let _ = ShowWindow(hwnd, SW_HIDE);
                self.placed = None;
                // Its drawing resources go (the fonts stay for the next open), and as the C# app does after hiding,
                // what the flyout used is given back to Windows.
                self.target = None;
                crate::discover::trim();
            }
        }
        self.set_timer();
        let tip = self.flyout.tip().map(String::from);
        if tip != self.tip {
            self.show_tip(tip);
        }
        self.write_trace();
        if self
            .test
            .as_ref()
            .is_some_and(|t| (was && !shows && !t.stay) || sample::exit_asked())
        {
            // SAFETY: ends this thread's message loop: the sample run is over.
            unsafe { PostQuitMessage(0) };
        }
        std::mem::take(&mut self.flyout.launches)
    }

    fn set_timer(&mut self) {
        if self.timer != Some(FRAME_MS) {
            // Nothing moved until now: the first frame's time starts here, not at some earlier tick.
            self.last_tick = self.flyout.now;
        }
        let next = self.flyout.next_tick();
        let ms = next.map(|s| {
            if s == 0.0 {
                FRAME_MS
            } else {
                ((s * 1000.0).ceil() as u32).max(FRAME_MS)
            }
        });
        if ms != Some(FRAME_MS) {
            // Nothing moves: the next frame's time starts counting at the next tick, not at the last one.
            self.last_tick = self.flyout.now;
        }
        if ms == self.timer {
            return;
        }
        let was = self.timer;
        self.timer = ms;
        // SAFETY: the timer belongs to this thread's window.
        unsafe {
            match ms {
                Some(ms) => {
                    SetTimer(Some(self.hwnd), TIMER, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(self.hwnd), TIMER);
                }
            }
        }
        match (was, ms) {
            (None, Some(_)) => self.flyout.trace.push("timer on".to_string()),
            (Some(_), None) => self.flyout.trace.push("timer off".to_string()),
            _ => {}
        }
    }

    /// The tooltip for what is under the mouse now: the tool is taken away and put back with the new text, which
    /// also starts its wait again (as WinForms' SetToolTip does).
    fn show_tip(&mut self, tip: Option<String>) {
        self.tip = tip;
        let mut text: Vec<u16> = self.tip.as_deref().unwrap_or("").encode_utf16().chain([0]).collect();
        let info = TTTOOLINFOW {
            // The size without lpReserved: comctl32 version 5 (no manifest asks for 6) takes only that one.
            cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32,
            uFlags: TTF_IDISHWND | TTF_SUBCLASS,
            hwnd: self.hwnd,
            uId: self.hwnd.0 as usize,
            lpszText: PWSTR(text.as_mut_ptr()),
            ..Default::default()
        };
        let lp = Some(LPARAM(&info as *const TTTOOLINFOW as isize));
        // SAFETY: the structure and its text live through both calls; the tooltip copies the text.
        unsafe {
            SendMessageW(self.tooltip, TTM_DELTOOLW, None, lp);
            if self.tip.is_some() {
                SendMessageW(self.tooltip, TTM_ADDTOOLW, None, lp);
            }
        }
    }

    fn write_trace(&mut self) {
        let lines = std::mem::take(&mut self.flyout.trace);
        let Some(file) = self.test.as_ref().and_then(|t| t.trace.clone()) else {
            return;
        };
        let mut text: String = lines.iter().map(|l| format!("{l}\r\n")).collect();
        let scrolled = lines.iter().any(|l| l.starts_with("scroll "));
        if self.flyout.rebuilds != self.rebuilds || scrolled {
            self.rebuilds = self.flyout.rebuilds;
            let items = format!("{file}.items");
            if let Err(e) = std::fs::write(&items, dump(&self.flyout.shown())) {
                crate::app().guard.error(&format!("Writing {items}"), &e.to_string());
            }
            text += &format!("layout {items}\r\n");
        }
        if text.is_empty() {
            return;
        }
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)
            .and_then(|mut f| f.write_all(text.as_bytes()));
        if let Err(e) = written {
            crate::app().guard.error(&format!("Writing {file}"), &e.to_string());
        }
    }

    fn paint(&mut self) {
        let Some(painter) = self.painter.clone() else { return };
        if !self.flyout.visible {
            return;
        }
        if self.target.is_none() {
            let mut client = RECT::default();
            // SAFETY: the rectangle is a local; the properties are locals that outlive the call.
            self.target = unsafe {
                let _ = GetClientRect(self.hwnd, &mut client);
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    // Pixels, not DIPs: the painter scales everything itself, as the C# flyout does.
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: self.hwnd,
                    pixelSize: D2D_SIZE_U {
                        width: client.right.max(1) as u32,
                        height: client.bottom.max(1) as u32,
                    },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                painter.factory().CreateHwndRenderTarget(&props, &hwnd_props).ok()
            };
        }
        let Some(target) = &self.target else { return };
        let f = &self.flyout;
        let frame = Frame {
            win11: self.rounded,
            thumb: f.thumb(),
            turn: (f.now / 0.85).fract(), // a spinner goes round once in 0.85 s
            rolls: Some(&f.rolls),
        };
        let (shown, view) = (f.shown(), f.paint_view());
        // SAFETY: the target is alive and drawn between its own BeginDraw and EndDraw.
        let ended = unsafe {
            target.BeginDraw();
            let painted = painter.paint(target, &shown, &view, &self.palette, &frame, &|it| f.look(it));
            let ended = target.EndDraw(None, None);
            painted.and(ended)
        };
        if let Err(e) = ended {
            if e.code() == D2DERR_RECREATE_TARGET {
                self.target = None; // the display device went: made again at the next paint
            } else {
                crate::app().guard.error("Painting the flyout", &e.to_string());
            }
        }
    }

    /// Windows' colours changed: read again (unless they are made up) and built again in them.
    fn restyle(&mut self) {
        if self.theme.is_none() {
            self.palette = colour::load();
        }
        self.flyout.restyle();
    }

    /// An event, now or after the state came free (deferred).
    fn on(&mut self, e: Event, deferred: bool) {
        match e {
            Event::Deactivated => {
                // Sent while it was opening, and it has the foreground again since: nothing to close.
                // SAFETY: no arguments.
                if deferred && unsafe { GetForegroundWindow() } == self.hwnd {
                    return;
                }
                self.flyout.deactivated();
            }
            // Alt+F4: it closes, as the form would, but the window stays for the next open.
            Event::Close => self.flyout.dismiss(true),
            Event::Motion => read_motion(),
            Event::Screen => {
                self.read_monitor();
                self.flyout.restyle();
            }
            Event::Colours => self.restyle(), // high contrast, the light or dark mode, or the accent colour
        }
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        if let Some(e) = event(msg, wparam, lparam) {
            self.on(e, false);
            // The activation goes on to Windows too, which gives the keyboard focus with it.
            return (msg != WM_ACTIVATE).then_some(LRESULT(0));
        }
        let point = || ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                // SAFETY: the window is this thread's; the paint structure is a local, ended below.
                unsafe { BeginPaint(self.hwnd, &mut ps) };
                self.paint();
                // SAFETY: ends the paint begun above with the same structure.
                unsafe {
                    let _ = EndPaint(self.hwnd, &ps);
                }
            }
            WM_ERASEBKGND => return Some(LRESULT(1)), // the paint covers all of it
            WM_ACCESS => {
                for asked in access::take_asked() {
                    self.flyout.asked(asked);
                }
            }
            WM_SIZE => {
                if let Some(target) = &self.target {
                    let size = D2D_SIZE_U {
                        width: (lparam.0 & 0xFFFF) as u32,
                        height: ((lparam.0 >> 16) & 0xFFFF) as u32,
                    };
                    // SAFETY: the size is a local; the target is alive.
                    if unsafe { target.Resize(&size) }.is_err() {
                        self.target = None;
                    }
                }
            }
            WM_TIMER => {
                let dt = self.flyout.now - self.last_tick;
                self.last_tick = self.flyout.now;
                self.flyout.tick(dt);
            }
            WM_KEYDOWN => {
                let key = match VIRTUAL_KEY(wparam.0 as u16) {
                    VK_ESCAPE => Key::Escape,
                    VK_TAB => Key::Tab,
                    VK_UP => Key::Up,
                    VK_DOWN => Key::Down,
                    VK_LEFT => Key::Left,
                    VK_RIGHT => Key::Right,
                    VK_PRIOR => Key::PageUp,
                    VK_NEXT => Key::PageDown,
                    VK_HOME => Key::Home,
                    VK_END => Key::End,
                    VK_RETURN => Key::Enter,
                    VK_BACK => Key::Back,
                    VK_SPACE => Key::Space,
                    _ => return None,
                };
                // Bit 30: the key was already down (auto-repeat).
                self.flyout.repeat = lparam.0 & 0x4000_0000 != 0;
                // SAFETY: reads the keyboard's state for this message; no pointers.
                let (ctrl, shift) = unsafe { (GetKeyState(VK_CONTROL.0 as i32) < 0, GetKeyState(VK_SHIFT.0 as i32) < 0) };
                if !self.flyout.key(key, ctrl, shift) {
                    return None;
                }
            }
            WM_CHAR => {
                let unit = wparam.0 as u16;
                if (0xD800..0xDC00).contains(&unit) {
                    self.high_surrogate = unit;
                    return Some(LRESULT(0));
                }
                let units = if (0xDC00..0xE000).contains(&unit) {
                    vec![std::mem::take(&mut self.high_surrogate), unit]
                } else {
                    vec![unit]
                };
                if let Some(Ok(c)) = char::decode_utf16(units).next() {
                    self.flyout.typed(c);
                }
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: the structure is a local whose size is given.
                    self.tracking = unsafe { TrackMouseEvent(&mut track) }.is_ok();
                }
                self.flyout.mouse_move(point());
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.flyout.mouse_leave();
            }
            WM_LBUTTONDOWN => {
                // SAFETY: the window is this thread's: the drag on the slider follows the mouse outside it.
                unsafe { SetCapture(self.hwnd) };
                self.flyout.mouse_down(point());
            }
            WM_LBUTTONUP => {
                // SAFETY: lets go of the capture taken at the press.
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.flyout.mouse_up(point());
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let (x, y) = point();
                let mut at = POINT { x, y }; // on the screen
                let mut lines = 3u32;
                // SAFETY: the point and the number are locals.
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut at);
                    let _ = SystemParametersInfoW(
                        SPI_GETWHEELSCROLLLINES,
                        0,
                        Some(&mut lines as *mut u32 as *mut c_void),
                        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                    );
                }
                // WHEEL_PAGESCROLL (all ones): a screen at a time, which `wheel_step` takes as -1.
                let lines = if lines == u32::MAX { -1 } else { lines.min(1000) as i32 };
                self.flyout.wheel((at.x, at.y), delta, lines);
            }
            // The C# flyout has no WM_DPICHANGED handling, and WinForms on .NET Framework without the DpiAwareness
            // config key leaves it to DefWindowProc, which neither moves nor sizes the window: it keeps the scale it
            // opened with, where it placed itself, until the next open reads the monitor's scale again.
            WM_DPICHANGED => return None,
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // A panic must never unwind into Windows: it is logged (D-011), the flyout hides, and the app carries on.
    let handled = crate::carry_on(|| {
        // A screen reader asks for the window's contents: answered even while the flyout is busy, since making
        // the object reads nothing of its state. Other objects (the window's frame) are Windows' own.
        if msg == WM_GETOBJECT && lparam.0 as i32 == OBJID_CLIENT.0 {
            return Some(access::answer(hwnd, wparam));
        }
        // A screen reader's call, brought from COM's worker thread: it looks at the state itself, shared.
        if msg == WM_ACCESS_CALL {
            access::run_waiting();
            return Some(LRESULT(0));
        }
        if let Some(r) = test_message(msg, wparam) {
            return r;
        }
        if WINDOW.with(|cell| cell.try_borrow_mut().is_err()) {
            // Sent while the state is in use: what matters is kept for when it is free, not lost.
            let e = event(msg, wparam, lparam)?;
            LATER.with(|q| {
                let mut q = q.borrow_mut();
                if q.last() != Some(&e) {
                    q.push(e);
                }
            });
            // WM_CLOSE to Windows would destroy the window; the activation goes on to Windows as always.
            return (msg == WM_CLOSE).then_some(LRESULT(0));
        }
        with(|w| {
            let handled = w.handle(msg, wparam, lparam);
            // Painting itself must not ask for another paint; whatever else the flyout handled may have changed it.
            w.dirty |= handled.is_some() && msg != WM_PAINT && msg != WM_ERASEBKGND;
            handled
        })
        .flatten()
    });
    match handled {
        Some(Some(r)) => r,
        // SAFETY: what the flyout leaves alone goes to Windows' default handling, with Windows' own arguments.
        Some(None) => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        None => {
            hide_after_panic(hwnd);
            LRESULT(0)
        }
    }
}

/// After a panic the flyout's state may be half-changed: it is closed at once, and the next open starts afresh.
fn hide_after_panic(hwnd: HWND) {
    let closed = crate::carry_on(|| with(|w| w.flyout.dismiss(true)));
    if closed.flatten().is_none() {
        // SAFETY: the window is this thread's own.
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// `--flyout-sample`'s messages: toggle, another state and sync, a panic. They call what the engine would.
fn test_message(msg: u32, wparam: WPARAM) -> Option<Option<LRESULT>> {
    let ids = WINDOW.with(|cell| {
        let state = cell.try_borrow().ok()?;
        let t = state.as_ref()?.test.as_ref()?;
        Some((t.toggle, t.sync, t.panic))
    })?;
    match msg {
        // Through `ui::`, as the engine calls them.
        _ if msg == ids.0 => super::toggle(),
        _ if msg == ids.1 => {
            let states = ["running", "stretch", "grace", "recording", "paused", "idle"];
            let mut snap = sample(states.get(wparam.0).copied().unwrap_or("idle"));
            sample::in_dir(&mut snap, &crate::app().data.dir.to_string_lossy());
            sample::hold(snap);
            super::sync();
        }
        // wParam 2: the accessible object's next call panics instead, to see that it stays inside.
        _ if msg == ids.2 && wparam.0 == 2 => access::panic_next(),
        _ if msg == ids.2 => panic!("a panic in the flyout, asked for by HdrSwitch.TestPanic"),
        _ => return None,
    }
    Some(Some(LRESULT(0)))
}

/// `HdrSwitch.exe --flyout-sample <state> [--theme dark|light|hc] [--no-nvidia] [--no-update] [--trace file]
/// [--stay]`: only the flyout, over the made-up state, with a host that changes that state in memory. It opens at
/// once and the process ends when it closes (with `--stay`, when Exit is clicked). Never part of a normal run.
pub fn flyout_sample(args: &[String]) -> i32 {
    let mut snap = sample(arg(args, "--flyout-sample").unwrap_or("running"));
    dress(&mut snap, args);
    sample::in_dir(&mut snap, &crate::app().data.dir.to_string_lossy());
    sample::hold(snap);
    let test = Test::new(arg(args, "--trace").map(String::from), has(args, "--stay"));
    super::start(sample::host());
    let theme = arg(args, "--theme").map(String::from);
    let made = with(|w| {
        w.palette = theme.as_deref().map_or(w.palette, Palette::sample);
        w.theme = theme;
        w.test = Some(test);
    });
    if made.is_none() {
        return 1; // error.log says why
    }
    super::toggle();
    crate::tray::run();
    super::stop();
    0
}
