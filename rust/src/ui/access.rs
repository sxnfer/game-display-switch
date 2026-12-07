//! The flyout to a screen reader (D-019): one MSAA `IAccessible` object for the window, made the first time a
//! client asks (`WM_GETOBJECT`), whose children are simple child ids 1..n. Every answer comes from `flyout.rs`
//! at the moment of the call (`Flyout::child`, `child_at`, `focused_child`, `ask`); this file only turns them into
//! COM. What is about the panel itself and not about its items – its state, place, parent, the way to its
//! siblings – comes from Windows' own object for the window, as WinForms' `ControlAccessibleObject` gets it.
//!
//! The object holds no state of the flyout's and never keeps it borrowed: a call that arrives while the flyout is
//! busy or after the window has gone is refused with an HRESULT, never a panic. What a screen
//! reader asks the flyout to do (a default action, a selection) is queued and done from the window's own message,
//! after the call has returned, as the C# flyout does it with `BeginInvoke`.
//!
//! Made with `windows::core::implement_decl!`, not `#[implement]`: that attribute's expansion names the
//! `windows_core` crate, which would have to become a dependency of its own. The declared object is always agile
//! (it hands out the free-threaded marshaler), so COM runs a call from another process – every screen reader's –
//! on an RPC worker thread, not in the UI thread's apartment. Each call is therefore carried to the UI thread with
//! SendMessage (`on_ui_thread`) and runs there, where the flyout lives, while the caller's thread waits.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use windows::core::{implement_decl, Error, IUnknownImpl, Interface, Result, BSTR, GUID, PCWSTR};
use windows::Win32::Foundation::{CO_E_OBJNOTCONNECTED, E_FAIL, E_INVALIDARG, E_NOTIMPL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{IDispatch, IDispatch_Impl, ITypeInfo, DISPATCH_FLAGS, DISPPARAMS, EXCEPINFO};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::{VARIANT, VT_EMPTY, VT_I4};
use windows::Win32::UI::Accessibility::{CreateStdAccessibleObject, IAccessible, IAccessible_Impl, LresultFromObject, NotifyWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, PostMessageW, SendMessageW, OBJID_CLIENT, WM_APP};

use super::flyout::{navigate, Asked, Child, FIRST_CHILD, LAST_CHILD};
use super::layout::ROLE_DIALOG;

/// Posted to the window when a screen reader asked for something: done from there, outside the call.
pub const WM_ACCESS: u32 = WM_APP + 1;
/// Sent to the window by a COM worker thread: run the waiting call (`run_waiting`).
pub const WM_ACCESS_CALL: u32 = WM_APP + 2;

/// The panel's name (the C# `PanelAccess.Name`).
const NAME: &str = "Display Switch";

thread_local! {
    /// The one object, made at the first `WM_GETOBJECT` and handed out again after (WinForms keeps its own too).
    static OBJECT: RefCell<Option<IAccessible>> = const { RefCell::new(None) };
    static ASKED: RefCell<Vec<Asked>> = const { RefCell::new(Vec::new()) };
    /// Test runs only (`--flyout-sample`): the next call panics, to show the panic stays inside.
    static PANIC_NEXT: Cell<bool> = const { Cell::new(false) };
}

/// The answer to `WM_GETOBJECT` for `OBJID_CLIENT`.
pub fn answer(hwnd: HWND, wparam: WPARAM) -> LRESULT {
    let object = OBJECT.with(|o| {
        o.borrow_mut()
            .get_or_insert_with(|| Access { hwnd: hwnd.0 as isize }.into())
            .clone()
    });
    // SAFETY: the object is alive through the call, which takes its own reference.
    unsafe { LresultFromObject(&IAccessible::IID, wparam, &object) }
}

/// The window is going: the object is let go. A client that still holds it gets "not connected" from then on.
pub fn forget() {
    OBJECT.with(|o| o.borrow_mut().take());
    ASKED.with(|q| q.borrow_mut().clear());
}

/// What screen readers asked for since the window last looked, in order.
pub fn take_asked() -> Vec<Asked> {
    ASKED.with(|q| std::mem::take(&mut *q.borrow_mut()))
}

/// Raises the flyout's WinEvents, once its state is free again: an in-context hook may call back at once.
pub fn raise(hwnd: HWND, events: &[(u32, i32)]) {
    for &(event, child) in events {
        // SAFETY: plain values; the window is this thread's own.
        unsafe { NotifyWinEvent(event, hwnd, OBJID_CLIENT.0, child) };
    }
}

pub fn panic_next() {
    PANIC_NEXT.set(true);
}

/// A call waiting for the UI thread: the address of a `&mut dyn FnMut()` on the waiting thread's stack, 0 when
/// none. A message carries no pointer, so a message sent by another program can at most run a waiting call early,
/// while its thread still waits.
static WAITING: AtomicUsize = AtomicUsize::new(0);
/// One waiting call at a time: COM may bring several at once on its worker threads.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// The window's `WM_ACCESS_CALL`: runs the waiting call, on the UI thread.
pub fn run_waiting() {
    let at = WAITING.swap(0, Ordering::SeqCst);
    if at != 0 {
        // SAFETY: set by `on_ui_thread`, whose thread is blocked in SendMessageW until this returns; swapped to 0,
        // so it runs once.
        unsafe { (*(at as *mut &mut dyn FnMut()))() };
    }
}

/// Runs work on the window's (UI) thread and hands back its result. The object is agile (`implement_decl!` has
/// no other kind), so COM runs a call from another process on one of its worker threads; the flyout lives on the
/// UI thread only. None: the window has gone.
fn on_ui_thread<R>(hwnd: HWND, work: impl FnOnce() -> R) -> Option<R> {
    // SAFETY: plain calls; a window that is gone gives thread 0.
    let (owner, me) = unsafe { (GetWindowThreadProcessId(hwnd, None), GetCurrentThreadId()) };
    if owner == 0 {
        return None;
    }
    if owner == me {
        return Some(work());
    }
    let (mut work, mut result) = (Some(work), None);
    let mut call = || result = work.take().map(|w| w());
    let mut call: &mut dyn FnMut() = &mut call;
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    WAITING.store(&mut call as *mut &mut dyn FnMut() as usize, Ordering::SeqCst);
    // SAFETY: a message with no pointer in it; it returns once the UI thread has handled it (or the window is
    // gone, and then the call is taken back below before its frame ends).
    unsafe { SendMessageW(hwnd, WM_ACCESS_CALL, None, None) };
    WAITING.store(0, Ordering::SeqCst);
    result
}

/// A child id: VT_I4, or VT_EMPTY for the object itself (as WinForms takes a missing one).
fn id(v: &VARIANT) -> Result<i32> {
    match v.vt() {
        VT_EMPTY => Ok(0),
        VT_I4 => i32::try_from(v),
        _ => Err(E_INVALIDARG.into()),
    }
}

fn text(s: Option<&str>) -> BSTR {
    s.map_or_else(BSTR::new, BSTR::from)
}

struct Access {
    hwnd: isize, // an HWND is not Send; the number is
}

implement_decl! { impl Access as Access_Impl: [IAccessible] }

impl Access {
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut c_void)
    }

    /// Every method's body, run on the UI thread. A panic is logged and answered with E_FAIL: it never unwinds
    /// into the caller (D-011). "Not connected" once the window has gone.
    fn guarded<R>(&self, work: impl FnOnce() -> Result<R>) -> Result<R> {
        let run = || {
            crate::carry_on(|| {
                if PANIC_NEXT.take() {
                    panic!("a panic in the flyout's accessible object, asked for by HdrSwitch.TestPanic");
                }
                work()
            })
            .unwrap_or_else(|| Err(E_FAIL.into()))
        };
        on_ui_thread(self.hwnd(), run).unwrap_or_else(|| Err(CO_E_OBJNOTCONNECTED.into()))
    }

    /// The child a VARIANT names, as it is now; None: the object itself. A child id that is no longer there is
    /// E_INVALIDARG, as WinForms answers it.
    fn child(&self, v: &VARIANT) -> Result<Option<Child>> {
        match id(v)? {
            0 => Ok(None),
            n => super::window::read(self.hwnd(), |f| f.child(n))?
                .map(Some)
                .ok_or_else(|| E_INVALIDARG.into()),
        }
    }

    /// Windows' own object for the window's client area: what WinForms asks about the panel itself.
    fn standard(&self) -> Result<IAccessible> {
        let mut object: Option<IAccessible> = None;
        // SAFETY: the out pointer is a local Option of the interface asked for, which is pointer sized.
        unsafe {
            CreateStdAccessibleObject(
                self.hwnd(),
                OBJID_CLIENT.0,
                &IAccessible::IID,
                &mut object as *mut Option<IAccessible> as *mut *mut c_void,
            )?
        };
        object.ok_or_else(|| E_FAIL.into())
    }

    /// Queues what a screen reader asked for and has the window do it after this call.
    fn ask(&self, v: &VARIANT, select: Option<u32>) -> Result<()> {
        let n = id(v)?;
        let asked = super::window::read(self.hwnd(), |f| f.ask(n, select))?.ok_or(Error::from_hresult(E_INVALIDARG))?;
        if asked.is_empty() {
            return Ok(());
        }
        ASKED.with(|q| q.borrow_mut().extend(asked));
        // SAFETY: a plain message to this thread's own window.
        unsafe { PostMessageW(Some(self.hwnd()), WM_ACCESS, WPARAM(0), LPARAM(0)) }
    }
}

