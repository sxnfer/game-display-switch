//! The flyout's behaviour without a window: what it shows, where it sits, what every click, key, wheel turn and
//! frame of time does to it, and what it sends to the engine. The window (`window.rs`) only hands it the mouse,
//! the keys and the time, and shows what it says; so all of this runs, and is checked, without Windows. It is the
//! C# `Flyout` and `FlyoutGames` classes' behaviour, with their state in one struct.

use std::borrow::Cow;
use std::collections::HashMap;

use super::games::{library, library_shown, slider_level, step_brightness};
use super::layout::{build, Action, Align, Bg, Draw, Font, Item, Layout, Look, Metrics, Role, Sub, View};
use super::layout::{FOCUSABLE, FOCUSED, OFFSCREEN};
use super::live::{live_state, next_tab, opens_on, Tab};
use super::motion::{self, Spring};
use super::panel::{flyout_corner, flyout_key_action, wheel_pixels, wheel_step, FlyoutKey, FlyoutTrail, Rect};
use super::roll::RollText;
use crate::contract::{Command, Host, Snapshot};

/// How wide and high a text is in a font, on one line or wrapped into a width (`layout::Metrics::measure`).
pub type Measure = Box<dyn Fn(&str, Font, i32) -> (i32, i32)>;

/// The WinEvents the flyout raises for screen readers (oleacc's EVENT_OBJECT_*), where the C# flyout calls
/// `AccessibilityNotifyClients`.
pub const EVENT_FOCUS: u32 = 0x8005;
pub const EVENT_STATECHANGE: u32 = 0x800A;
pub const EVENT_NAMECHANGE: u32 = 0x800C;
pub const EVENT_VALUECHANGE: u32 = 0x800E;

/// The constant's name, for the trace.
pub fn event_name(event: u32) -> &'static str {
    match event {
        EVENT_FOCUS => "EVENT_OBJECT_FOCUS",
        EVENT_STATECHANGE => "EVENT_OBJECT_STATECHANGE",
        EVENT_NAMECHANGE => "EVENT_OBJECT_NAMECHANGE",
        _ => "EVENT_OBJECT_VALUECHANGE",
    }
}

/// accSelect's flags (SELFLAG_*).
pub const TAKE_FOCUS: u32 = 1;
pub const TAKE_SELECTION: u32 = 2;

/// accNavigate's directions to the first and last child (NAVDIR_*).
pub const FIRST_CHILD: u32 = 7;
pub const LAST_CHILD: u32 = 8;

/// What a screen reader gets for one child of the flyout's accessible object, as the C# `ItemAccess` says it.
#[derive(Clone, Debug, PartialEq)]
pub struct Child {
    pub key: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub value: Option<String>,
    pub role: u32,
    pub state: u32,
    pub default_action: Option<&'static str>,
    pub screen: Rect, // where it is on the screen, in pixels
}

/// What a screen reader asked of a child, taken at its call and done afterwards from the window's queue, never
/// inside the call (the C# `BeginInvoke`).
#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    /// The child's click as it was when asked, and the child's key.
    Click(Action, String),
    Focus(String),
}

/// The keys the flyout handles itself (`ProcessDialogKey`, `OnKeyDown`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Escape,
    Tab,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Back,
    Space,
}

/// The springs behind an item's `Look`, kept by its key so they survive a rebuild.
struct Anim {
    hover: Spring,
    press: Spring,
    on: Spring,
    busy: Spring,
    width: Spring,
    shake: Spring,
    seen: bool,
    shaken: bool,
}

impl Anim {
    fn new() -> Anim {
        Anim {
            hover: motion::control(0.0),
            press: motion::control(0.0),
            on: motion::thumb(0.0),
            busy: motion::fade(0.0),
            width: motion::shape(0.0, 0.5),
            shake: motion::shape(0.0, 0.1),
            seen: false,
            shaken: false,
        }
    }

    fn springs(&mut self) -> [&mut Spring; 6] {
        [
            &mut self.hover,
            &mut self.press,
            &mut self.on,
            &mut self.busy,
            &mut self.width,
            &mut self.shake,
        ]
    }
}

/// A program the flyout asks Windows to start: Notepad with a file, Explorer with the folder, or a file opened as
/// Windows opens its kind (argument None).
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub program: String,
    pub argument: Option<String>,
}

fn contains(r: Rect, (x, y): (i32, i32)) -> bool {
    x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
}

/// `"C:\x y"` with its quotes, as the C# flyout hands a path to Notepad and Explorer.
fn quoted(path: &str) -> String {
    format!("\"{path}\"")
}

pub struct Flyout {
    host: Host,
    pub snap: Snapshot,
    programs: Vec<String>,
    got_at: f64, // when the snapshot was taken: the countdown runs on from there
    /// The time now, in seconds, from any fixed start: the window sets it before each call.
    pub now: f64,
    k: f32,
    measure: Measure,
    /// The monitor it opened on: its working area and its bounds (the taskbar is where they differ).
    pub work: Rect,
    pub bounds: Rect,
    pub view: View,
    pub layout: Layout,
    last_tab: Tab, // the tab chosen last while the app runs: it opens there when nothing is going on
    focus: Option<String>,
    keyboard: bool, // the focus ring shows: the keyboard was used since the mouse last moved
    /// The key being handled is held down (auto-repeat): it moves, but never presses.
    pub repeat: bool,
    trail: FlyoutTrail,
    tab_scroll: HashMap<Tab, f64>, // each tab's place, while it is open
    entered: bool,                 // a view was just entered: the keyboard starts on its first row
    returned: bool,                // just back from a view: the keyboard is on the control that opened it
    wheel: i32,                    // what the wheel moved that is less than a pixel
    dragging: bool,                // the slider follows the mouse
    windows_level: i32,            // Windows' SDR level when the page opened, -1 unknown
    hover: Option<usize>,
    pressed: Option<usize>,
    mouse: (i32, i32),
    last_mouse: (i32, i32),
    anims: HashMap<String, Anim>,
    /// Text that rolls when it changes, by the name `paint` draws it under.
    pub rolls: HashMap<String, RollText>,
    foot_kind: &'static str, // the view the footer's rolling line belongs to
    open: Spring,            // 0 hidden → 1 in place: it slides in from the taskbar
    scroll_to: Spring,       // the wheel moves its target, the list follows
    thumb: Spring,           // the scroll bar: there while scrolling, gone 0.8 s later
    card_h: Spring,          // the status card's height: it grows instead of jumping
    card_view: String,       // the view that height belongs to
    shown_grace: i32,        // the countdown's seconds the status shows
    pub visible: bool,
    closing: bool,
    closed_at: f64,
    thumb_rest_at: Option<f64>,
    bright_save_at: Option<f64>, // keys stepped the slider: saved once they rest
    last_view: String,
    /// Programs to start, for the window to take.
    pub launches: Vec<Launch>,
    /// What happened, one line each, for `--trace`; the window takes them.
    pub trace: Vec<String>,
    /// How many times it was laid out: the window writes the items again when this moves.
    pub rebuilds: u64,
    traced_scroll: i32, // the scroll the trace last showed: a scroll that settles elsewhere is written down
    /// WinEvents to raise (event, child id), for the window to take once the state is free.
    pub events: Vec<(u32, i32)>,
}

impl Flyout {
    pub fn new(host: Host, k: f32, measure: Measure, work: Rect, bounds: Rect) -> Flyout {
        let snap = Snapshot::default();
        let view = View::default();
        let layout = build(
            &snap,
            &view,
            &[],
            &Metrics {
                k,
                work_area_h: work.height,
                measure: &*measure,
            },
        );
        Flyout {
            host,
            snap,
            programs: Vec::new(),
            got_at: 0.0,
            now: 0.0,
            k,
            measure,
            work,
            bounds,
            view,
            layout,
            last_tab: Tab::Live,
            focus: None,
            keyboard: false,
            repeat: false,
            trail: FlyoutTrail::default(),
            tab_scroll: HashMap::new(),
            entered: false,
            returned: false,
            wheel: 0,
            dragging: false,
            windows_level: -1,
            hover: None,
            pressed: None,
            mouse: (-1, -1),
            last_mouse: (i32::MIN, i32::MIN),
            anims: HashMap::new(),
            rolls: HashMap::new(),
            foot_kind: "",
            open: motion::open(0.0),
            scroll_to: motion::scroll(0.0),
            thumb: motion::fade(0.0),
            card_h: motion::shape(0.0, 0.5),
            card_view: String::new(),
            shown_grace: -1,
            visible: false,
            closing: false,
            closed_at: -100.0,
            thumb_rest_at: None,
            bright_save_at: None,
            last_view: String::new(),
            launches: Vec::new(),
            trace: Vec::new(),
            rebuilds: 0,
            traced_scroll: 0,
            events: Vec::new(),
        }
    }

    // Why ties to even: the flyout's lengths are rounded with .NET's Math.Round.
    fn s(&self, v: i32) -> i32 {
        (f64::from(v) * f64::from(self.k)).round_ties_even() as i32
    }

    /// The monitor's scale and the text measure in its fonts. Text measured in the old fonts can't roll on.
    pub fn set_scale(&mut self, k: f32, measure: Measure) {
        if k != self.k {
            self.rolls.clear();
        }
        self.k = k;
        self.measure = measure;
    }

    #[cfg(test)]
    pub fn closing(&self) -> bool {
        self.closing
    }

    // ---- the engine ----

    fn refresh(&mut self) {
        self.snap = (self.host.snapshot)();
        self.programs = (self.host.programs)();
        self.got_at = self.now;
    }

    /// A command, then the state it made (the contract: `send`, then `snapshot`).
    fn send(&mut self, cmd: Command) {
        self.trace.push(format!("sent {cmd:?}"));
        let exit = cmd == Command::Exit;
        (self.host.send)(cmd);
        if !exit {
            self.refresh();
        }
    }

    // ---- open and close ----

    /// The tray icon was clicked: open, or close if it is open.
    pub fn toggle(&mut self) {
        if self.toggle_opens() {
            self.open();
        } else if self.now - self.closed_at >= 0.3 {
            self.dismiss(false);
        }
    }

    /// A toggle now would open it. The click that closed it doesn't: the deactivation comes first and starts the
    /// close, then the tray icon reports the click (C#: within 300 ms of `Dismiss`).
    pub fn toggle_opens(&self) -> bool {
        self.now - self.closed_at >= 0.3 && (!self.visible || self.closing)
    }

    fn open(&mut self) {
        self.view.picking = false;
        self.leave_page();
        self.view.search.clear();
        self.trail.clear();
        self.tab_scroll.clear();
        (self.entered, self.returned) = (false, false);
        self.wheel = 0;
        self.refresh();
        // Live while a game runs or something is held; otherwise the tab used last.
        self.view.tab = opens_on(&self.snap, self.last_tab);
        let was_visible = self.visible; // caught while closing: it turns round from where it is
        self.closing = false;
        self.focus = None;
        self.keyboard = false;
        self.scroll_home();
        self.thumb.snap(0.0);
        self.last_view.clear();
        // Built while still hidden: it opens on what is true now, without replaying what changed.
        self.rebuild();
        motion::opening(&mut self.open);
        if !was_visible {
            self.open.snap(0.0);
        }
        self.open.to(1.0);
        self.visible = true;
        let at = self.corner();
        let tab = format!("{:?}", self.view.tab).to_lowercase();
        self.trace
            .push(format!("shown {} {} {} {} tab={tab}", at.x, at.y, at.width, at.height));
        let motion = if motion::reduced() { "reduced" } else { "full" };
        self.trace.push(format!("motion {motion}"));
    }

    /// Another window took the foreground: it slides away, as the C# form's `OnDeactivate` does.
    pub fn deactivated(&mut self) {
        if self.visible && !self.closing {
            self.trace.push("deactivated".to_string());
            self.dismiss(false);
        }
    }