// What a client that uses the vtable needs; IDispatch's late binding is not offered (no type information).
impl IDispatch_Impl for Access_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }

    fn GetTypeInfo(&self, _: u32, _: u32) -> Result<ITypeInfo> {
        Err(E_NOTIMPL.into())
    }

    fn GetIDsOfNames(&self, _: *const GUID, _: *const PCWSTR, _: u32, _: u32, _: *mut i32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Invoke(
        &self,
        _: i32,
        _: *const GUID,
        _: u32,
        _: DISPATCH_FLAGS,
        _: *const DISPPARAMS,
        _: *mut VARIANT,
        _: *mut EXCEPINFO,
        _: *mut u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IAccessible_Impl for Access_Impl {
    fn accParent(&self) -> Result<IDispatch> {
        // SAFETY: a call on a live COM object.
        self.guarded(|| unsafe { self.standard()?.accParent() })
    }

    fn accChildCount(&self) -> Result<i32> {
        self.guarded(|| super::window::read(self.hwnd(), |f| f.child_count()))
    }

    /// Simple children: S_FALSE and no object, so the client asks the parent with the child id.
    fn get_accChild(&self, v: &VARIANT) -> Result<IDispatch> {
        self.guarded(|| match self.child(v)? {
            None => self.to_object().cast(),
            Some(_) => Err(Error::from_hresult(windows::Win32::Foundation::S_FALSE)),
        })
    }

    fn get_accName(&self, v: &VARIANT) -> Result<BSTR> {
        self.guarded(|| Ok(text(self.child(v)?.map_or(Some(NAME.to_string()), |c| c.name).as_deref())))
    }

    fn get_accValue(&self, v: &VARIANT) -> Result<BSTR> {
        self.guarded(|| match self.child(v)? {
            // SAFETY: a call on a live COM object.
            None => unsafe { self.standard()?.get_accValue(v) },
            Some(c) => Ok(text(c.value.as_deref())),
        })
    }

    fn get_accDescription(&self, v: &VARIANT) -> Result<BSTR> {
        self.guarded(|| match self.child(v)? {
            // SAFETY: a call on a live COM object.
            None => unsafe { self.standard()?.get_accDescription(v) },
            Some(c) => Ok(text(c.description.as_deref())),
        })
    }

    fn get_accRole(&self, v: &VARIANT) -> Result<VARIANT> {
        self.guarded(|| Ok(VARIANT::from(self.child(v)?.map_or(ROLE_DIALOG, |c| c.role) as i32)))
    }

    fn get_accState(&self, v: &VARIANT) -> Result<VARIANT> {
        self.guarded(|| match self.child(v)? {
            // SAFETY: a call on a live COM object.
            None => unsafe { self.standard()?.get_accState(v) },
            Some(c) => Ok(VARIANT::from(c.state as i32)),
        })
    }

    fn get_accHelp(&self, v: &VARIANT) -> Result<BSTR> {
        self.guarded(|| match self.child(v)? {
            // SAFETY: a call on a live COM object.
            None => unsafe { self.standard()?.get_accHelp(v) },
            Some(_) => Ok(BSTR::new()),
        })
    }

    fn get_accHelpTopic(&self, file: *mut BSTR, v: &VARIANT) -> Result<i32> {
        self.guarded(|| match self.child(v)? {
            // SAFETY: a call on a live COM object, with the caller's out pointer.
            None => unsafe { self.standard()?.get_accHelpTopic(file, v) },
            Some(_) => {
                if !file.is_null() {
                    // SAFETY: the caller's out pointer, written without reading what it held.
                    unsafe { file.write(BSTR::new()) };
                }
                Ok(-1)
            }
        })
    }

    fn get_accKeyboardShortcut(&self, v: &VARIANT) -> Result<BSTR> {
        self.guarded(|| match self.child(v)? {
            // SAFETY: a call on a live COM object.
            None => unsafe { self.standard()?.get_accKeyboardShortcut(v) },
            Some(_) => Ok(BSTR::new()),
        })
    }

    fn accFocus(&self) -> Result<VARIANT> {
        self.guarded(|| Ok(VARIANT::from(super::window::read(self.hwnd(), |f| f.focused_child())?)))
    }

    fn accSelection(&self) -> Result<VARIANT> {
        // SAFETY: a call on a live COM object.
        self.guarded(|| unsafe { self.standard()?.accSelection() })
    }

    fn get_accDefaultAction(&self, v: &VARIANT) -> Result<BSTR> {
        self.guarded(|| match self.child(v)? {
            // SAFETY: a call on a live COM object.
            None => unsafe { self.standard()?.get_accDefaultAction(v) },
            Some(c) => Ok(text(c.default_action)),
        })
    }

    fn accSelect(&self, flags: i32, v: &VARIANT) -> Result<()> {
        self.guarded(|| match id(v)? {
            // SAFETY: a call on a live COM object.
            0 => unsafe { self.standard()?.accSelect(flags, v) },
            _ => self.ask(v, Some(flags as u32)),
        })
    }

    fn accLocation(&self, x: *mut i32, y: *mut i32, w: *mut i32, h: *mut i32, v: &VARIANT) -> Result<()> {
        self.guarded(|| match self.child(v)? {
            // SAFETY: a call on a live COM object, with the caller's out pointers.
            None => unsafe { self.standard()?.accLocation(x, y, w, h, v) },
            Some(c) => {
                let r = c.screen;
                for (out, value) in [(x, r.x), (y, r.y), (w, r.width), (h, r.height)] {
                    if !out.is_null() {
                        // SAFETY: the caller's out pointer.
                        unsafe { out.write(value) };
                    }
                }
                Ok(())
            }
        })
    }

    /// From the panel: its first and last child here, every other way by Windows' object. From a child: nowhere,
    /// as WinForms' items answer.
    fn accNavigate(&self, dir: i32, start: &VARIANT) -> Result<VARIANT> {
        self.guarded(|| {
            if self.child(start)?.is_some() {
                return Ok(VARIANT::default());
            }
            let dir = dir as u32;
            if dir != FIRST_CHILD && dir != LAST_CHILD {
                // SAFETY: a call on a live COM object.
                return unsafe { self.standard()?.accNavigate(dir as i32, start) };
            }
            let to = super::window::read(self.hwnd(), |f| navigate(f.child_count(), dir))?;
            Ok(to.map_or_else(VARIANT::default, VARIANT::from))
        })
    }

    fn accHitTest(&self, x: i32, y: i32) -> Result<VARIANT> {
        self.guarded(|| match super::window::read(self.hwnd(), |f| f.child_at((x, y)))? {
            Some(n) => Ok(VARIANT::from(n)),
            // SAFETY: a call on a live COM object: the panel itself when inside it, else nothing.
            None => unsafe { self.standard()?.accHitTest(x, y) },
        })
    }

    fn accDoDefaultAction(&self, v: &VARIANT) -> Result<()> {
        self.guarded(|| match id(v)? {
            // SAFETY: a call on a live COM object.
            0 => unsafe { self.standard()?.accDoDefaultAction(v) },
            _ => self.ask(v, None),
        })
    }

    // Names and values aren't set from outside: accepted and ignored, as WinForms' items do.
    fn put_accName(&self, v: &VARIANT, _: &BSTR) -> Result<()> {
        self.guarded(|| self.child(v).map(|_| ()))
    }

    fn put_accValue(&self, v: &VARIANT, _: &BSTR) -> Result<()> {
        self.guarded(|| self.child(v).map(|_| ()))
    }
}