    /// Closes it: sliding out, or at once (at_once) when something else is about to take the screen.
    pub fn dismiss(&mut self, at_once: bool) {
        if !self.visible {
            return;
        }
        self.closed_at = self.now;
        if at_once || motion::reduced() {
            self.finish();
            return;
        }
        if self.closing {
            return;
        }
        self.closing = true;
        motion::closing(&mut self.open);
        self.open.to(0.0);
    }

    fn finish(&mut self) {
        self.visible = false;
        self.closing = false;
        self.open.snap(0.0);
        (self.hover, self.pressed) = (None, None);
        for a in self.anims.values_mut() {
            a.hover.snap(0.0);
            a.press.snap(0.0);
        }
        self.thumb_rest_at = None;
        self.dragging = false;
        self.commit_brightness(); // a level stepped with the keys just before it closed
        self.trace.push("hidden".to_string());
    }

    /// Something changed while it is open (a game started, a scan finished…).
    pub fn sync(&mut self) {
        if self.visible && !self.closing {
            self.refresh();
            self.rebuild();
        }
    }

    /// Windows' colours changed: built again in them, if it shows.
    pub fn restyle(&mut self) {
        if self.visible && !self.closing {
            self.rebuild();
        }
    }

    /// Where it sits when open: in the corner by the taskbar, 12 px in, like the system flyouts.
    fn corner(&self) -> Rect {
        let size = (self.layout.width, (self.layout.height + self.grow()).max(1));
        let ((x, y), _) = flyout_corner(self.work, self.bounds, size, self.s(12), self.s(24));
        Rect {
            x,
            y,
            width: size.0,
            height: size.1,
        }
    }

    /// Where the window is now: on its way in from the slide offset, or in place. Its bottom stays by the taskbar
    /// while the status card grows, so it grows upwards.
    pub fn place(&self) -> Rect {
        let at = self.corner();
        let ((_, _), (sx, sy)) = flyout_corner(self.work, self.bounds, (at.width, at.height), self.s(12), self.s(24));
        let o = 1.0 - self.open.value.clamp(0.0, 1.0);
        Rect {
            x: at.x + (f64::from(sx) * o).round_ties_even() as i32,
            y: at.y + (f64::from(sy) * o).round_ties_even() as i32,
            ..at
        }
    }

    // ---- building ----

    fn depth(&self) -> i32 {
        match (&self.view.page, self.view.sub) {
            _ if self.view.picking => 1,
            (None, _) => 0,
            (Some(_), Some(_)) => 2,
            (Some(_), None) => 1,
        }
    }

    fn since_ms(&self) -> i32 {
        ((self.now - self.got_at) * 1000.0).round().clamp(0.0, f64::from(i32::MAX)) as i32
    }

    fn page_game(&self) -> Option<&crate::contract::Game> {
        let exe = self.view.page.as_ref()?;
        self.snap.games.iter().find(|g| &g.exe == exe)
    }

    fn rebuild(&mut self) {
        // A stretch list whose game lost its area (resolutions.txt edited) closes (`Settle`).
        if self.view.sub == Some(Sub::Stretch) && self.page_game().is_none_or(|g| g.area.is_none()) {
            self.view.sub = None;
        }
        if self.depth() > 0 {
            self.view.tab = Tab::Games; // the games' own views live under their tab
        }
        self.view.since_ms = self.since_ms();
        self.view.scroll = self.scroll_to.value.round_ties_even() as i32;
        let metrics = Metrics {
            k: self.k,
            work_area_h: self.work.height,
            measure: &*self.measure,
        };
        let layout = build(&self.snap, &self.view, &self.programs, &metrics);
        // What a screen reader was told last, by key, for `tell`.
        let before: HashMap<String, Said> = self
            .layout
            .items
            .iter()
            .filter_map(|it| Some((it.key.clone()?, said(it))))
            .collect();
        self.layout = layout;
        let max = f64::from(self.layout.scroll_max);
        if self.scroll_to.target > max {
            self.scroll_to.snap(max);
        }
        self.layout.scroll = (self.scroll_to.value.round_ties_even() as i32).clamp(0, self.layout.scroll_max);
        self.shown_grace = live_state(&self.snap, self.view.since_ms).grace_left;

        // Another view starts at its own height: nothing to grow from.
        let view = format!("{:?}:{}", self.view.tab, self.depth());
        let card = f64::from(self.layout.card.height);
        if self.visible && !self.closing && view == self.card_view {
            self.card_h.to(card);
        } else {
            self.card_h.snap(card);
        }
        self.card_view = view;

        // The springs follow the new items: kept by key, new ones start where they belong, old ones go.
        let live = self.visible && !self.closing;
        for a in self.anims.values_mut() {
            a.seen = false;
        }
        let k = f64::from(self.k);
        for it in &self.layout.items {
            let Some(key) = &it.key else { continue };
            let fresh = !self.anims.contains_key(key);
            let a = self.anims.entry(key.clone()).or_insert_with(Anim::new);
            a.seen = true;
            let unit = |on: bool| if on { 1.0 } else { 0.0 };
            if self.visible && !fresh {
                a.on.to(unit(it.on));
                a.busy.to(unit(it.busy));
                a.width.to(f64::from(it.width));
                if it.shake && !a.shaken && !motion::reduced() {
                    a.shake.velocity = 520.0 * k; // the shape spring brings it back with a wobble
                }
            } else {
                a.on.snap(unit(it.on));
                a.busy.snap(unit(it.busy));
                a.width.snap(f64::from(it.width));
            }
            a.shaken = it.shake;
        }
        self.anims.retain(|_, a| a.seen);

        // Text that rolls to its new value; only while it shows: it opens on what is true now.
        let foot = match (&self.view.page, self.view.sub) {
            _ if self.view.picking => "list",
            (Some(_), Some(_)) => "list",
            (Some(_), None) => "page",
            (None, _) if self.view.tab == Tab::Games => "count",
            _ => "other",
        };
        if foot != self.foot_kind {
            self.rolls.remove("foot");
            self.foot_kind = foot;
        }
        for r in self.rolls.values_mut() {
            r.seen = false;
        }
        let measure = &self.measure;
        for (key, text, font) in roll_texts(&self.layout) {
            let m = |s: &str| measure(s, font, 0).0 as f32;
            match self.rolls.get_mut(&key) {
                Some(r) if live => r.set(&text, &m),
                Some(r) => r.snap(&text, &m),
                None => {
                    let mut r = RollText::default();
                    r.snap(&text, &m);
                    self.rolls.insert(key.clone(), r);
                }
            }
            if let Some(r) = self.rolls.get_mut(&key) {
                r.seen = true;
            }
        }
        self.rolls.retain(|_, r| r.seen);

        self.pressed = None;
        let (into, out_of) = (self.entered, self.returned);
        (self.entered, self.returned) = (false, false);
        let first_row = self.layout.items.iter().position(|it| it.scrolls && it.click.is_some());
        let focus = self.focus_index();
        if let (true, true, Some(i)) = (into, self.keyboard, first_row) {
            self.set_focus(i); // a view opened: the keyboard starts on its first row
        } else if let (true, true, Some(i)) = (out_of, self.keyboard, focus) {
            self.set_focus(i); // back: on the control that opened it, scrolled into view
        } else if focus.is_none() && self.focus.is_some() && self.keyboard {
            self.move_focus(0, false); // its control went: start at the top
        }
        self.tell(&before);
        self.hover = if self.visible { self.hit(self.mouse) } else { None };
        self.aim();

        let name = self.view_name();
        if name != self.last_view {
            self.trace.push(format!("view {name}"));
            self.last_view = name;
        }
        self.rebuilds += 1;
        self.traced_scroll = self.layout.scroll;
    }

    /// What is showing, for the trace.
    fn view_name(&self) -> String {
        let v = &self.view;
        match (&v.page, v.sub) {
            _ if v.picking => "add".to_string(),
            (Some(g), Some(Sub::Res)) => format!("res {g}"),
            (Some(g), Some(Sub::Stretch)) => format!("stretch {g}"),
            (Some(g), None) => format!("game {g}{}", if v.bright_open { " brightness" } else { "" }),
            (None, _) => match v.tab {
                Tab::Live => "live".to_string(),
                Tab::Settings => "settings".to_string(),
                Tab::Games if v.search.is_empty() => "games".to_string(),
                Tab::Games => format!("games search {}", v.search),
            },
        }
    }

    // ---- what the window draws ----

    /// How far the status card's animated height is from its full height: negative while it grows.
    fn grow(&self) -> i32 {
        self.card_h.value.round_ties_even() as i32 - self.layout.card.height
    }

    /// The layout where everything is right now: what is below the status card moved with its height.
    pub fn shown(&self) -> Cow<'_, Layout> {
        let g = self.grow();
        if g == 0 {
            return Cow::Borrowed(&self.layout);
        }
        let mut l = self.layout.clone();
        for it in &mut l.items {
            if it.below || it.scrolls {
                it.rect.y += g;
            }
        }
        l.list_clip.y += g;
        l.height += g;
        Cow::Owned(l)
    }

    /// The view as `paint` takes it: the focus only while its ring shows (a text box shows it always).
    pub fn paint_view(&self) -> View {
        let focus = self.focus_index().and_then(|i| self.layout.items[i].key.clone());
        View {
            focus: focus.filter(|key| self.keyboard || key == "search"),
            ..self.view.clone()
        }
    }

    /// How an item looks right now.
    pub fn look(&self, it: &Item) -> Look {
        match it.key.as_ref().and_then(|key| self.anims.get(key)) {
            Some(a) => Look {
                hover: a.hover.value,
                press: a.press.value,
                on: a.on.value,
                busy: a.busy.value,
                width: a.width.value,
                shake: a.shake.value,
            },
            None => Look::rest(it, false),
        }
    }

    /// How visible the scroll bar is.
    pub fn thumb(&self) -> f64 {
        self.thumb.value
    }

    /// The tooltip of the item under the mouse.
    pub fn tip(&self) -> Option<&str> {
        self.hover.and_then(|i| self.layout.items.get(i)).and_then(|it| it.tip.as_deref())
    }

    // ---- time ----

    fn moving(&self) -> bool {
        [&self.open, &self.scroll_to, &self.thumb, &self.card_h].iter().any(|s| s.moving())
            || self
                .anims
                .values()
                .any(|a| a.busy.value > 0.01 || [&a.hover, &a.press, &a.on, &a.busy, &a.width, &a.shake].iter().any(|s| s.moving()))
            || self.rolls.values().any(RollText::moving)
    }

    fn countdown_runs(&self) -> bool {
        self.visible && !self.closing && self.view.tab == Tab::Live && self.depth() == 0 && self.snap.live.grace_left_ms.is_some()
    }

    /// In how many seconds it next needs a tick: 0 while something moves (every frame); None: nothing to do, no
    /// timer. Hidden, never.
    pub fn next_tick(&self) -> Option<f64> {
        if !self.visible {
            return None;
        }
        if self.moving() {
            return Some(0.0);
        }
        // The countdown's status is looked at four times a second, as the C# clock does.
        let clock = self.countdown_runs().then_some(self.now + 0.25);
        [self.thumb_rest_at, self.bright_save_at, clock]
            .into_iter()
            .flatten()
            .reduce(f64::min)
            .map(|at| (at - self.now).max(0.0))
    }

    /// One frame of dt seconds: the window, the list's scrolling, every item's springs, the rolling text, and what
    /// was waiting for its time. True while something still moves.
    pub fn tick(&mut self, dt: f64) -> bool {
        if !self.visible {
            return false;
        }
        if self.thumb_rest_at.is_some_and(|at| self.now >= at) {
            self.thumb_rest_at = None;
            self.thumb.to(0.0);
        }
        if self.bright_save_at.is_some_and(|at| self.now >= at) {
            self.commit_brightness();
            if self.visible && !self.closing {
                self.rebuild();
            }
        }
        if self.countdown_runs() && live_state(&self.snap, self.since_ms()).grace_left != self.shown_grace {
            self.rebuild();
        }
        let mut moving = false;
        for s in [&mut self.open, &mut self.scroll_to, &mut self.thumb, &mut self.card_h] {
            moving |= s.step(dt);
        }
        for a in self.anims.values_mut() {
            for s in a.springs() {
                moving |= s.step(dt);
            }
            moving |= a.busy.value > 0.01; // a spinner keeps turning
        }
        for r in self.rolls.values_mut() {
            moving |= r.step(dt);
        }
        if self.closing && !self.open.moving() {
            self.finish();
            return false;
        }
        let s = (self.scroll_to.value.round_ties_even() as i32).clamp(0, self.layout.scroll_max);
        if s != self.layout.scroll {
            self.layout.scroll = s;
            self.view.scroll = s;
            self.set_hover(self.hit(self.mouse)); // another row is under the mouse now
        }
        if !self.scroll_to.moving() && self.layout.scroll != self.traced_scroll {
            // Once it rests, not every frame: a test reads where the rows are now from `scroll` and the items.
            self.traced_scroll = self.layout.scroll;
            self.trace.push(format!("scroll {}", self.layout.scroll));
        }
        moving
    }

    // ---- the keyboard ----

    fn focusable(&self, i: usize) -> bool {
        !self.closing && self.layout.items.get(i).is_some_and(|it| it.click.is_some() || it.listed)
    }

    fn focus_index(&self) -> Option<usize> {
        let key = self.focus.as_deref()?;
        let i = self.layout.items.iter().position(|it| it.key.as_deref() == Some(key))?;
        self.focusable(i).then_some(i)
    }

    fn index_of(&self, key: &str) -> Option<usize> {
        self.layout.items.iter().position(|it| it.key.as_deref() == Some(key))
    }

    /// To the next (1) or previous (-1) control, round and round; 0: the first one. arrows: Up or Down, which pass
    /// a row's own switch by.
    fn move_focus(&mut self, dir: i32, arrows: bool) {
        let at = self.focus_index();
        let order: Vec<usize> = (0..self.layout.items.len())
            .filter(|&i| self.focusable(i) && (!arrows || !self.layout.items[i].arrow_skip || Some(i) == at))
            .collect();
        if order.is_empty() {
            return;
        }
        let n = order.len() as i32;
        let next = match order.iter().position(|&i| Some(i) == at) {
            Some(here) if dir != 0 => (here as i32 + dir).rem_euclid(n),
            _ if dir < 0 => n - 1,
            _ => 0,
        };
        self.set_focus(order[next as usize]);
    }

    fn set_focus(&mut self, i: usize) {
        if !self.focusable(i) {
            return;
        }
        self.focus = self.layout.items[i].key.clone();
        self.keyboard = true;
        self.scroll_into(i);
        self.trace.push(format!("focus {}", self.focus.as_deref().unwrap_or("")));
        self.raise(EVENT_FOCUS, i);
    }

    /// Scrolls the list so a row the keyboard moved to is in view.
    fn scroll_into(&mut self, i: usize) {
        let it = &self.layout.items[i];
        if !it.scrolls {
            return;
        }
        let clip = self.layout.list_clip;
        let mut to = self.scroll_to.target;
        if f64::from(it.rect.y) - to < f64::from(clip.y) {
            to = f64::from(it.rect.y - clip.y);
        } else if f64::from(it.rect.bottom()) - to > f64::from(clip.bottom()) {
            to = f64::from(it.rect.bottom() - clip.bottom());
        }
        to = to.clamp(0.0, f64::from(self.layout.scroll_max));
        if to == self.scroll_to.target {
            return;
        }
        self.scroll_to.to(to);
        if motion::reduced() {
            self.tick(0.0);
        }
    }

    fn on_key(&self, key: &str) -> bool {
        self.focus_index().is_some_and(|i| self.layout.items[i].key.as_deref() == Some(key))
    }

    fn on_search(&self) -> bool {
        self.on_key("search")
    }

    fn on_slider(&self) -> bool {
        self.focus_index().is_some_and(|i| self.layout.items[i].slider.is_some())
    }

    fn on_tab(&self) -> bool {
        self.focus_index()
            .is_some_and(|i| self.layout.items[i].role == super::layout::Role::Tab)
    }

    /// Typing goes into the search: the library is showing, on the Games tab.
    fn searching(&self) -> bool {
        self.view.tab == Tab::Games && self.depth() == 0 && !self.closing
    }

    /// A key went down. False: not one of the flyout's.
    pub fn key(&mut self, key: Key, ctrl: bool, shift: bool) -> bool {
        use Key::*;
        if !self.visible {
            return false; // hidden, it takes no input: a key posted to its window does nothing
        }
        let plain = !ctrl && !shift;
        let slider = self.on_slider();
        match key {
            // Esc clears the search first, then goes back a view, and closes from a tab. Held down, it stops at
            // the first.
            Escape if plain => {
                if self.repeat {
                    return true;
                }
                if self.searching() && !self.view.search.is_empty() {
                    self.type_text(String::new());
                } else if self.depth() > 0 {
                    self.go_back();
                } else {
                    self.dismiss(false);
                }
            }
            // Ctrl+Tab and Ctrl+Page Down: the next tab, from anywhere in it; with Shift, or Page Up, the one before.
            Tab | PageDown if ctrl && !shift => self.switch_tab(next_tab(self.view.tab, 1), true),
            Tab if ctrl && shift => self.switch_tab(next_tab(self.view.tab, -1), true),
            PageUp if ctrl && !shift => self.switch_tab(next_tab(self.view.tab, -1), true),
            Tab if !ctrl => self.move_focus(if shift { -1 } else { 1 }, false),
            // Up and Down go from row to row, past a row's own switch (Tab reaches that).
            Down if plain => self.move_focus(1, true),
            Up if plain => self.move_focus(-1, true),
            // On a tab, the arrows switch tabs (and the focus goes along); on a slider they move it; Right on a
            // game opens its page; elsewhere they move like Tab.
            Right | Left if plain => {
                let dir = if key == Right { 1 } else { -1 };
                let opens = self.focus_index().filter(|&i| dir > 0 && self.layout.items[i].right_opens);
                if self.on_tab() {
                    self.switch_tab(next_tab(self.view.tab, dir), true);
                } else if slider {
                    self.step_slider(dir);
                } else if let Some(i) = opens {
                    if !self.repeat {
                        self.click(i, false);
                    }
                } else {
                    self.move_focus(dir, false);
                }
            }
            PageUp | PageDown if plain && slider => self.step_slider(if key == PageUp { 10 } else { -10 }),
            End if plain && slider => self.step_slider(100),
            Home if plain && slider => self.step_slider(-100),
            Home if plain => self.move_focus(0, false),
            Enter if plain => {
                if self.on_search() {
                    if !self.repeat {
                        self.open_first_match();
                    }
                } else {
                    self.press(false);
                }
            }
            // Backspace takes a character off the search; elsewhere it goes back a view.
            Back if plain => {
                if self.searching() && !self.view.search.is_empty() {
                    let mut text = self.view.search.clone();
                    text.pop();
                    self.type_text(text);
                } else if !self.repeat && self.depth() > 0 {
                    self.go_back();
                }
            }
            // In the search box Space is a space, typed.
            Space if !self.on_search() => self.press(true),
            _ => return false,
        }
        true
    }

    /// A character typed: on the games list it goes into the search, wherever the keyboard is on it.
    pub fn typed(&mut self, c: char) {
        if !self.visible || !self.searching() || c.is_control() || (c == ' ' && !self.on_search()) {
            return;
        }
        let text = format!("{}{c}", self.view.search);
        self.type_text(text);
    }

    /// The search becomes text: the list filters, starts at the top, and the keyboard is in the box.
    fn type_text(&mut self, text: String) {
        let there = self.on_search();
        self.view.search = text;
        self.scroll_home();
        self.wheel = 0;
        self.focus = Some("search".to_string());
        self.keyboard = true;
        self.rebuild();
        if let (false, Some(i)) = (there, self.index_of("search")) {
            self.set_focus(i);
        }
    }

    /// Enter in the search box: the first game it finds.
    fn open_first_match(&mut self) {
        let first = library_shown(&library(&self.snap), &self.view.search)
            .first()
            .map(|g| g.exe.clone());
        if let Some(exe) = first {
            self.open_page(exe.clone(), &format!("row:{exe}"));
        }
    }

    /// Enter or Space. After the mouse took over the ring is hidden, so the first press only shows where the
    /// keyboard is; a held key presses once, not with every repeat (a switch would flip on and off).
    fn press(&mut self, space: bool) {
        let at = self.focus_index();
        match (flyout_key_action(self.keyboard, self.repeat, at.is_some()), at) {
            (FlyoutKey::Ring, Some(i)) => self.set_focus(i),
            (FlyoutKey::Click, Some(i)) => self.click(i, space),
            _ => {}
        }
    }

    // ---- views ----

    fn scroll_home(&mut self) {
        self.scroll_to.snap(0.0);
        self.layout.scroll = 0;
        self.view.scroll = 0;
    }

    /// Opens a view from the control with this key: the list's place is kept for the way back.
    fn enter_view(&mut self, from: &str) {
        let _ = self.trail.pop(self.depth() - 1); // a view a rebuild closed by itself leaves no step behind
        self.trail.push(from, self.scroll_to.target);
        self.scroll_home();
        self.wheel = 0;
        self.entered = true;
    }

    /// After a view closed (one or more levels): the list back where it was, the focus on what opened it.
    fn back_from_view(&mut self) {
        self.wheel = 0;
        match self.trail.pop(self.depth()) {
            Some((from, at)) => {
                self.scroll_to.snap(at); // the rebuild keeps it within the list
                self.view.scroll = at.round_ties_even() as i32;
                self.focus = Some(from);
                self.returned = true;
            }
            None => self.scroll_home(),
        }
    }

    /// The back button, Backspace and Esc: one view up.
    fn go_back(&mut self) {
        if self.view.sub.is_some() {
            self.view.sub = None;
        } else if self.view.page.is_some() {
            self.leave_page();
        } else {
            self.view.picking = false;
        }
        self.back_from_view();
        self.rebuild();
    }

    /// To another tab (a click, Ctrl+Tab, an arrow on a tab). A games view that is open closes; each tab keeps
    /// where it was scrolled while the flyout stays open. focus_tab: the keyboard moved, so the focus goes to it.
    fn switch_tab(&mut self, t: Tab, focus_tab: bool) {
        if self.depth() == 0 {
            self.tab_scroll.insert(self.view.tab, self.scroll_to.target);
        }
        self.view.picking = false;
        self.leave_page();
        self.trail.clear();
        (self.entered, self.returned) = (false, false);
        self.wheel = 0;
        self.view.tab = t;
        self.last_tab = t;
        self.trace.push(format!("tab {}", format!("{t:?}").to_lowercase()));
        self.scroll_to.snap(self.tab_scroll.get(&t).copied().unwrap_or(0.0));
        self.view.scroll = self.scroll_to.value.round_ties_even() as i32;
        let key = format!("tab:{}", format!("{t:?}").to_lowercase());
        if focus_tab || self.keyboard {
            self.focus = Some(key.clone());
        }
        self.rebuild();
        if let (true, Some(i)) = (focus_tab, self.index_of(&key)) {
            self.set_focus(i);
        }
    }

    fn enter_page(&mut self, exe: String) {
        self.commit_brightness();
        self.view.page = Some(exe);
        self.view.sub = None;
        self.view.bright_open = false;
        self.view.slide_level = None;
        self.windows_level = self.snap.windows_sdr_level.unwrap_or(-1);
    }

    fn leave_page(&mut self) {
        self.commit_brightness();
        self.view.page = None;
        self.view.sub = None;
        self.view.bright_open = false;
        self.view.slide_level = None;
    }

    fn open_page(&mut self, exe: String, from: &str) {
        self.enter_page(exe);
        self.enter_view(from);
        self.rebuild();
    }

    // ---- the brightness slider ----

    /// The level the page shows: the one being dragged or stepped, else the saved one (-1: Windows').
    fn shown_level(&self) -> i32 {
        self.view
            .slide_level
            .unwrap_or_else(|| self.page_game().and_then(|g| g.brightness).unwrap_or(-1))
    }

    /// An arrow, Page Up/Down, Home or End on the slider: shown at once, saved once the keys rest (400 ms).
    fn step_slider(&mut self, delta: i32) {
        self.view.slide_level = Some(step_brightness(self.shown_level(), self.windows_level, delta));
        self.bright_save_at = Some(self.now + 0.4);
        self.rebuild();
    }

    /// The slider under the mouse at x: shown at once, saved when it is let go.
    fn slide(&mut self, x: i32) {
        let Some((from, width)) = self.layout.items.iter().find_map(|it| it.slider) else {
            return;
        };
        self.view.slide_level = Some(slider_level(f64::from(x - from), f64::from(width)));
        self.rebuild();
    }

    /// The level dragged or stepped to is saved – and applied, if the game runs with HDR on – when it differs.
    fn commit_brightness(&mut self) {
        self.bright_save_at = None;
        let Some(level) = self.view.slide_level.take() else { return };
        let Some(exe) = self.view.page.clone() else { return };
        let now = self.page_game().and_then(|g| g.brightness).unwrap_or(-1);
        if level != now {
            self.send(Command::SetBrightness {
                exe,
                level: (level >= 0).then_some(level),
            });
        }
    }

    // ---- clicks ----

    /// The item's click (or, by Space, what Space does on it).
    fn click(&mut self, i: usize, space: bool) {
        let it = &self.layout.items[i];
        let action = if space && it.space.is_some() {
            it.space.clone()
        } else {
            it.click.clone()
        };
        let from = it.key.clone().unwrap_or_default();
        if let Some(action) = action {
            self.act(action, &from);
        }
    }

    fn launch(&mut self, program: &str, argument: Option<String>) {
        self.trace.push(format!(
            "opened {program}{}",
            argument.as_ref().map_or(String::new(), |a| format!(" {a}"))
        ));
        self.launches.push(Launch {
            program: program.to_string(),
            argument,
        });
    }

    fn act(&mut self, action: Action, from: &str) {
        match action {
            Action::Send(cmd) => {
                if matches!(cmd, Command::SetBrightness { .. }) {
                    // "Use Windows' level": what was being stepped is dropped, not saved over it.
                    self.view.slide_level = None;
                    self.bright_save_at = None;
                }
                let exit = cmd == Command::Exit;
                self.send(cmd);
                if !exit {
                    self.rebuild();
                }
            }
            Action::SendBack(cmd) => {
                if self.view.picking {
                    self.view.picking = false;
                } else {
                    self.view.sub = None;
                }
                self.back_from_view();
                self.send(cmd);
                self.rebuild();
            }
            Action::Tab(t) => self.switch_tab(t, false),
            Action::Add => {
                self.view.picking = true;
                self.enter_view(from);
                self.rebuild();
            }
            Action::Page(exe) => self.open_page(exe, from),
            Action::Sub(sub) => {
                self.commit_brightness();
                self.view.sub = Some(sub);
                self.enter_view(from);
                self.rebuild();
            }
            Action::Back => self.go_back(),
            Action::Bright => {
                self.commit_brightness();
                self.view.bright_open = !self.view.bright_open;
                self.rebuild();
            }
            Action::Slide => {} // the mouse moves it, from the press on
            Action::Search => {
                if let Some(i) = self.index_of("search") {
                    self.set_focus(i);
                }
            }
            Action::ClearSearch => self.type_text(String::new()),
            Action::OpenLog => {
                // An empty or missing log opens nothing: the row says so instead (C# `OpenSwitchLog`).
                let file = self.snap.app.switch_log_file.clone();
                let has = std::fs::metadata(&file).is_ok_and(|m| m.len() > 0);
                self.view.log_empty = !has;
                if has {
                    self.dismiss(true); // at once: the editor is about to come to the front
                    self.launch(&file, None);
                } else {
                    self.rebuild();
                }
            }
            Action::OpenFolder => {
                self.dismiss(true); // at once: Explorer is about to come to the front
                let dir = quoted(&self.snap.app.data_dir);
                self.launch("explorer.exe", Some(dir));
            }
            Action::Edit(file) => {
                self.dismiss(true); // at once: Notepad is about to come to the front
                self.launch("notepad.exe", Some(quoted(&file)));
            }
        }
    }

    // ---- the mouse ----

    fn hit(&self, p: (i32, i32)) -> Option<usize> {
        if self.closing {
            return None;
        }
        let l = self.shown();
        l.items
            .iter()
            .enumerate()
            .rev()
            .find(|(_, it)| it.click.is_some() && (!it.scrolls || contains(l.list_clip, p)) && contains(l.on_screen(it), p))
            .map(|(i, _)| i)
    }

    fn set_hover(&mut self, i: Option<usize>) {
        if i != self.hover {
            self.hover = i;
            self.aim();
        }
    }

    /// Points every item's hover and press springs at where the mouse is now.
    fn aim(&mut self) {
        let (hover, pressed) = (self.hover, self.pressed);
        for (i, it) in self.layout.items.iter().enumerate() {
            let Some(a) = it.key.as_ref().and_then(|key| self.anims.get_mut(key)) else {
                continue;
            };
            a.hover.to(if Some(i) == hover { 1.0 } else { 0.0 });
            a.press.to(if Some(i) == hover && hover == pressed { 1.0 } else { 0.0 });
        }
    }

    pub fn mouse_move(&mut self, p: (i32, i32)) {
        if !self.visible {
            return;
        }
        if self.keyboard && p != self.last_mouse {
            self.keyboard = false; // the mouse took over: no ring
        }
        (self.mouse, self.last_mouse) = (p, p);
        if self.dragging {
            self.slide(p.0);
            return;
        }
        self.set_hover(self.hit(p));
    }

    pub fn mouse_leave(&mut self) {
        self.mouse = (-1, -1);
        self.set_hover(None);
    }

    pub fn mouse_down(&mut self, p: (i32, i32)) {
        if !self.visible {
            return;
        }
        self.mouse = p;
        self.pressed = self.hit(p);
        if self.pressed.is_some_and(|i| self.layout.items[i].slider.is_some()) {
            // A slider follows the mouse from the press on; the level is saved when it is let go.
            self.dragging = true;
            self.slide(p.0);
        }
        self.aim();
    }

    pub fn mouse_up(&mut self, p: (i32, i32)) {
        if !self.visible {
            return; // a click posted to the hidden window (after a close, or a panic) sends nothing
        }
        self.mouse = p;
        if self.dragging {
            self.dragging = false;
            self.pressed = None;
            self.commit_brightness();
            self.rebuild();
            return;
        }
        let hit = self.hit(p);
        let click = self.pressed.filter(|&i| hit == Some(i));
        self.pressed = None;
        self.aim();
        if let Some(i) = click {
            self.click(i, false);
        }
    }

    /// The wheel turned by delta (120 a notch) over p; lines: Windows' "lines to scroll" (-1: a screen).
    pub fn wheel(&mut self, p: (i32, i32), delta: i32, lines: i32) {
        let clip = self.shown().list_clip;
        if !self.visible || self.layout.scroll_max == 0 || self.closing || !contains(clip, p) {
            return;
        }
        // In proportion to the turn: a notch moves a set distance, a touchpad's many small deltas add up to the
        // same, and what is less than a pixel waits for the next one.
        let row_h = self.layout.row_h;
        let step = wheel_step(lines, row_h, self.layout.list_clip.height / row_h.max(1));
        let px = wheel_pixels(&mut self.wheel, delta, step);
        if px == 0 {
            return;
        }
        let to = (self.scroll_to.target - f64::from(px)).clamp(0.0, f64::from(self.layout.scroll_max));
        self.scroll_to.to(to);
        self.thumb.to(1.0);
        self.thumb_rest_at = Some(self.now + 0.8);
        if motion::reduced() {
            self.tick(0.0); // nothing animates: take the new position now
        }
    }

    // ---- screen readers ----
    //
    // Everything is painted, so Windows sees one window and nothing in it. The window's accessible object
    // (`access.rs`) gives screen readers each control instead, as child ids 1..n of the items `Layout::told` lists,
    // looked up afresh at every call: a rebuild underneath a screen reader's question changes the answer, never
    // breaks it. Moving the keyboard tells them which one has the focus; a rebuild tells them what changed in place.

    /// How many children the accessible object has now.
    pub fn child_count(&self) -> i32 {
        self.layout.told().len() as i32
    }

    /// The child id of item i; None: not told to a screen reader.
    fn child_id(&self, i: usize) -> Option<i32> {
        self.layout.told().iter().position(|&t| t == i).map(|c| c as i32 + 1)
    }

    /// The item a child id stands for now.
    fn child_item(&self, id: i32) -> Option<usize> {
        let told = self.layout.told();
        usize::try_from(id)
            .ok()
            .filter(|&id| id >= 1)
            .and_then(|id| told.get(id - 1).copied())
    }

    /// A WinEvent on item i, if it is told: for the window to raise, and in the trace.
    fn raise(&mut self, event: u32, i: usize) {
        let Some(id) = self.child_id(i) else { return };
        let key = self.layout.items[i].key.clone().unwrap_or_default();
        self.trace.push(format!("event {} {id} {key}", event_name(event)));
        self.events.push((event, id));
    }

    /// The item with the keyboard focus, as the C# `focus` index holds it: also while it closes.
    fn focus_held(&self) -> Option<usize> {
        let key = self.focus.as_deref()?;
        let i = self.index_of(key)?;
        let it = &self.layout.items[i];
        (it.click.is_some() || it.listed).then_some(i)
    }

    /// Everything a screen reader asks about child id; None: no such child now.
    pub fn child(&self, id: i32) -> Option<Child> {
        let i = self.child_item(id)?;
        let shown = self.shown();
        let it = &shown.items[i];
        let at = shown.on_screen(it);
        let mut state = it.marks();
        if self.focusable(i) {
            state |= FOCUSABLE;
        }
        if self.focus_held() == Some(i) {
            state |= FOCUSED;
        }
        if it.scrolls && !intersects(shown.list_clip, at) {
            state |= OFFSCREEN;
        }
        let window = self.place();
        Some(Child {
            key: it.key.clone(),
            name: it.said().map(String::from),
            description: it.description().map(String::from),
            value: it.value.clone(),
            role: it.role.msaa(),
            state,
            default_action: it.default_action(),
            screen: Rect {
                x: window.x + at.x,
                y: window.y + at.y,
                ..at
            },
        })
    }

    /// The child with the keyboard focus; 0: the panel itself (the C# `GetFocused`).
    pub fn focused_child(&self) -> i32 {
        self.focus_index().and_then(|i| self.child_id(i)).unwrap_or(0)
    }

    /// The child at a point on the screen: the topmost one there, as the mouse finds it (one scrolled out of the
    /// list is not there). None: no child, the panel itself or outside it.
    pub fn child_at(&self, (x, y): (i32, i32)) -> Option<i32> {
        (1..=self.child_count()).rev().find(|&id| {
            self.child(id)
                .is_some_and(|c| c.state & OFFSCREEN == 0 && contains(c.screen, (x, y)))
        })
    }

    /// What accDoDefaultAction (select None) or accSelect (Some(flags)) on child id asks for; None: no such child.
    /// A tab selected by a screen reader is shown, as its click shows it.
    pub fn ask(&self, id: i32, select: Option<u32>) -> Option<Vec<Asked>> {
        let it = &self.layout.items[self.child_item(id)?];
        let key = it.key.clone().unwrap_or_default();
        let click = it.click.clone().map(|a| Asked::Click(a, key.clone()));
        Some(match select {
            None => click.into_iter().collect(),
            Some(flags) => {
                let focus = (flags & TAKE_FOCUS != 0 && it.key.is_some()).then(|| Asked::Focus(key.clone()));
                let tab = (flags & TAKE_SELECTION != 0 && it.role == Role::Tab).then_some(click).flatten();
                focus.into_iter().chain(tab).collect()
            }
        })
    }

    /// Does what a screen reader asked, now that its call is over. Hidden or closing, nothing: as a click there.
    pub fn asked(&mut self, asked: Asked) {
        if !self.visible || self.closing {
            return;
        }
        match asked {
            Asked::Click(action, from) => self.act(action, &from),
            Asked::Focus(key) => {
                if let Some(i) = self.index_of(&key) {
                    self.set_focus(i);
                }
            }
        }
    }

    /// After a rebuild: tells screen readers what changed in place – a switch flipped on the focused control, a
    /// new label, the update's next step – which they don't notice by themselves in a window they see as painted
    /// (the C# `Tell`). Only the focus and the update's progress: what a screen reader follows.
    fn tell(&mut self, before: &HashMap<String, Said>) {
        if !self.visible || self.closing {
            return;
        }
        let focus = self.focus_index();
        for i in self.layout.told() {
            let it = &self.layout.items[i];
            let Some((key, was)) = it.key.as_ref().and_then(|k| Some((k, before.get(k)?))) else {
                continue;
            };
            if Some(i) != focus && key != "update" {
                continue;
            }
            let now = said(it);
            for (event, changed) in [
                (EVENT_NAMECHANGE, was.0 != now.0),
                (EVENT_STATECHANGE, was.1 != now.1),
                (EVENT_VALUECHANGE, was.2 != now.2),
            ] {
                if changed {
                    self.raise(event, i);
                }
            }
        }
    }
}

/// What a screen reader was told about an item: its name, its own state and its value.
type Said = (Option<String>, u32, Option<String>);

fn said(it: &Item) -> Said {
    (it.said().map(String::from), it.marks(), it.value.clone())
}

/// Two rectangles overlap (.NET's `Rectangle.IntersectsWith`: touching edges don't).
fn intersects(a: Rect, b: Rect) -> bool {
    b.x < a.right() && a.x < b.right() && b.y < a.bottom() && a.y < b.bottom()
}

/// The child accNavigate reaches from the panel itself: its first or last; None for any other direction, which
/// the window's standard object answers.
pub fn navigate(children: i32, dir: u32) -> Option<i32> {
    match dir {
        FIRST_CHILD if children > 0 => Some(1),
        LAST_CHILD if children > 0 => Some(children),
        _ => None,
    }
}

/// The texts that roll, by the name `paint` looks them up under: the status, each switch's On/Off, the update's
/// step and the footer's line.
fn roll_texts(layout: &Layout) -> Vec<(String, String, Font)> {
    let mut out = Vec::new();
    for it in &layout.items {
        match &it.draw {
            Draw::Status { title, sub, .. } => {
                out.push(("title".to_string(), title.clone(), Font::Title));
                out.push(("sub".to_string(), sub.clone(), Font::Caption));
            }
            Draw::Tile { state, .. } => {
                if let Some(key) = &it.key {
                    out.push((key.clone(), state.to_string(), Font::Body));
                }
            }
            Draw::Update { label, .. } => out.push(("update".to_string(), label.clone(), Font::Strong)),
            Draw::Label {
                text,
                font: Font::Caption,
                on: Bg::Foot,
                align: Align::Left,
                ..
            } => out.push(("foot".to_string(), text.clone(), Font::Caption)),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{Mode, UpdateStep};
    use crate::ui::sample::{hold, host, sample};

    fn fake(k: f32) -> Measure {
        Box::new(move |text: &str, font: Font, wrap: i32| {
            let w = (text.chars().count() as f32 * font.px() * k * 0.5).ceil() as i32;
            let line = (font.px() * k * 1.33).round() as i32;
            if wrap > 0 {
                (w.min(wrap), line * ((w + wrap - 1) / wrap).max(1))
            } else {
                (w, line)
            }
        })
    }

    const WORK: Rect = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1040,
    };
    const SCREEN: Rect = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };

    /// The flyout over a sample, opened, with its slide-in run to the end.
    fn opened(state: &str) -> Flyout {
        motion::set_reduced(false);
        hold(sample(state));
        let mut f = Flyout::new(host(), 1.0, fake(1.0), WORK, SCREEN);
        f.now = 100.0;
        f.toggle();
        settle(&mut f);
        f
    }

    /// Runs frames of 1/60 s until nothing moves (at most 5 s).
    fn settle(f: &mut Flyout) {
        for _ in 0..300 {
            if f.next_tick() != Some(0.0) {
                return;
            }
            f.now += 1.0 / 60.0;
            f.tick(1.0 / 60.0);
        }
    }

    fn centre(f: &Flyout, key: &str) -> (i32, i32) {
        let l = f.shown();
        let it = l.find(key).unwrap_or_else(|| panic!("no {key} in {:?}", keys(f)));
        let r = l.on_screen(it);
        (r.x + r.width / 2, r.y + r.height / 2)
    }

    /// A click on the item, scrolled into view first as a user would.
    fn click(f: &mut Flyout, key: &str) {
        if let Some(i) = f.index_of(key) {
            f.scroll_into(i);
            settle(f);
        }
        let p = centre(f, key);
        f.mouse_move(p);
        f.mouse_down(p);
        f.mouse_up(p);
        settle(f);
    }

    fn keys(f: &Flyout) -> Vec<String> {
        f.layout.items.iter().filter_map(|it| it.key.clone()).collect()
    }

    fn sent(f: &mut Flyout) -> Vec<String> {
        let lines = std::mem::take(&mut f.trace);
        lines
            .into_iter()
            .filter_map(|l| l.strip_prefix("sent ").map(String::from))
            .collect()
    }

    fn press(f: &mut Flyout, key: Key) {
        f.key(key, false, false);
        settle(f);
    }

    fn focus(f: &Flyout) -> Option<String> {
        f.paint_view().focus
    }

    #[test]
    fn it_opens_on_live_while_something_is_going_on_and_on_the_tab_used_last_otherwise() {
        for state in ["running", "grace", "paused", "recording", "stretch"] {
            let mut f = opened(state);
            assert_eq!(Tab::Live, f.view.tab, "{state}");
            click(&mut f, "tab:settings");
            f.dismiss(true);
            f.now += 1.0;
            f.toggle();
            assert_eq!(Tab::Live, f.view.tab, "{state}: Live again");
        }
        let mut f = opened("idle");
        assert_eq!(Tab::Live, f.view.tab, "the first time: Live");
        click(&mut f, "tab:games");
        f.dismiss(true);
        f.now += 1.0;
        f.toggle();
        assert_eq!(Tab::Games, f.view.tab, "then the tab used last");
    }

    #[test]
    fn it_opens_by_the_taskbar_inside_the_work_area_12_px_in_and_slides_in_24_px() {
        motion::set_reduced(false);
        hold(sample("running"));
        let mut f = Flyout::new(host(), 1.0, fake(1.0), WORK, SCREEN);
        f.now = 5.0;
        f.toggle();
        let line = f.trace.iter().find(|l| l.starts_with("shown")).cloned();
        let (w, h) = (f.layout.width, f.layout.height);
        assert_eq!((372, 484), (w, h), "the size --render-flyout gives");
        let (x, y) = (1920 - 12 - w, 1040 - 12 - h);
        assert_eq!(Some(format!("shown {x} {y} {w} {h} tab=live")), line);
        assert_eq!((x, y + 24), (f.place().x, f.place().y), "it starts 24 px towards the taskbar");
        settle(&mut f);
        assert_eq!((x, y), (f.place().x, f.place().y), "and comes to rest in place");

        // A taskbar on the left: 12 px in from it, sliding in from the left.
        let left = Rect {
            x: 48,
            width: 1872,
            ..SCREEN
        };
        let mut f = Flyout::new(host(), 1.5, fake(1.5), left, SCREEN);
        f.toggle();
        let at = f.place();
        assert_eq!(
            (48 + 18, 1080 - 18 - at.height),
            (at.x + 36, at.y),
            "at scale 1.5: 18 px in, 36 px to slide"
        );
    }

    #[test]
    fn hidden_it_takes_no_click_key_wheel_or_typing() {
        let mut f = opened("idle");
        click(&mut f, "tab:games");
        let (p, pause) = (centre(&f, "row:valorant"), centre(&f, "tab:settings"));
        f.dismiss(true);
        f.trace.clear();
        // What a test (or anything) posts to the hidden window: a click where a row and a tab were, keys, the
        // wheel and typing.
        f.mouse_move(p);
        f.mouse_down(p);
        f.mouse_up(p);
        f.mouse_down(pause);
        f.mouse_up(pause);
        for key in [Key::Enter, Key::Space, Key::Tab, Key::Right, Key::Escape, Key::Back] {
            assert!(!f.key(key, false, false), "{key:?} is not the hidden flyout's");
        }
        f.key(Key::Tab, true, false);
        f.typed('v');
        f.wheel(p, -120, 3);
        assert!(f.trace.is_empty(), "nothing sent, opened or changed: {:?}", f.trace);
        assert!(f.launches.is_empty() && !f.visible && f.next_tick().is_none());
        assert_eq!(("", Tab::Games, None), (f.view.search.as_str(), f.view.tab, f.view.page.as_deref()));
    }

    #[test]
    fn losing_the_foreground_and_the_motion_setting_are_in_the_trace() {
        let mut f = opened("running");
        let opening: Vec<&str> = f.trace.iter().map(String::as_str).filter(|l| l.starts_with("motion")).collect();
        assert_eq!(vec!["motion full"], opening, "once per open, on its own line");
        f.trace.clear();
        f.deactivated();
        assert_eq!(Some("deactivated"), f.trace.first().map(String::as_str));
        assert!(f.closing(), "it slides away");
        f.trace.clear();
        f.deactivated();
        assert!(f.trace.is_empty(), "already closing: said once");
        settle(&mut f);
        f.deactivated();
        assert!(
            !f.visible && !f.trace.contains(&"deactivated".to_string()),
            "hidden: nothing to close"
        );

        motion::set_reduced(true);
        f.now += 1.0;
        f.trace.clear();
        f.toggle();
        motion::set_reduced(false);
        assert!(f.trace.contains(&"motion reduced".to_string()), "{:?}", f.trace);
    }

    #[test]
    fn esc_a_toggle_and_losing_the_foreground_close_it_and_a_toggle_just_after_a_close_does_not_reopen_it() {
        let mut f = opened("running");
        press(&mut f, Key::Escape);
        assert!(!f.visible && f.trace.contains(&"hidden".to_string()), "Esc on a tab closes it");

        let mut f = opened("running");
        f.now += 1.0;
        f.toggle();
        assert!(f.closing(), "a toggle while it shows closes it");
        settle(&mut f);
        assert!(!f.visible && f.next_tick().is_none(), "slid out, nothing left to do");

        // A click on the tray icon while it shows: the deactivation closes it first, then the click arrives.
        let mut f = opened("running");
        f.dismiss(false);
        f.now += 0.299;
        f.toggle();
        assert!(f.closing(), "within 300 ms of the close the click doesn't reopen it");
        settle(&mut f);
        f.now = f.now.max(100.0 + 0.3) + 0.3;
        f.toggle();
        assert!(f.visible && !f.closing(), "later it opens again");
    }

    #[test]
    fn with_animation_effects_off_it_is_simply_there_and_simply_gone() {
        motion::set_reduced(true);
        hold(sample("grace"));
        let mut f = Flyout::new(host(), 1.0, fake(1.0), WORK, SCREEN);
        f.now = 10.0;
        f.toggle();
        assert_eq!(None, f.next_tick().filter(|&t| t == 0.0), "nothing moves");
        assert_eq!(f.corner(), f.place(), "in place at once");
        hold(sample("idle"));
        f.sync();
        assert!(f.rolls.values().all(|r| !r.moving()), "a changed status doesn't roll");
        f.toggle();
        assert!(!f.visible, "closed at once");
        motion::set_reduced(false);
    }

    #[test]
    fn every_control_sends_the_command_the_csharp_flyout_sends() {
        let mut f = opened("running");
        click(&mut f, "pause");
        assert_eq!(vec!["SetPaused(true)"], sent(&mut f));
        assert!(f.layout.find("resume").is_some(), "and shows the new state: paused");
        click(&mut f, "resume");
        assert_eq!(vec!["SetPaused(false)"], sent(&mut f));
        click(&mut f, "tile:recording");
        assert_eq!(vec!["SetSdrWhileRecording(true)"], sent(&mut f));
        assert!(f.layout.find("tile:recording").unwrap().on, "the tile is on now");

        click(&mut f, "tab:settings");
        click(&mut f, "delay:10");
        assert_eq!(vec!["SetDelay(10)"], sent(&mut f));
        click(&mut f, "tile:startup");
        assert_eq!(vec!["SetStartWithWindows(false)"], sent(&mut f));
        click(&mut f, "update");
        assert_eq!(vec!["InstallUpdate"], sent(&mut f));
        assert!(f.layout.find("update").unwrap().click.is_none(), "busy: nothing more to click");
        click(&mut f, "exit");
        assert_eq!(vec!["Exit"], sent(&mut f));

        let mut f = opened("idle");
        click(&mut f, "tab:games");
        click(&mut f, "look");
        assert_eq!(vec!["ScanForGames"], sent(&mut f));
        click(&mut f, "hdr:cs2");
        assert_eq!(vec![r#"SetGameHdr { exe: "cs2", on: false }"#], sent(&mut f));
        click(&mut f, "add");
        assert!(f.trace.contains(&"view add".to_string()));
        click(&mut f, "pick:discord");
        assert_eq!(vec![r#"SetGameHdr { exe: "discord", on: true }"#], sent(&mut f));
        assert_eq!("games", f.view_name(), "a pick goes back");

        f.view.search = "cyber".to_string();
        f.rebuild();
        click(&mut f, "row:cyberpunk2077");
        click(&mut f, "tile:ghdr");
        assert_eq!(vec![r#"SetGameHdr { exe: "cyberpunk2077", on: false }"#], sent(&mut f));
    }

    #[test]
    fn the_brightness_slider_sends_its_level_when_let_go_and_keys_once_they_rest() {
        let mut f = opened("idle");
        click(&mut f, "tab:games");
        click(&mut f, "row:cs2");
        click(&mut f, "card:bright");
        assert!(f.trace.contains(&"view game cs2 brightness".to_string()));
        let (from, width) = f.layout.find("slider").unwrap().slider.unwrap();
        let y = centre(&f, "slider").1;
        f.mouse_move((from + width / 2, y));
        f.mouse_down((from + width / 2, y));
        f.mouse_move((from + width * 3 / 4, y));
        assert_eq!(Vec::<String>::new(), sent(&mut f), "nothing while it is dragged");
        assert_eq!(Some(75), f.view.slide_level, "it shows the level dragged to");
        f.mouse_up((from + width * 3 / 4, y));
        assert_eq!(vec![r#"SetBrightness { exe: "cs2", level: Some(75) }"#], sent(&mut f));

        f.key(Key::Tab, false, false);
        let mut guard = 0;
        while focus(&f).as_deref() != Some("slider") && guard < 50 {
            f.key(Key::Tab, false, false);
            guard += 1;
        }
        f.key(Key::Right, false, false);
        f.key(Key::Right, false, false);
        f.key(Key::PageUp, false, false);
        assert_eq!(Some(87), f.view.slide_level, "stepped at once");
        assert_eq!(Vec::<String>::new(), sent(&mut f), "saved only once the keys rest");
        f.now += 0.41;
        f.tick(0.41);
        assert_eq!(vec![r#"SetBrightness { exe: "cs2", level: Some(87) }"#], sent(&mut f));

        click(&mut f, "bright:windows");
        assert_eq!(vec![r#"SetBrightness { exe: "cs2", level: None }"#], sent(&mut f));
        click(&mut f, "bright:windows");
        assert_eq!(
            vec![r#"SetBrightness { exe: "cs2", level: Some(20) }"#],
            sent(&mut f),
            "Windows' level, as its own"
        );
    }

    #[test]
    fn areas_and_stretches_are_picked_from_their_lists_and_switched_off() {
        let mut f = opened("idle");
        click(&mut f, "tab:games");
        click(&mut f, "row:cs2");
        click(&mut f, "seg:more");
        assert!(f.trace.contains(&"view res cs2".to_string()));
        click(&mut f, "mode:1920x1080");
        assert_eq!(
            vec![r#"SetArea { exe: "cs2", mode: Some(Mode { width: 1920, height: 1080, hz: 0 }) }"#],
            sent(&mut f)
        );
        assert_eq!("game cs2", f.view_name(), "a pick goes back to the page");
        click(&mut f, "tile:garea");
        assert_eq!(vec![r#"SetArea { exe: "cs2", mode: None }"#], sent(&mut f));
        assert_eq!(None, f.snap.games.iter().find(|g| g.exe == "cs2").unwrap().area);

        press(&mut f, Key::Escape);
        click(&mut f, "row:valorant");
        click(&mut f, "card:stretch");
        assert!(f.trace.contains(&"view stretch valorant".to_string()));
        click(&mut f, "mode:own:off");
        assert_eq!(vec![r#"SetStretch { exe: "valorant", mode: None }"#], sent(&mut f));
        click(&mut f, "card:stretch");
        click(&mut f, "mode:own:1280x960");
        assert_eq!(
            vec![r#"SetStretch { exe: "valorant", mode: Some(Mode { width: 1280, height: 960, hz: 240 }) }"#],
            sent(&mut f)
        );
        let _ = Mode::default();
    }

    #[test]
    fn the_update_shows_its_steps_as_sync_brings_them_and_its_label_rolls() {
        let mut f = opened("running");
        click(&mut f, "tab:settings");
        let mut s = sample("running");
        s.update.as_mut().unwrap().step = UpdateStep::Downloading;
        hold(s);
        f.sync();
        assert!(f.rolls["update"].moving(), "Update → Downloading rolls");
        assert_eq!("Downloading", f.rolls["update"].text());
        assert_eq!(Some(0.0), f.next_tick(), "and the timer runs while it does");
    }

    #[test]
    fn the_countdown_counts_down_from_the_snapshot_without_asking_again() {
        let mut f = opened("grace");
        let status = |f: &Flyout| match &f.layout.find("status").unwrap().draw {
            Draw::Status { title, sub, .. } => format!("{title} / {sub}"),
            _ => unreachable!(),
        };
        let first = status(&f);
        assert!(first.contains("2 s") || first.contains("2s"), "{first}");
        assert_eq!(
            Some(0.25),
            f.next_tick().map(|t| (t * 100.0).round() / 100.0),
            "looked at 4 times a second"
        );
        f.now += 1.1;
        f.tick(0.0);
        let then = status(&f);
        assert!(then.contains("1 s") || then.contains("1s"), "{then}");
        assert!(f.rolls["title"].moving() || f.rolls["sub"].moving(), "the number rolls");
        f.now += 10.0;
        f.tick(0.0);
        assert_eq!(then, status(&f), "it ends on 1 s, until the engine says what happened");

        let mut f = opened("running");
        assert_eq!(None, f.next_tick(), "nothing counts down, nothing moves: no timer");
        f.now += 60.0;
        assert_eq!(None, f.next_tick());
        f.dismiss(true);
        assert_eq!(None, f.next_tick(), "hidden: no timer");
    }

    #[test]
    fn keys_move_the_focus_as_the_csharp_flyout_does_and_the_ring_shows_only_after_the_keyboard() {
        let mut f = opened("idle");
        assert_eq!(None, focus(&f), "no ring at first");
        press(&mut f, Key::Tab);
        assert_eq!(Some("tab:live".to_string()), focus(&f));
        press(&mut f, Key::Right);
        assert_eq!(
            (Tab::Games, Some("tab:games".to_string())),
            (f.view.tab, focus(&f)),
            "arrows on a tab switch tabs"
        );
        f.key(Key::Tab, true, false);
        assert_eq!(Tab::Settings, f.view.tab, "Ctrl+Tab");
        f.key(Key::PageUp, true, false);
        assert_eq!(Tab::Games, f.view.tab, "Ctrl+Page Up");
        f.key(Key::Tab, true, true);
        assert_eq!(Tab::Live, f.view.tab, "Ctrl+Shift+Tab");
        f.key(Key::PageDown, true, false);
        assert_eq!(Tab::Games, f.view.tab, "Ctrl+Page Down");

        // Down passes a row's own switch; Tab reaches it.
        let mut f = opened("idle");
        click(&mut f, "tab:games");
        f.view.search.clear();
        f.focus = Some("row:r5apex".to_string());
        f.keyboard = true;
        press(&mut f, Key::Down);
        assert_eq!(Some("row:bg3".to_string()), focus(&f));
        press(&mut f, Key::Tab);
        assert_eq!(Some("hdr:bg3".to_string()), focus(&f));
        press(&mut f, Key::Tab);
        press(&mut f, Key::Up);
        assert_eq!(Some("row:bg3".to_string()), focus(&f), "Shift-less Up back past the switch");
        f.key(Key::Tab, false, true);
        assert_eq!(Some("hdr:r5apex".to_string()), focus(&f), "Shift+Tab");

        // Space flips the row's HDR; Right and Enter open its page; Backspace and Esc come back.
        press(&mut f, Key::Up);
        assert_eq!(Some("row:r5apex".to_string()), focus(&f));
        press(&mut f, Key::Space);
        assert_eq!(vec![r#"SetGameHdr { exe: "r5apex", on: false }"#], sent(&mut f));
        press(&mut f, Key::Right);
        assert_eq!("game r5apex", f.view_name());
        assert_eq!(
            Some("tile:ghdr".to_string()),
            focus(&f),
            "the keyboard starts on the page's first row"
        );
        press(&mut f, Key::Back);
        assert_eq!(
            ("games", Some("row:r5apex".to_string())),
            (f.view_name().as_str(), focus(&f)),
            "back on the row"
        );
        press(&mut f, Key::Enter);
        press(&mut f, Key::Escape);
        assert_eq!(
            ("games", Some("row:r5apex".to_string())),
            (f.view_name().as_str(), focus(&f)),
            "Esc goes back first"
        );
        press(&mut f, Key::Home);
        assert_eq!(Some("tab:live".to_string()), focus(&f), "Home: the first control");

        // The mouse takes the ring away; the next Enter only shows it again.
        f.mouse_move((5, 5));
        assert_eq!(None, focus(&f));
        press(&mut f, Key::Enter);
        assert_eq!(
            (Some("tab:live".to_string()), Tab::Games),
            (focus(&f), f.view.tab),
            "shown, not pressed"
        );
        press(&mut f, Key::Enter);
        assert_eq!(Tab::Live, f.view.tab, "now pressed");

        // Held down, Enter presses once and Esc stops at the first view.
        f.repeat = true;
        assert!(f.key(Key::Escape, false, false) && f.visible, "a held Esc does nothing");
        f.repeat = false;
    }

    #[test]
    fn typing_on_the_games_list_searches_and_backspace_and_esc_take_it_away() {
        let mut f = opened("idle");
        click(&mut f, "tab:games");
        f.typed('h');
        f.typed('a');
        assert_eq!(
            ("ha", Some("search".to_string())),
            (f.view.search.as_str(), focus(&f)),
            "typing goes into the box"
        );
        assert!(keys(&f).contains(&"row:hades2".to_string()) && !keys(&f).contains(&"row:cs2".to_string()));
        f.typed(' ');
        assert_eq!("ha ", f.view.search, "in the box a space is typed");
        press(&mut f, Key::Back);
        assert_eq!("ha", f.view.search);
        press(&mut f, Key::Enter);
        assert_eq!("game hades2", f.view_name(), "Enter opens the first match");
        press(&mut f, Key::Escape);
        assert_eq!("ha", f.view.search, "the search is kept on the way back");
        press(&mut f, Key::Escape);
        assert_eq!("", f.view.search, "Esc clears it first");
        press(&mut f, Key::Escape);
        assert!(!f.visible || f.closing(), "then closes");

        let mut f = opened("idle");
        f.typed('x');
        assert_eq!("", f.view.search, "only on the games list");
    }

    #[test]
    fn the_wheel_scrolls_the_library_by_the_csharp_amount_and_stops_at_the_ends() {
        let short = Rect { height: 600, ..WORK };
        motion::set_reduced(false);
        hold(sample("idle"));
        let mut f = Flyout::new(host(), 1.0, fake(1.0), short, SCREEN);
        f.now = 1.0;
        f.toggle();
        settle(&mut f);
        click(&mut f, "tab:games");
        let clip = f.layout.list_clip;
        let row = f.layout.row_h;
        assert!(f.layout.scroll_max > 0, "ten games don't fit");
        let p = (clip.x + 20, clip.y + 10);
        f.mouse_move(p);
        f.trace.clear();
        f.wheel(p, -120, 3);
        settle(&mut f);
        let step = wheel_step(3, row, clip.height / row);
        assert_eq!(step.min(f.layout.scroll_max), f.layout.scroll, "a notch: half a row per line");
        let scrolls: Vec<&String> = f.trace.iter().filter(|l| l.starts_with("scroll ")).collect();
        assert_eq!(
            vec![&format!("scroll {}", f.layout.scroll)],
            scrolls,
            "the trace says where it came to rest, once, not every frame"
        );
        let dumped = crate::ui::render::dump(&f.shown());
        let out = dumped.lines().filter(|l| l.contains("\tout\t")).count();
        assert!(out > 0, "a row scrolled above the list is marked out: {dumped}");
        let under = f.hover.and_then(|i| f.layout.items[i].key.clone());
        assert_eq!(
            f.hit(p).and_then(|i| f.layout.items[i].key.clone()),
            under,
            "what is under the mouse is hovered"
        );
        assert!(f.thumb() > 0.5, "the scroll bar shows");
        for _ in 0..40 {
            f.wheel(p, -120, 3);
        }
        settle(&mut f);
        assert_eq!(f.layout.scroll_max, f.layout.scroll, "stops at the end");
        f.now += 1.0;
        f.tick(0.0);
        settle(&mut f);
        assert_eq!(0.0, f.thumb(), "the bar goes 0.8 s after");
        for _ in 0..40 {
            f.wheel(p, 120, 3);
        }
        settle(&mut f);
        assert_eq!(0, f.layout.scroll, "and at the top");
        f.wheel((clip.x + 5, clip.y - 5), -120, 3);
        settle(&mut f);
        assert_eq!(0, f.layout.scroll, "the wheel outside the list doesn't scroll it");
    }

    #[test]
    fn the_open_actions_start_notepad_explorer_and_the_log_as_the_csharp_flyout_does() {
        let dir = crate::testkit::TempDir::new();
        let folder = dir.join("games.txt").parent().unwrap().to_string_lossy().to_string();
        let mut s = sample("idle");
        crate::ui::sample::in_dir(&mut s, &folder);
        motion::set_reduced(false);
        hold(s);
        let mut f = Flyout::new(host(), 1.0, fake(1.0), WORK, SCREEN);
        f.now = 1.0;
        f.toggle();
        settle(&mut f);
        click(&mut f, "tab:settings");
        click(&mut f, "openlog");
        assert!(
            f.launches.is_empty() && f.view.log_empty && f.visible,
            "no log yet: the row says so, nothing opens"
        );
        std::fs::write(dir.join("display.log"), "x").unwrap();
        click(&mut f, "openlog");
        let log = dir.join("display.log").to_string_lossy().to_string();
        assert_eq!(
            vec![Launch {
                program: log,
                argument: None
            }],
            f.launches,
            "the log, opened as Windows opens it"
        );
        assert!(!f.visible, "closed at once");

        f.launches.clear();
        f.now += 1.0;
        f.toggle();
        click(&mut f, "folder");
        assert_eq!(
            Some(format!("\"{folder}\"")),
            f.launches[0].argument,
            "explorer.exe with the folder"
        );
        assert_eq!("explorer.exe", f.launches[0].program);

        f.launches.clear();
        f.now += 1.0;
        f.toggle();
        click(&mut f, "tab:games");
        click(&mut f, "edit");
        let games = dir.join("games.txt").to_string_lossy().to_string();
        assert_eq!(
            vec![Launch {
                program: "notepad.exe".to_string(),
                argument: Some(format!("\"{games}\""))
            }],
            f.launches
        );
        assert!(f.trace.iter().any(|l| l == &format!("opened notepad.exe \"{games}\"")));
    }

    #[test]
    fn the_status_card_grows_and_what_is_below_moves_with_it() {
        let mut f = opened("running");
        let before = f.layout.find("layer:hdr").unwrap().rect.y;
        let mut s = sample("running");
        s.notice = Some("A hint that takes a line or two to say what is wrong here".to_string());
        hold(s);
        f.sync();
        let after = f.layout.find("layer:hdr").unwrap().rect.y;
        assert!(after > before, "the notice makes the card taller");
        let shown = f.shown().find("layer:hdr").unwrap().rect.y;
        assert_eq!(before, shown, "but it grows: the rows start where they were");
        settle(&mut f);
        assert_eq!(after, f.shown().find("layer:hdr").unwrap().rect.y, "and move down with it");
        assert_eq!(f.corner().bottom(), f.place().bottom(), "its bottom stays by the taskbar");
    }

    #[test]
    fn a_changed_switch_rolls_its_word_while_it_shows_and_snaps_while_hidden() {
        let mut f = opened("running");
        click(&mut f, "tile:recording");
        assert_eq!("On", f.rolls["tile:recording"].text());
        f.dismiss(true);
        f.snap.settings.sdr_while_recording = false;
        f.rebuild();
        assert!(!f.rolls["tile:recording"].moving(), "hidden: no rolling");
    }

    // ---- screen readers ----

    use crate::ui::layout::{BUSY, CHECKED, COLLAPSED, EXPANDED, SELECTABLE, SELECTED, UNAVAILABLE};

    const STATES: [&str; 6] = ["running", "stretch", "grace", "recording", "paused", "idle"];

    /// Every child, by id.
    fn children(f: &Flyout) -> Vec<Child> {
        (1..=f.child_count())
            .map(|id| f.child(id).expect("every id up to the count"))
            .collect()
    }

    fn id_of(f: &Flyout, key: &str) -> i32 {
        let all = children(f);
        let at = all.iter().position(|c| c.key.as_deref() == Some(key));
        at.unwrap_or_else(|| panic!("{key} is not a child: {:?}", keys(f))) as i32 + 1
    }

    /// The events raised since last asked, as the trace writes them.
    fn told(f: &mut Flyout) -> Vec<String> {
        f.events.clear();
        let lines = std::mem::take(&mut f.trace);
        lines.into_iter().filter(|l| l.starts_with("event ")).collect()
    }

    /// Every view a test can reach from a sample: the three tabs, a game's page with its slider, its lists.
    fn every_view(state: &str, each: &mut dyn FnMut(&Flyout, &str)) {
        for tab in ["tab:live", "tab:games", "tab:settings"] {
            let mut f = opened(state);
            click(&mut f, tab);
            each(&f, tab);
        }
        let mut f = opened(state);
        click(&mut f, "tab:games");
        click(&mut f, "row:cs2");
        click(&mut f, "card:bright");
        each(&f, "page");
        click(&mut f, "seg:more");
        each(&f, "sizes");
    }

    #[test]
    fn the_screen_reader_sees_every_control_and_text_in_order_with_the_csharp_roles_and_actions() {
        for state in STATES {
            every_view(state, &mut |f, view| {
                let all = children(f);
                let told: Vec<&Item> = f.layout.items.iter().filter(|it| it.accessible()).collect();
                assert_eq!(told.len() as i32, f.child_count(), "{state} {view}");
                assert!(f.child(0).is_none() && f.child(-1).is_none() && f.child(f.child_count() + 1).is_none());
                for (c, it) in all.iter().zip(&told) {
                    assert_eq!((&c.key, c.name.as_deref()), (&it.key, it.said()), "in layout order");
                    assert!(c.name.is_some(), "every child has a name: {c:?}");
                    let want = match (it.click.is_some(), it.role) {
                        (false, _) => None,
                        (true, Role::Check) => Some("Toggle"),
                        (true, Role::Tab) => Some("Switch"),
                        _ => Some("Press"),
                    };
                    assert_eq!(want, c.default_action, "{c:?}");
                    assert_eq!(c.description.as_deref(), it.name.as_ref().and(it.tip.as_deref()));
                    let role = match it.role {
                        Role::Button => 0x2B,
                        Role::Tab => 0x25,
                        Role::Text => 0x29,
                        Role::Check => 0x2C,
                        Role::Radio => 0x2D,
                        Role::Edit => 0x2A,
                        Role::Slider => 0x33,
                    };
                    assert_eq!(role, c.role);
                    if it.role != Role::Text && it.click.is_none() {
                        assert_ne!(0, c.state & UNAVAILABLE, "kept for the keyboard but not clickable: {c:?}");
                    }
                }
                if view.starts_with("tab:") {
                    let tabs: Vec<(&str, u32)> = all[..3].iter().map(|c| (c.key.as_deref().unwrap(), c.state)).collect();
                    for (key, st) in tabs {
                        assert_eq!(0x25, all[id_of(f, key) as usize - 1].role);
                        assert_eq!(
                            SELECTABLE | if key == view { SELECTED } else { 0 },
                            st & (SELECTABLE | SELECTED),
                            "{key}"
                        );
                    }
                }
                // The dump numbers the same children: its last column is the child id.
                let dumped = crate::ui::render::dump(&f.shown());
                let ids: Vec<String> = dumped
                    .lines()
                    .filter(|l| !l.ends_with("\t-"))
                    .map(|l| l.split('\t').next().unwrap().to_string())
                    .collect();
                assert_eq!(all.iter().map(|c| c.key.clone().unwrap_or_default()).collect::<Vec<_>>(), ids);
            });
        }
    }

    #[test]
    fn each_kind_of_item_says_what_the_csharp_item_says() {
        let mut f = opened("running");
        let hdr = f.child(id_of(&f, "layer:hdr")).unwrap();
        assert_eq!(
            (Some("HDR, on"), 0x29, 0, None),
            (hdr.name.as_deref(), hdr.role, hdr.state, hdr.default_action)
        );
        assert_eq!(
            Some("SDR brightness, 40 of 100"),
            f.child(id_of(&f, "layer:bright")).unwrap().name.as_deref()
        );
        let pause = f.child(id_of(&f, "pause")).unwrap();
        assert_eq!((0x2B, FOCUSABLE, Some("Press")), (pause.role, pause.state, pause.default_action));
        assert_eq!(1, id_of(&f, "tab:live"), "the tabs come first");

        click(&mut f, "tab:games");
        for (key, on) in [("hdr:cs2", true), ("hdr:hades2", false)] {
            let c = f.child(id_of(&f, key)).unwrap();
            assert_eq!((0x2C, on), (c.role, c.state & CHECKED != 0), "{key} is a check box of its own");
        }
        let row = f.child(id_of(&f, "row:cs2")).unwrap();
        assert_eq!(Some("Counter-Strike 2, running, HDR · SDR 40 · 2368 × 1332"), row.name.as_deref());
        f.typed('c');
        f.typed('y');
        let search = f.child(id_of(&f, "search")).unwrap();
        assert_eq!(
            (0x2A, Some("cy")),
            (search.role, search.value.as_deref()),
            "editable text, its value what was typed"
        );

        let mut f = opened("idle");
        click(&mut f, "tab:games");
        click(&mut f, "row:cs2");
        let card = f.child(id_of(&f, "card:bright")).unwrap();
        assert_eq!(COLLAPSED, card.state & (COLLAPSED | EXPANDED), "{card:?}");
        click(&mut f, "card:bright");
        assert_eq!(EXPANDED, f.child(id_of(&f, "card:bright")).unwrap().state & (COLLAPSED | EXPANDED));
        let slider = f.child(id_of(&f, "slider")).unwrap();
        assert_eq!(
            (0x33, Some("40, 240 nits")),
            (slider.role, slider.value.as_deref()),
            "a slider whose value is its level"
        );
        assert_eq!(Some("Press"), slider.default_action, "its click does nothing, as the C# one's");
        let windows = f.child(id_of(&f, "bright:windows")).unwrap();
        assert_eq!((0x2C, 0), (windows.role, windows.state & CHECKED), "the game has its own level");

        let mut f = opened("running");
        click(&mut f, "tab:settings");
        let mut s = sample("running");
        s.update.as_mut().unwrap().step = UpdateStep::Downloading;
        hold(s);
        f.sync();
        let update = f.child(id_of(&f, "update")).unwrap();
        assert_eq!(
            (Some("Downloading"), UNAVAILABLE | BUSY | FOCUSABLE, None),
            (update.name.as_deref(), update.state, update.default_action),
            "busy: unavailable, but still there for the keyboard"
        );
        assert_eq!(CHECKED, f.child(id_of(&f, "delay:3")).unwrap().state & CHECKED, "the chosen delay");
    }

    #[test]
    fn each_child_is_where_it_shows_on_the_screen_and_the_hit_test_finds_it() {
        for state in STATES {
            every_view(state, &mut |f, view| {
                let place = f.place();
                let shown = f.shown();
                for (i, &at) in shown.told().iter().enumerate() {
                    let id = i as i32 + 1;
                    let c = f.child(id).unwrap();
                    let r = shown.on_screen(&shown.items[at]);
                    assert_eq!(
                        Rect {
                            x: place.x + r.x,
                            y: place.y + r.y,
                            ..r
                        },
                        c.screen,
                        "{state} {view} {c:?}"
                    );
                    if c.state & OFFSCREEN == 0 {
                        let centre = (c.screen.x + c.screen.width / 2, c.screen.y + c.screen.height / 2);
                        assert_eq!(Some(id), f.child_at(centre), "{state} {view}: the centre of {c:?}");
                    }
                }
                assert_eq!(None, f.child_at((place.x - 5, place.y - 5)), "outside the panel");
            });
        }
    }

    #[test]
    fn rows_scrolled_out_of_the_list_are_offscreen_where_they_are() {
        let mut f = opened("running");
        click(&mut f, "tab:games");
        let clip = f.shown().list_clip;
        let p = (clip.x + 10, clip.y + 10);
        f.wheel(p, -120 * 3, 3);
        settle(&mut f);
        assert!(f.layout.scroll > 0);
        let place = f.place();
        let list = f.shown().list_clip;
        let mut off = 0;
        for c in children(&f) {
            let row = f.layout.find(c.key.as_deref().unwrap_or("")).filter(|it| it.scrolls);
            let Some(row) = row else { continue };
            let y = place.y + row.rect.y - f.layout.scroll;
            assert_eq!(y, c.screen.y, "scrolled with the list: {c:?}");
            let local = Rect {
                y: c.screen.y - place.y,
                x: c.screen.x - place.x,
                ..c.screen
            };
            let seen = intersects(list, local);
            assert_eq!(!seen, c.state & OFFSCREEN != 0, "{c:?}");
            off += usize::from(!seen);
            if !seen {
                let centre = (c.screen.x + c.screen.width / 2, c.screen.y + c.screen.height / 2);
                assert_ne!(
                    f.child_at(centre),
                    Some(id_of(&f, c.key.as_deref().unwrap())),
                    "not found where it can't be seen"
                );
            }
        }
        assert!(off > 0, "rows above and below the list are offscreen");
    }

    #[test]
    fn the_keyboard_focus_is_told_and_is_the_focused_child() {
        let mut f = opened("running");
        told(&mut f);
        assert_eq!(0, f.focused_child(), "nothing focused: the panel itself");
        f.key(Key::Tab, false, false);
        let key = focus(&f).unwrap();
        let id = id_of(&f, &key);
        assert_eq!(vec![format!("event EVENT_OBJECT_FOCUS {id} {key}")], told(&mut f));
        assert_eq!(id, f.focused_child());
        assert_eq!(FOCUSED | FOCUSABLE, f.child(id).unwrap().state & (FOCUSED | FOCUSABLE));
        f.key(Key::Tab, false, false);
        let next = focus(&f).unwrap();
        assert_eq!(vec![format!("event EVENT_OBJECT_FOCUS {} {next}", id_of(&f, &next))], told(&mut f));
        assert_eq!(0, f.child(id).unwrap().state & FOCUSED, "the one before lost it");
        f.key(Key::Tab, false, false);
        assert_eq!(1, f.events.len(), "the window gets each event to raise: {:?}", f.events);
        assert_eq!((EVENT_FOCUS, f.focused_child()), f.events[0]);
        // The mouse hides the ring but the focus stays where it was, as in the C#.
        f.mouse_move((5, 5));
        assert_ne!(0, f.focused_child());
    }

    #[test]
    fn a_flipped_switch_a_new_tab_and_the_updates_steps_are_told_as_the_csharp_tells_them() {
        // Space on the focused switch: its state changed.
        let mut f = opened("running");
        while focus(&f).as_deref() != Some("tile:recording") {
            f.key(Key::Tab, false, false);
        }
        let id = id_of(&f, "tile:recording");
        let was = f.child(id).unwrap().state & CHECKED;
        told(&mut f);
        press(&mut f, Key::Space);
        assert_eq!(vec![format!("event EVENT_OBJECT_STATECHANGE {id} tile:recording")], told(&mut f));
        assert_ne!(was, f.child(id).unwrap().state & CHECKED, "and reads the new value");
        // The same by its default action, done after the screen reader's call.
        for asked in f.ask(id, None).unwrap() {
            f.asked(asked);
        }
        assert_eq!(vec![format!("event EVENT_OBJECT_STATECHANGE {id} tile:recording")], told(&mut f));
        assert_eq!(was, f.child(id).unwrap().state & CHECKED);
        // A click on a switch the keyboard isn't on: the C# tells nothing (a screen reader follows the focus).
        click(&mut f, "tab:settings");
        told(&mut f);
        click(&mut f, "tile:startup");
        assert!(sent(&mut f).iter().any(|s| s.starts_with("SetStartWithWindows")));
        assert_eq!(Vec::<String>::new(), told(&mut f));

        // Ctrl+Tab: the new tab is now selected, and has the focus.
        let mut f = opened("running");
        told(&mut f);
        press(&mut f, Key::Tab);
        told(&mut f);
        f.key(Key::Tab, true, false);
        let games = id_of(&f, "tab:games");
        assert_eq!(
            vec![
                format!("event EVENT_OBJECT_STATECHANGE {games} tab:games"),
                format!("event EVENT_OBJECT_FOCUS {games} tab:games")
            ],
            told(&mut f)
        );
        assert_ne!(0, f.child(games).unwrap().state & SELECTED);

        // The update's steps: its name and state, though the keyboard is elsewhere; its label rolls.
        let mut f = opened("running");
        click(&mut f, "tab:settings");
        told(&mut f);
        let id = id_of(&f, "update");
        for step in [UpdateStep::Downloading, UpdateStep::Verifying, UpdateStep::Restarting] {
            let mut s = sample("running");
            s.update.as_mut().unwrap().step = step;
            hold(s);
            f.sync();
            let lines = told(&mut f);
            assert!(
                lines.contains(&format!("event EVENT_OBJECT_NAMECHANGE {id} update")),
                "{step:?}: {lines:?}"
            );
            assert!(f.rolls["update"].moving(), "its label rolls");
        }

        // Typing into the search box: its new value, and the focus only once.
        let mut f = opened("running");
        click(&mut f, "tab:games");
        told(&mut f);
        f.typed('c');
        let id = id_of(&f, "search");
        // The C# `Type` puts the keyboard in the box before its rebuild: the new value, then the focus.
        assert_eq!(
            vec![
                format!("event EVENT_OBJECT_VALUECHANGE {id} search"),
                format!("event EVENT_OBJECT_FOCUS {id} search")
            ],
            told(&mut f)
        );
        f.typed('y');
        assert_eq!(vec![format!("event EVENT_OBJECT_VALUECHANGE {id} search")], told(&mut f));

        // Hidden, or while it closes, nothing is told.
        f.dismiss(true);
        f.sync();
        assert_eq!(Vec::<String>::new(), told(&mut f));
    }

    #[test]
    fn the_default_action_and_select_do_what_a_click_does() {
        let mut f = opened("running");
        let pause = id_of(&f, "pause");
        let asked = f.ask(pause, None).unwrap();
        assert_eq!(
            vec![Asked::Click(Action::Send(Command::SetPaused(true)), "pause".to_string())],
            asked
        );
        assert_eq!(Vec::<String>::new(), sent(&mut f), "nothing inside the screen reader's call");
        for a in asked {
            f.asked(a);
        }
        assert_eq!(vec!["SetPaused(true)"], sent(&mut f));

        let settings = id_of(&f, "tab:settings");
        for a in f.ask(settings, None).unwrap() {
            f.asked(a);
        }
        assert_eq!(Tab::Settings, f.view.tab, "a tab's default action shows it");
        let games = id_of(&f, "tab:games");
        for a in f.ask(games, Some(TAKE_FOCUS | TAKE_SELECTION)).unwrap() {
            f.asked(a);
        }
        assert_eq!(
            (Tab::Games, Some("tab:games".to_string())),
            (f.view.tab, focus(&f)),
            "selected: shown, and focused"
        );
        let row = id_of(&f, "row:cs2");
        for a in f.ask(row, Some(TAKE_FOCUS | TAKE_SELECTION)).unwrap() {
            f.asked(a);
        }
        assert_eq!(
            (Tab::Games, Some("row:cs2".to_string())),
            (f.view.tab, focus(&f)),
            "a row only takes the focus"
        );
        let hdr = id_of(&f, "hdr:cs2");
        for a in f.ask(hdr, None).unwrap() {
            f.asked(a);
        }
        assert_eq!(vec![r#"SetGameHdr { exe: "cs2", on: false }"#], sent(&mut f));
        let live = opened("running");
        assert_eq!(Some(vec![]), live.ask(id_of(&live, "layer:hdr"), None), "a text has nothing to do");
        assert_eq!(None, live.ask(live.child_count() + 1, None), "no such child");

        let asked = f.ask(id_of(&f, "hdr:cs2"), None).unwrap();
        f.dismiss(true);
        for a in asked {
            f.asked(a);
        }
        assert_eq!(Vec::<String>::new(), sent(&mut f), "hidden: as a click there, nothing");
    }

    #[test]
    fn a_screen_reader_holding_on_through_rebuilds_tab_changes_and_closing_gets_answers_never_a_panic() {
        let mut f = opened("running");
        let steps: [fn(&mut Flyout); 8] = [
            |f| click(f, "tab:games"),
            |f| f.typed('x'),
            |f| {
                hold(sample("paused"));
                f.sync()
            },
            |f| click(f, "tab:settings"),
            |f| f.dismiss(false),
            settle,
            |f| f.toggle(),
            |f| f.dismiss(true),
        ];
        for step in steps {
            let n = f.child_count();
            step(&mut f);
            for id in -2..n + 3 {
                let now = f.child(id);
                assert_eq!(now.is_some(), id >= 1 && id <= f.child_count(), "id {id} after a change");
                let _ = f.child_at((id * 37, id * 41));
                let asked = f.ask(id, Some(TAKE_FOCUS | TAKE_SELECTION));
                assert_eq!(asked.is_some(), now.is_some());
                for a in asked.into_iter().flatten() {
                    f.asked(a);
                }
            }
            let _ = f.focused_child();
        }
        assert_eq!(None, navigate(0, FIRST_CHILD), "no children: nowhere");
        assert_eq!(
            (Some(1), Some(7), None),
            (navigate(7, FIRST_CHILD), navigate(7, LAST_CHILD), navigate(7, 1))
        );
    }
}
