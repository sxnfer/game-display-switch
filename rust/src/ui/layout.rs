//! The flyout laid out: from a snapshot and what the view is showing, the list of things to paint – every card,
//! row, button and line of text with its rectangle, in pixels at the monitor's scale – and the size of the whole.
//! Each item also carries what the window needs to hit-test it, move the keyboard to it and tell a screen reader
//! about it: its key, role, name, and what a click does. Text is measured by a function handed in, so all of this
//! runs without Windows. The numbers are the C# flyout's (`Rebuild`, `BuildLive`, `BuildSettings`, `BuildGames`).

use super::games::{
    brightness_nits, brightness_text, game_cards, game_info, game_recipe, hz_for, library, library_empty, library_footer, library_shown,
    page_hint, screen_now, size_list, step_brightness, GameCard, GameInfo,
};
use super::live::{live_layers, live_state, live_status, LiveLayer, Tab, NO_VALUE, TABS};
use super::panel::{flyout_body, flyout_file, flyout_rows, games_fixed, Rect};
use super::sizes::{area_label, area_preview, aspect_text, mode_text, size_text, AreaPicture};
use crate::contract::{Command, Game, Mode, Snapshot, UpdateStep, DELAY_CHOICES};

/// The flyout's fonts (`Theme.Fonts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Font {
    Body,
    Strong,
    Caption,
    Label, // inside a tile
    Title,
    Glyph,
    GlyphSmall,
}

impl Font {
    /// The font's size in pixels at scale 1.
    pub fn px(self) -> f32 {
        match self {
            Font::Body | Font::Strong => 14.0,
            Font::Caption | Font::Label => 12.0,
            Font::Title => 20.0,
            Font::Glyph => 16.0,
            Font::GlyphSmall => 13.0,
        }
    }
}

/// What the layout is made for: the monitor's scale, how tall its working area is (the panel has to fit above the
/// taskbar), and how wide and high a text is in a font – on one line, or wrapped into the width given (0: one line).
pub struct Metrics<'a> {
    pub k: f32,
    pub work_area_h: i32,
    pub measure: &'a dyn Fn(&str, Font, i32) -> (i32, i32),
}

/// A list opened from a game's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sub {
    Res,
    Stretch,
}

/// What the flyout is showing, apart from the app's state.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub tab: Tab,
    pub picking: bool,            // the list shows running programs to add, instead of the games
    pub page: Option<String>,     // the game whose page is open
    pub sub: Option<Sub>,         // a list opened from the page
    pub search: String,           // what is typed into the library's search box
    pub bright_open: bool,        // the page's SDR brightness card is open: its slider shows
    pub slide_level: Option<i32>, // the slider's level while it is dragged or stepped, before it is saved
    pub log_empty: bool,          // the switch log was asked for while empty: its row says so
    pub focus: Option<String>,    // the item the keyboard is on, with its ring showing
    pub hover: Option<String>,    // the item under the mouse
    pub scroll: i32,              // how far the list is scrolled, in pixels
    pub since_ms: i32,            // how long ago the snapshot was made: the countdown has run on
}

impl Default for View {
    fn default() -> View {
        View {
            tab: Tab::Live,
            picking: false,
            page: None,
            sub: None,
            search: String::new(),
            bright_open: false,
            slide_level: None,
            log_empty: false,
            focus: None,
            hover: None,
            scroll: 0,
            since_ms: 0,
        }
    }
}

/// What an item is to a screen reader (the C# items' `AccessibleRole`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Button,
    Tab,
    Text,
    Check,
    Radio,
    Edit,
    Slider,
}

impl Role {
    /// The MSAA role number a screen reader gets (`AccessibleRole`'s values, which are oleacc's ROLE_SYSTEM_*).
    pub fn msaa(self) -> u32 {
        match self {
            Role::Button => 0x2B, // PushButton
            Role::Tab => 0x25,    // PageTab
            Role::Text => 0x29,   // StaticText
            Role::Check => 0x2C,  // CheckButton
            Role::Radio => 0x2D,  // RadioButton
            Role::Edit => 0x2A,   // Text
            Role::Slider => 0x33,
        }
    }
}

/// The panel itself: a dialog (the C# `PanelAccess.Role`).
pub const ROLE_DIALOG: u32 = 0x12;

/// MSAA state bits (`AccessibleStates`, oleacc's STATE_SYSTEM_*).
pub const UNAVAILABLE: u32 = 0x1;
pub const SELECTED: u32 = 0x2;
pub const FOCUSED: u32 = 0x4;
pub const CHECKED: u32 = 0x10;
pub const EXPANDED: u32 = 0x200;
pub const COLLAPSED: u32 = 0x400;
pub const BUSY: u32 = 0x800;
pub const OFFSCREEN: u32 = 0x1_0000;
pub const FOCUSABLE: u32 = 0x10_0000;
pub const SELECTABLE: u32 = 0x20_0000;

/// What a click on an item does.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// The engine does it; the view stays.
    Send(Command),
    /// The engine does it, and the view goes back one step (a pick from a list).
    SendBack(Command),
    Tab(Tab),
    /// The programs to add.
    Add,
    Page(String),
    Sub(Sub),
    Back,
    /// Opens or closes the page's brightness slider.
    Bright,
    /// The slider itself: it follows the mouse instead.
    Slide,
    Search,
    ClearSearch,
    OpenLog,
    OpenFolder,
    /// Notepad with this file.
    Edit(String),
}

/// The opaque colour an item sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bg {
    Surface,
    Card,
    Foot,
    Caution,
}

/// A text colour token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Text2,
    Text3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
    /// Wrapped, from the rectangle's top.
    Wrap,
    /// Wrapped, and centred on the rectangle's height.
    WrapMiddle,
}

/// What an item looks like: what `paint` draws in its rectangle. Widths measured here are in pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Draw {
    Tab {
        name: &'static str,
        selected: bool,
    },
    /// A subtle button with a symbol of the icon font; lights: the symbol goes to the primary text colour under
    /// the mouse.
    Glyph {
        glyph: char,
        font: Font,
        on: Bg,
        lights: bool,
    },
    Footer,
    Section(&'static str),
    Status {
        title: String,
        sub: String,
        notice: Option<String>,
        text_w: i32,
        notice_h: i32,
    },
    Group {
        rows: i32,
    },
    Layer {
        layer: LiveLayer,
        value_w: i32,
    },
    Paused {
        hotkey: String,
        resume_w: i32,
    },
    Button {
        text: &'static str,
        on: Bg,
    },
    /// A card row with a switch (`CardToggle`).
    Tile {
        icon: &'static str,
        label: &'static str,
        desc: String,
        state: &'static str,
        state_w: i32,
        first: bool,
        last: bool,
        recording: bool,
        hdr: bool,
    },
    /// A card row's icon, title and description; value: a text at its right (its distance from the row's right
    /// edge, and its width).
    Row {
        icon: &'static str,
        title: &'static str,
        desc: String,
        right: i32,
        value: Option<(String, i32, i32)>,
    },
    /// The bed of a segmented control.
    Trough,
    Segment(String),
    /// Live's footer: the update icon and what the update is.
    Note {
        text: String,
        w: i32,
        h: i32,
    },
    Label {
        text: String,
        font: Font,
        ink: Ink,
        on: Bg,
        align: Align,
    },
    Update {
        label: String,
        on: Bg,
    },
    BackGames,
    BackArrow,
    Head {
        head: &'static str,
        right: String,
        right_w: i32,
    },
    Search {
        text: String,
        placeholder: String,
        clear_w: i32,
        text_w: i32,
    },
    SearchClear,
    GameRow {
        name: String,
        recipe: String,
        name_w: i32,
        run_w: i32,
    },
    Switch,
    Title {
        name: String,
        subline: String,
        sub_w: i32,
        run_w: i32,
    },
    Hint {
        text: String,
        text_h: i32,
    },
    PageRow {
        card: GameCard,
        opens: bool,
        value_w: i32,
    },
    OpenCard {
        row_h: i32,
    },
    Bright {
        level: i32,
        hdr: bool,
        open: bool,
        value_w: i32,
    },
    Slider {
        level: i32,
        windows: i32,
        nits_w: i32,
    },
    Check(&'static str),
    Preview {
        picture: AreaPicture,
        stretched: bool,
        line1: String,
        line2: Option<String>,
    },
    Pick(String),
    /// A row of a size list; only: the display has it at other rates only, so it is greyed and says which.
    ModeRow {
        label: String,
        detail: String,
        selected: bool,
        only: bool,
    },
}

/// One painted thing: a card, a tile, a row, a button. `click` None: not interactive.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub rect: Rect,
    pub draw: Draw,
    pub key: Option<String>, // unique; without one the item never animates
    pub role: Role,
    pub name: Option<String>, // what a screen reader says (the tooltip when not set)
    pub tip: Option<String>,
    pub value: Option<String>, // what a screen reader reads as its value (a slider's level, the search text)
    pub click: Option<Action>,
    pub space: Option<Action>,      // what Space does instead of the click (a game's row: flips its HDR switch)
    pub right_opens: bool,          // the Right arrow clicks it (a game's row: opens its page)
    pub slider: Option<(i32, i32)>, // a slider: where its track starts and how long it is
    pub scrolls: bool,              // lives in the scrolling list
    pub on: bool,                   // a switch, a lit tile
    pub busy: bool,                 // a spinner takes its place
    pub width: i32,                 // a pill that sizes to what it says (0: not used)
    pub shake: bool,                // gives it a nudge when this turns true
    pub in_card: bool,              // inside the status card: clipped to its height while that animates
    pub below: bool,                // below the status card: moves with its height while that animates
    pub selected: bool,             // "checked" for a screen reader
    pub listed: bool,               // kept for the keyboard and screen readers while it can't be clicked
    pub ring_inside: bool,          // a row: the focus ring goes just inside it
    pub radius: i32,                // the focus ring's corner (4 px controls when 0)
    pub arrow_skip: bool,           // Up and Down pass it by
    pub expanded: Option<bool>,     // a card that opens below itself, and whether it is open
}

impl Item {
    fn new(rect: Rect, draw: Draw) -> Item {
        Item {
            rect,
            draw,
            key: None,
            role: Role::Button,
            name: None,
            tip: None,
            value: None,
            click: None,
            space: None,
            right_opens: false,
            slider: None,
            scrolls: false,
            on: false,
            busy: false,
            width: 0,
            shake: false,
            in_card: false,
            below: false,
            selected: false,
            listed: false,
            ring_inside: false,
            radius: 0,
            arrow_skip: false,
            expanded: None,
        }
    }

    fn key(mut self, key: impl Into<String>) -> Item {
        self.key = Some(key.into());
        self
    }

    fn name(mut self, name: impl Into<String>) -> Item {
        self.name = Some(name.into());
        self
    }

    fn tip(mut self, tip: impl Into<String>) -> Item {
        self.tip = Some(tip.into());
        self
    }

    fn role(mut self, role: Role) -> Item {
        self.role = role;
        self
    }

    fn click(mut self, action: Action) -> Item {
        self.click = Some(action);
        self
    }

    /// On, and "checked" for a screen reader.
    fn checked(mut self, on: bool) -> Item {
        self.on = on;
        self.selected = on;
        self
    }

    /// What a screen reader calls it: its name, else its tooltip.
    pub fn said(&self) -> Option<&str> {
        self.name.as_deref().or(self.tip.as_deref())
    }

    /// The tooltip, when it isn't already the name.
    pub fn description(&self) -> Option<&str> {
        self.name.as_ref().and(self.tip.as_deref())
    }

    /// Told to a screen reader: every control (one that can't be clicked now but is kept for the keyboard too)
    /// and every text, as long as it has something to be called (the C# `AccessibleItems`).
    pub fn accessible(&self) -> bool {
        (self.click.is_some() || self.listed || self.role == Role::Text) && self.said().is_some()
    }

    /// The state that comes from the item itself: checked, selected, busy, open, or unavailable while it can't be
    /// clicked (the C# `Marks`).
    pub fn marks(&self) -> u32 {
        let mut st = 0;
        if self.click.is_none() && self.role != Role::Text {
            st |= UNAVAILABLE; // the update button while busy
        }
        if self.role == Role::Tab {
            st |= SELECTABLE | if self.selected { SELECTED } else { 0 };
        } else if self.selected {
            st |= CHECKED;
        }
        if self.busy {
            st |= BUSY;
        }
        if let Some(open) = self.expanded {
            st |= if open { EXPANDED } else { COLLAPSED };
        }
        st
    }

    /// What its default action is called; None: it has none (nothing to click).
    pub fn default_action(&self) -> Option<&'static str> {
        self.click.as_ref()?;
        Some(match self.role {
            Role::Check => "Toggle",
            Role::Tab => "Switch",
            _ => "Press",
        })
    }
}

/// The flyout, laid out.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub items: Vec<Item>,
    pub width: i32,
    pub height: i32,
    pub list_clip: Rect, // the scrolling items show inside it
    pub scroll: i32,     // the view's, kept within the list
    pub scroll_max: i32,
    pub row_h: i32, // what a wheel notch is measured in
    pub card: Rect, // Live's status card, which grows
}

impl Layout {
    /// Where an item is on the panel: scrolled with the list.
    pub fn on_screen(&self, item: &Item) -> Rect {
        Rect {
            y: item.rect.y - if item.scrolls { self.scroll } else { 0 },
            ..item.rect
        }
    }

    /// The items a screen reader is told about, in order: child id n is the n-th of them (1-based), as WinForms
    /// numbers the children of the C# flyout's accessible object.
    pub fn told(&self) -> Vec<usize> {
        (0..self.items.len()).filter(|&i| self.items[i].accessible()).collect()
    }

    pub fn find(&self, key: &str) -> Option<&Item> {
        self.items.iter().find(|it| it.key.as_deref() == Some(key))
    }

    /// How far the list has to be scrolled for the render harness's `--focus`: a row further down is brought to
    /// the list's bottom edge, as the keyboard would. None: the item is not in a list.
    pub fn scroll_for(&self, key: &str) -> Option<i32> {
        let at = self.find(key).filter(|it| it.scrolls)?.rect;
        let past = at.bottom() - self.list_clip.bottom();
        Some(past.clamp(0, self.scroll_max))
    }
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect { x, y, width, height }
}

/// "games.txt" of a path, whichever way its slashes lean (`Path.GetFileName`).
fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

const RUN_MARK: &str = " · running";

/// Lays the flyout out. programs: the programs with a window, for the list to add one from.
pub fn build(snap: &Snapshot, view: &View, programs: &[String], metrics: &Metrics) -> Layout {
    let k = f64::from(metrics.k);
    // Why ties to even: the flyout's lengths are rounded with .NET's Math.Round.
    let s = |v: f64| (v * k).round_ties_even() as i32;
    // The page's game. One the library no longer holds (its lines were deleted while its page was open) is shown
    // as the C# flyout shows it: by its exe name, with nothing set.
    let page = view.page.as_ref().map(|exe| {
        snap.games.iter().find(|g| &g.exe == exe).cloned().unwrap_or_else(|| Game {
            exe: exe.clone(),
            name: format!("{exe}.exe"),
            label: String::new(),
            hdr: false,
            running: false,
            brightness: None,
            area: None,
            stretch: None,
            problem: None,
            display: snap
                .displays
                .iter()
                .find(|d| d.primary)
                .or(snap.displays.first())
                .map_or(String::new(), |d| d.gdi.clone()),
        })
    });
    // A stretch list whose game lost its area (resolutions.txt edited) closes (`Settle`).
    let sub = view
        .sub
        .filter(|sub| page.as_ref().is_some_and(|g| *sub != Sub::Stretch || g.area.is_some()));
    let picking = view.picking && page.is_none();
    let depth = picking || page.is_some();
    let mut b = Builder {
        snap,
        view,
        programs,
        metrics,
        tab: if depth { Tab::Games } else { view.tab }, // the games' own views live under their tab
        page,
        sub,
        picking,
        w: s(372.0),
        m: s(12.0),
        items: Vec::new(),
        list_clip: rect(0, 0, 0, 0),
        scroll_max: 0,
        row_h: 0,
        card: rect(0, 0, 0, 0),
    };
    let top = if depth { b.view_bar() } else { b.top_bar() };
    b.card = rect(b.m, top, b.w - 2 * b.m, 0); // only Live has a status block that grows
    let mut below_from = b.items.len();
    let height = match (b.tab, b.page.clone(), b.sub) {
        (Tab::Live, ..) => b.live(top, &mut below_from),
        (Tab::Settings, ..) => b.settings(top),
        (Tab::Games, Some(game), None) => b.page(top, &game),
        (Tab::Games, None, _) if !b.picking => b.library(top),
        (Tab::Games, ..) => b.list(top),
    };
    for it in &mut b.items[below_from..] {
        it.below = true;
    }
    Layout {
        width: b.w,
        height,
        list_clip: b.list_clip,
        scroll: view.scroll.clamp(0, b.scroll_max),
        scroll_max: b.scroll_max,
        row_h: b.row_h,
        card: b.card,
        items: b.items,
    }
}

/// A card row with a switch, as `card_toggle` is told it. ends: its place in its group, first and last, for the
/// hover's corners.
struct Tile<'t> {
    key: &'t str,
    icon: &'static str,
    label: &'static str,
    desc: String,
    on: bool,
    ends: (bool, bool),
    recording: bool,
    off_word: &'static str,
}

struct Builder<'a> {
    snap: &'a Snapshot,
    view: &'a View,
    programs: &'a [String],
    metrics: &'a Metrics<'a>,
    tab: Tab,
    page: Option<Game>,
    sub: Option<Sub>,
    picking: bool,
    w: i32,
    m: i32,
    items: Vec<Item>,
    list_clip: Rect,
    scroll_max: i32,
    row_h: i32,
    card: Rect,
}

impl Builder<'_> {
    fn s(&self, v: i32) -> i32 {
        (f64::from(v) * f64::from(self.metrics.k)).round_ties_even() as i32
    }

    /// A line's width.
    fn tw(&self, text: &str, font: Font) -> i32 {
        (self.metrics.measure)(text, font, 0).0
    }

    /// A text's height, wrapped into this width.
    fn th(&self, text: &str, font: Font, width: i32) -> i32 {
        (self.metrics.measure)(text, font, width.max(1)).1
    }

    fn add(&mut self, item: Item) {
        self.items.push(item);
    }

    fn hotkey(&self) -> &str {
        &self.snap.app.hotkey_text
    }

    // ---- the top row ----

    /// The three tabs (the chosen one semibold over an accent pill) and the tab's own buttons on the right.
    /// Returns where the content below starts.
    fn top_bar(&mut self) -> i32 {
        let mut x = self.m;
        for t in TABS {
            let name = match t {
                Tab::Live => "Live",
                Tab::Games => "Games",
                Tab::Settings => "Settings",
            };
            let selected = t == self.tab;
            let w = self.tw(name, Font::Strong) + self.s(20); // sized for semibold: it doesn't move when chosen
            let r = rect(x, self.s(6), w, self.s(36));
            x += w + self.s(2);
            self.add(
                Item::new(r, Draw::Tab { name, selected })
                    .key(format!("tab:{}", name.to_lowercase()))
                    .name(name)
                    .role(Role::Tab)
                    .checked(selected)
                    .click(Action::Tab(t)),
            );
        }
        let right = rect(self.w - self.m - self.s(32), self.s(8), self.s(32), self.s(32));
        let glyph = |glyph, lights| Draw::Glyph {
            glyph,
            font: Font::GlyphSmall,
            on: Bg::Surface,
            lights,
        };
        match self.tab {
            Tab::Live => {
                let paused = self.snap.live.paused;
                let tip = format!(
                    "{}{}{}",
                    if paused {
                        "Switching is paused. "
                    } else {
                        "Stops all switching until you resume. "
                    },
                    self.hotkey(),
                    if self.snap.app.hotkey_registered {
                        " does this from anywhere."
                    } else {
                        " is taken by another program."
                    }
                );
                self.add(
                    Item::new(right, glyph(if paused { '\u{E768}' } else { '\u{E769}' }, true))
                        .key("pause")
                        .name(if paused { "Resume switching" } else { "Pause switching" })
                        .tip(tip)
                        .click(Action::Send(Command::SetPaused(!paused))),
                );
            }
            Tab::Games => {
                // The two things to do with the list: scan again, add something by hand.
                let look = rect(right.x - self.s(4) - self.s(32), right.y, self.s(32), self.s(32));
                let scanning = self.snap.scanning;
                let mut it = Item::new(look, glyph('\u{E72C}', false)).key("look").tip(if scanning {
                    "Looking for games…"
                } else {
                    "Look for games"
                });
                it.busy = scanning;
                it.listed = true;
                it.click = (!scanning).then_some(Action::Send(Command::ScanForGames));
                self.add(it);
                self.add(
                    Item::new(right, glyph('\u{E710}', false))
                        .key("add")
                        .tip("Add a program")
                        .click(Action::Add),
                );
            }
            Tab::Settings => {}
        }
        self.s(48)
    }

    /// The top row of a view: on a game's page, back to the library; in a list, the back arrow, what the list is,
    /// and the rate or the area it is for.
    fn view_bar(&mut self) -> i32 {
        if let (Some(_), None) = (&self.page, self.sub) {
            let bw = self.s(8) + self.s(16) + self.s(6) + self.tw("Games", Font::Body) + self.s(10);
            let r = rect(self.m - self.s(4), self.s(8), bw, self.s(32));
            self.add(Item::new(r, Draw::BackGames).key("back").name("Back to Games").click(Action::Back));
            return self.s(48);
        }
        let back = rect(self.m - self.s(4), self.s(8), self.s(32), self.s(32));
        self.add(Item::new(back, Draw::BackArrow).key("back").name("Back").click(Action::Back));
        let (head, right, for_game) = match (&self.page, self.sub) {
            (Some(g), Some(Sub::Res)) => (
                "Competitive area",
                format!("at {} Hz", hz_for(self.snap, g)),
                format!(" for {}", g.name),
            ),
            (Some(g), _) => (
                "Stretch",
                g.area.map_or(String::new(), |a| format!("inside {}", mode_text(a))),
                format!(" for {}", g.name),
            ),
            (None, _) => ("Add a program", String::new(), String::new()),
        };
        let right_w = if right.is_empty() {
            0
        } else {
            self.tw(&right, Font::Caption) + self.s(8)
        };
        let hx = back.right() + self.s(8);
        let name = format!("{head}{for_game}{}{right}", if right.is_empty() { "" } else { ", " });
        let r = rect(hx, back.y, self.w - self.m - hx, back.height);
        self.add(Item::new(r, Draw::Head { head, right, right_w }).role(Role::Text).name(name));
        self.s(48)
    }

    // ---- shared pieces ----

    /// The scrolling part of a tab: items from `from` on scroll inside clip, which is as tall as fits of content
    /// pixels; a wheel notch moves by step.
    fn scroller(&mut self, from: usize, clip: Rect, content: i32, step: i32) {
        for it in &mut self.items[from..] {
            it.scrolls = true;
        }
        self.list_clip = clip;
        self.row_h = step;
        self.scroll_max = (content - clip.height).max(0);
    }

    /// The footer bar, the whole width of the window under a divider.
    fn footer(&mut self, y: i32, h: i32) {
        self.add(Item::new(rect(0, y, self.w, h), Draw::Footer));
    }

    /// A group of card rows that touch: one card round them all, a divider between one row and the next.
    fn group(&mut self, r: Rect, rows: i32) {
        self.add(Item::new(r, Draw::Group { rows }));
    }

    /// A card row with a toggle switch: the whole row is the control.
    fn card_toggle(&mut self, r: Rect, t: Tile, click: Action) {
        let Tile {
            key,
            icon,
            label,
            desc,
            on,
            ends: (first, last),
            recording,
            off_word,
        } = t;
        let state_w = self.tw(off_word, Font::Body).max(self.tw("On", Font::Body)) + self.s(2);
        let draw = Draw::Tile {
            icon,
            label,
            desc,
            state: if on { "On" } else { off_word },
            state_w,
            first,
            last,
            recording,
            hdr: icon == "hdr",
        };
        let mut it = Item::new(r, draw)
            .key(format!("tile:{key}"))
            .name(label)
            .role(Role::Check)
            .checked(on)
            .click(click);
        it.ring_inside = true;
        self.add(it);
    }

    /// Wide enough for every step the update button shows, so it never outgrows its place.
    fn update_width(&self) -> i32 {
        let (spin, gap) = (self.s(16), self.s(8));
        ["Downloading", "Verifying", "Restarting", "After the game", "Update failed"]
            .iter()
            .map(|step| self.tw(step, Font::Strong) + self.s(12) + spin + gap + self.s(18))
            .fold(self.tw("Update", Font::Strong) + self.s(24), i32::max)
    }

    /// The update's step as the button says it, whether it is under way, and whether a spinner turns.
    fn update_step(&self) -> (&'static str, bool, bool) {
        match self.snap.update.as_ref().map(|u| u.step) {
            Some(UpdateStep::Downloading) => ("Downloading", true, true),
            Some(UpdateStep::Verifying) => ("Verifying", true, true),
            Some(UpdateStep::Restarting) => ("Restarting", true, true),
            Some(UpdateStep::AfterTheGame) => ("After the game", true, false),
            Some(UpdateStep::Failed) => ("Update failed", true, false),
            _ => ("Update", false, false),
        }
    }

    /// How wide the update button is now, for its label: what the text beside it can't use.
    fn update_fit(&self) -> i32 {
        let (label, busy, spins) = self.update_step();
        let lead = if !busy {
            self.s(24)
        } else if !spins {
            self.s(18)
        } else {
            self.s(12) + self.s(16) + self.s(8)
        };
        lead + self.tw(label, Font::Strong) + if busy { self.s(18) } else { 0 }
    }

    /// What the line beside the update button says.
    fn update_note(&self) -> String {
        let update = self.snap.update.as_ref();
        update
            .and_then(|u| u.note.clone())
            .unwrap_or_else(|| format!("Version {} is ready", update.map_or("", |u| &u.version)))
    }

    /// The update button, at the right of ur: an accent button while it waits for a click; once clicked a
    /// standard button around a spinner, its label the step of the update.
    fn update_button(&mut self, ur: Rect, on: Bg) {
        let Some(update) = &self.snap.update else { return };
        let (label, busy, spins) = self.update_step();
        let mut it = Item::new(
            ur,
            Draw::Update {
                label: label.to_string(),
                on,
            },
        )
        .key("update")
        .name(if busy {
            label.to_string()
        } else {
            format!("Update to {}", update.version)
        });
        it.tip = update.note.clone();
        it.on = busy;
        it.busy = spins;
        it.width = ur.width.min(self.update_fit());
        it.shake = update.step == UpdateStep::Failed;
        it.listed = true;
        it.click = (!busy).then_some(Action::Send(Command::InstallUpdate));
        self.add(it);
    }

    // ---- Live: what is switched right now ----

    fn live(&mut self, mut y: i32, below_from: &mut usize) -> i32 {
        let (w, m) = (self.w, self.m);
        let (cw, g, row) = (w - 2 * m, self.s(8), self.s(52));
        let state = live_state(self.snap, self.view.since_ms);
        let (title, sub) = live_status(&state, self.hotkey());
        let notice = self.snap.notice.clone(); // the latest setup hint, until things settle
        let text_w = cw - self.s(8);
        let notice_h = notice.as_ref().map_or(0, |n| self.th(n, Font::Caption, text_w));
        let extra = if notice.is_some() { self.s(6) + notice_h } else { 0 };
        let st = rect(m, y, cw, self.s(28) + self.s(16) + extra);
        let name = format!("{title}. {sub}{}", notice.as_ref().map_or(String::new(), |n| format!(". {n}")));
        let mut it = Item::new(
            st,
            Draw::Status {
                title,
                sub,
                notice,
                text_w,
                notice_h,
            },
        )
        .key("status")
        .role(Role::Text)
        .name(name);
        it.in_card = true;
        self.add(it);
        self.card = st;
        y = st.bottom() + g;
        *below_from = self.items.len();

        // The body scrolls when the panel wouldn't fit above the taskbar.
        let (top, from) = (y, self.items.len());
        let layers = live_layers(&state);
        let n = layers.len() as i32;
        self.group(rect(m, y, cw, n * row), n);
        for (i, layer) in layers.into_iter().enumerate() {
            self.layer_row(rect(m, y + i as i32 * row, cw, row), layer);
        }
        y += n * row + g;
        if state.paused {
            self.paused_bar(rect(m, y, cw, row));
            y += row + g;
        }
        self.group(rect(m, y, cw, row), 1);
        let recording_on = self.snap.settings.sdr_while_recording;
        let desc = match &state.recorder {
            Some(rec) => format!("{rec} is running · HDR held off"),
            None if recording_on => "Holds HDR off while OBS, Streamlabs… run".to_string(),
            None => "OBS, Streamlabs, XSplit, vMix…".to_string(),
        };
        self.card_toggle(
            rect(m, y, cw, row),
            Tile {
                key: "recording",
                icon: "rec",
                label: "SDR while recording",
                desc,
                on: recording_on,
                ends: (true, true),
                recording: state.recorder.is_some(),
                off_word: "Off",
            },
            Action::Send(Command::SetSdrWhileRecording(!recording_on)),
        );
        y += row;
        let content = y - top + self.s(4);

        // A new version: a footer bar with what it is (or why it waits, or why it failed) and the button.
        let (mut foot_h, mut btn_w, mut note_w, mut note_h) = (0, 0, 0, 0);
        let note = self.update_note();
        if self.snap.update.is_some() {
            btn_w = self.update_width();
            note_w = cw - self.s(28) - self.s(12) - btn_w;
            note_h = self.th(&note, Font::Caption, note_w);
            foot_h = self.s(52).max(note_h + self.s(24));
        }
        let gap = if foot_h > 0 { g } else { m };
        let shown = flyout_body(self.metrics.work_area_h, self.s(12), top + gap + foot_h, content, row);
        self.scroller(from, rect(0, top, w, shown), content, row);
        y = top + shown + gap;
        if foot_h > 0 {
            self.footer(y, foot_h);
            let text = Draw::Note {
                text: note,
                w: note_w,
                h: note_h,
            };
            self.add(Item::new(rect(m, y, note_w + self.s(28), foot_h), text));
            self.update_button(rect(w - m - btn_w, y + (foot_h - self.s(32)) / 2, btn_w, self.s(32)), Bg::Foot);
            y += foot_h;
        }
        y
    }

    /// One layer of the stack. Not a control: a screen reader reads it as text, its name and value.
    fn layer_row(&mut self, r: Rect, layer: LiveLayer) {
        let marker = layer.key == "hdr" && layer.active;
        let value_w = if marker {
            // The marker: dot, gap, the word and the padding either side.
            self.tw("ON", Font::Label) + self.s(6) + self.s(6) + self.s(5) + self.s(6) + self.s(2)
        } else {
            self.tw(&layer.value, Font::Caption) + self.s(2)
        };
        let said = if marker {
            "on"
        } else if layer.value == NO_VALUE {
            "nothing"
        } else {
            &layer.value
        };
        let mut it = Item::new(
            r,
            Draw::Layer {
                layer: layer.clone(),
                value_w,
            },
        )
        .key(format!("layer:{}", layer.key))
        .role(Role::Text)
        .name(format!("{}, {said}", layer.title))
        .tip(layer.desc.clone());
        it.on = layer.active;
        self.add(it);
    }

    /// Paused: a caution bar under the layers, with Resume.
    fn paused_bar(&mut self, r: Rect) {
        let resume_w = self.tw("Resume", Font::Body) + self.s(24);
        let hotkey = self.hotkey().to_string();
        self.add(
            Item::new(
                r,
                Draw::Paused {
                    hotkey: hotkey.clone(),
                    resume_w,
                },
            )
            .key("paused")
            .role(Role::Text)
            .name("Paused · nothing switches")
            .tip(format!("{hotkey} resumes, from anywhere")),
        );
        let br = rect(
            r.right() - self.s(12) - resume_w,
            r.y + (r.height - self.s(32)) / 2,
            resume_w,
            self.s(32),
        );
        let button = Draw::Button {
            text: "Resume",
            on: Bg::Caution,
        };
        self.add(
            Item::new(br, button)
                .key("resume")
                .name("Resume switching")
                .click(Action::Send(Command::SetPaused(false))),
        );
    }

    // ---- Settings: everything that isn't per game ----

    fn section(&mut self, text: &'static str, y: i32, h: i32) {
        let r = rect(self.m + self.s(4), y, self.s(300), h);
        self.add(Item::new(r, Draw::Section(text)).role(Role::Text).name(text));
    }

    fn settings(&mut self, mut y: i32) -> i32 {
        let (w, m) = (self.w, self.m);
        let (cw, row, sec_h) = (w - 2 * m, self.s(52), self.s(36));
        let (top, from) = (y, self.items.len());
        let card_row = |icon, title, desc: &str, right, value| Draw::Row {
            icon,
            title,
            desc: desc.to_string(),
            right,
            value,
        };
        y -= self.s(4);
        self.section("Switching", y, sec_h);
        y += sec_h;
        self.group(rect(m, y, cw, 3 * row), 3);
        // How long to wait before switching back: a segmented control.
        let (seg_w, seg_h) = (self.s(140), self.s(28));
        let wait = rect(m, y, cw, row);
        let right = self.s(12) + seg_w + self.s(12);
        self.add(Item::new(
            wait,
            card_row("clock", "Switch back after", "After a game closes", right, None),
        ));
        let seg = rect(wait.right() - self.s(12) - seg_w, wait.y + (row - seg_h) / 2, seg_w, seg_h);
        self.add(Item::new(seg, Draw::Trough));
        let sw = (seg_w - self.s(4)) / DELAY_CHOICES.len() as i32;
        let mut sx = seg.x + self.s(2);
        for (i, v) in DELAY_CHOICES.into_iter().enumerate() {
            let last = i + 1 == DELAY_CHOICES.len();
            let sr = rect(
                sx,
                seg.y + self.s(2),
                if last { seg.right() - self.s(2) - sx } else { sw },
                seg_h - self.s(4),
            );
            sx += sw;
            let mut it = Item::new(sr, Draw::Segment(format!("{v} s")))
                .key(format!("delay:{v}"))
                .role(Role::Radio)
                .checked(self.snap.settings.delay_secs == v)
                .name(format!("Switch back after {v} seconds"))
                .tip("The wait after a game closes, for launchers that restart it.")
                .click(Action::Send(Command::SetDelay(v)));
            it.radius = self.s(3);
            self.add(it);
        }
        let recording_on = self.snap.settings.sdr_while_recording;
        self.card_toggle(
            rect(m, y + row, cw, row),
            Tile {
                key: "recording",
                icon: "rec",
                label: "SDR while recording",
                desc: "OBS, Streamlabs, XSplit, vMix…".to_string(),
                on: recording_on,
                ends: (false, false),
                recording: false,
                off_word: "Off",
            },
            Action::Send(Command::SetSdrWhileRecording(!recording_on)),
        );
        let keys = self.hotkey().replace('+', " + ");
        let keys_w = self.tw(&keys, Font::Caption) + self.s(2);
        let key_desc = if self.snap.app.hotkey_registered {
            "Stops all switching, from anywhere"
        } else {
            "Taken by another program"
        };
        let right = self.s(12) + keys_w + self.s(12);
        self.add(
            Item::new(
                rect(m, y + 2 * row, cw, row),
                card_row("pause", "Pause shortcut", key_desc, right, Some((keys, self.s(12), keys_w))),
            )
            .key("shortcut")
            .role(Role::Text)
            .name(format!("Pause shortcut, {}", self.hotkey()))
            .tip(key_desc),
        );
        y += 3 * row;

        self.section("App", y, sec_h);
        y += sec_h;
        self.group(rect(m, y, cw, 3 * row), 3);
        let startup = self.snap.settings.start_with_windows;
        self.card_toggle(
            rect(m, y, cw, row),
            Tile {
                key: "startup",
                icon: "power",
                label: "Start with Windows",
                desc: "Runs in the tray".to_string(),
                on: startup,
                ends: (true, false),
                recording: false,
                off_word: "Off",
            },
            Action::Send(Command::SetStartWithWindows(!startup)),
        );
        // Updates: the version running, and the button when there is a newer one.
        let ur = rect(m, y + row, cw, row);
        let version = self.snap.app.version.clone();
        let ver_w = self.tw(&version, Font::Caption) + self.s(2);
        let has_update = self.snap.update.is_some();
        let (btn_w, btn_now) = if has_update {
            (self.update_width(), self.update_fit())
        } else {
            (0, 0)
        };
        let up_desc = if has_update {
            self.update_note()
        } else {
            "Signed releases, checked daily".to_string()
        };
        let right_w = self.s(12) + ver_w + if has_update { self.s(12) + btn_now } else { 0 } + self.s(12);
        self.add(
            Item::new(
                ur,
                card_row(
                    "update",
                    "Updates",
                    &up_desc,
                    right_w,
                    Some((version.clone(), right_w - self.s(12) - ver_w, ver_w)),
                ),
            )
            .key("updates")
            .role(Role::Text)
            .name(format!("Updates, version {version}"))
            .tip(up_desc),
        );
        if has_update {
            let r = rect(ur.right() - self.s(12) - btn_w, ur.y + (row - self.s(32)) / 2, btn_w, self.s(32));
            self.update_button(r, Bg::Card);
        }
        // The switch log: every HDR, resolution and scaling decision, one line each. Open shows it in the editor
        // Windows opens .log files with.
        let lr = rect(m, y + 2 * row, cw, row);
        let log_w = self.tw("Open", Font::Body) + self.s(24);
        let log_desc = if self.view.log_empty {
            "Empty so far: nothing has been switched yet"
        } else {
            "What Display Switch did, line by line"
        };
        let right = self.s(12) + log_w + self.s(12);
        self.add(
            Item::new(lr, card_row("log", "Switch log", log_desc, right, None))
                .key("switchlog")
                .role(Role::Text)
                .name("Switch log")
                .tip(log_desc),
        );
        let open_log = rect(lr.right() - self.s(12) - log_w, lr.y + (row - self.s(32)) / 2, log_w, self.s(32));
        let button = |text, on| Draw::Button { text, on };
        self.add(
            Item::new(open_log, button("Open", Bg::Card))
                .key("openlog")
                .name("Open the switch log")
                .tip(self.snap.app.switch_log_file.clone())
                .click(Action::OpenLog),
        );
        y += 3 * row;
        let content = y - top + self.s(4);

        // The footer bar: where the files are, open that folder, exit.
        let bar_h = self.s(52);
        let shown = flyout_body(self.metrics.work_area_h, self.s(12), top + self.s(8) + bar_h, content, row);
        self.scroller(from, rect(0, top, w, shown), content, row);
        y = top + shown + self.s(8);
        self.footer(y, bar_h);
        let exit_w = self.tw("Exit", Font::Body) + self.s(24);
        let open_w = self.tw("Open folder", Font::Body) + self.s(24);
        let exit = rect(w - m - exit_w, y + (bar_h - self.s(32)) / 2, exit_w, self.s(32));
        let open = rect(exit.x - self.s(8) - open_w, exit.y, open_w, self.s(32));
        let files = Draw::Label {
            text: r"Files in %AppData%\HdrSwitch".to_string(),
            font: Font::Caption,
            ink: Ink::Text2,
            on: Bg::Foot,
            align: Align::Left,
        };
        self.add(Item::new(rect(m + self.s(4), y, open.x - self.s(8) - m - self.s(4), bar_h), files));
        self.add(
            Item::new(open, button("Open folder", Bg::Foot))
                .key("folder")
                .name("Open folder")
                .tip(self.snap.app.data_dir.clone())
                .click(Action::OpenFolder),
        );
        self.add(
            Item::new(exit, button("Exit", Bg::Foot))
                .key("exit")
                .name("Exit Display Switch")
                .click(Action::Send(Command::Exit)),
        );
        y + bar_h
    }

    // ---- Games: the library ----

    /// The footer bar of the Games tab: a line of text and the pencil for the file behind what it shows.
    fn games_footer(&mut self, y: i32, bar_h: i32, text: String, file: &str) {
        self.footer(y, bar_h);
        let edit = rect(self.w - self.m - self.s(32), y + (bar_h - self.s(32)) / 2, self.s(32), self.s(32));
        let label = Draw::Label {
            text,
            font: Font::Caption,
            ink: Ink::Text2,
            on: Bg::Foot,
            align: Align::Left,
        };
        let r = rect(self.m + self.s(4), y, edit.x - self.s(8) - self.m - self.s(4), bar_h);
        self.add(Item::new(r, label));
        let pencil = Draw::Glyph {
            glyph: '\u{E70F}',
            font: Font::Glyph,
            on: Bg::Foot,
            lights: true,
        };
        self.add(
            Item::new(edit, pencil)
                .key("edit")
                .tip(format!("Edit {}", file_name(file)))
                .click(Action::Edit(file.to_string())),
        );
    }

    /// A list's rows: as many as fit (up to five), the rest scrolled to.
    fn rows(&mut self, clip: Rect, count: i32) {
        self.list_clip = clip;
        self.scroll_max = (count * self.row_h - clip.height).max(0);
    }

    /// A line in the middle of an empty list.
    fn empty(&mut self, text: String) {
        let label = Draw::Label {
            text,
            font: Font::Body,
            ink: Ink::Text3,
            on: Bg::Surface,
            align: Align::Centre,
        };
        self.add(Item::new(self.list_clip, label));
    }

    /// The library: the search box, then the games that match, 44 px rows, and the footer bar with how many have
    /// HDR and the pencil for games.txt.
    fn library(&mut self, y: i32) -> i32 {
        let (m, cw, g) = (self.m, self.w - 2 * self.m, self.s(8));
        self.row_h = self.s(44);
        let snap = self.snap;
        let all = library(snap);
        let shown = library_shown(&all, &self.view.search);
        self.search_box(rect(m, y + self.s(4), cw, self.s(32)), all.len());
        let count = shown.len() as i32;
        let fixed = games_fixed(self.metrics.k, false, true);
        let visible = flyout_rows(self.metrics.work_area_h, self.s(12), fixed, self.row_h, count);
        self.rows(rect(m, y + self.s(4) + self.s(40), cw, visible * self.row_h), count);
        if count == 0 {
            self.empty(library_empty(&self.view.search, snap.scanning));
        }
        for (i, game) in shown.iter().enumerate() {
            self.game_row(rect(m, self.list_clip.y + i as i32 * self.row_h, cw, self.row_h), game);
        }
        let y = self.list_clip.bottom() + self.s(4) + g;
        let text = library_footer(&all, shown.len(), &self.view.search);
        self.games_footer(y, self.s(48), text, flyout_file(&snap.app, "games", false));
        y + self.s(48)
    }

    /// The search box: the magnifier, what is typed (or "Search 38 games"), and a clear button once something is
    /// typed. Typing anywhere on the library types here.
    fn search_box(&mut self, r: Rect, total: usize) {
        let text = self.view.search.clone();
        let clear_w = if text.is_empty() { 0 } else { self.s(32) };
        let draw = Draw::Search {
            placeholder: format!("Search {total} {}", if total == 1 { "game" } else { "games" }),
            clear_w,
            text_w: self.tw(&text, Font::Body),
            text: text.clone(),
        };
        let mut it = Item::new(r, draw)
            .key("search")
            .role(Role::Edit)
            .name("Search games")
            .click(Action::Search);
        it.value = Some(text);
        self.add(it);
        if clear_w > 0 {
            let mut it = Item::new(rect(r.right() - clear_w, r.y, clear_w, r.height), Draw::SearchClear)
                .key("search:clear")
                .name("Clear search")
                .click(Action::ClearSearch);
            it.arrow_skip = true;
            self.add(it);
        }
    }

    /// A game in the library: its name, what it changes under it, its HDR switch (on or never) and a chevron. The
    /// row opens the game's page; the switch is a control of its own.
    fn game_row(&mut self, rr: Rect, game: &Game) {
        let recipe = game_recipe(&game_info(self.snap, game));
        let l = self.s(12);
        let chev_off = rr.width - l - self.s(16); // from the row's left
        let tg_off = chev_off - self.s(10) - self.s(40);
        let tw = tg_off - self.s(12) - l;
        let run_w = if game.running { self.tw(RUN_MARK, Font::Caption) } else { 0 };
        let name_w = (tw - run_w).min(self.tw(&game.name, Font::Body));
        let flip = Action::Send(Command::SetGameHdr {
            exe: game.exe.clone(),
            on: !game.hdr,
        });
        let draw = Draw::GameRow {
            name: game.name.clone(),
            recipe: recipe.clone(),
            name_w,
            run_w,
        };
        let running = if game.running { ", running" } else { "" };
        let mut it = Item::new(rr, draw)
            .key(format!("row:{}", game.exe))
            .name(format!("{}{running}, {recipe}", game.name))
            .click(Action::Page(game.exe.clone()));
        it.scrolls = true;
        it.ring_inside = true;
        it.right_opens = true;
        it.space = Some(flip.clone());
        self.add(it);
        let tg = rect(
            rr.x + tg_off - self.s(4),
            rr.y + (self.row_h - self.s(28)) / 2,
            self.s(48),
            self.s(28),
        );
        let mut it = Item::new(tg, Draw::Switch)
            .key(format!("hdr:{}", game.exe))
            .role(Role::Check)
            .checked(game.hdr)
            .name(format!("HDR for {}", game.name))
            .click(flip);
        it.scrolls = true;
        it.arrow_skip = true;
        it.radius = self.s(14);
        self.add(it);
    }

    // ---- Games: a game's page ----

    /// A game's page: its name and exe (and launcher), a setup hint when something has to be created first, then
    /// one card per layer in Live's order. The cards scroll when they don't fit; the footer bar has the pencil
    /// for the file behind them.
    fn page(&mut self, mut y: i32, game: &Game) -> i32 {
        let (w, m) = (self.w, self.m);
        let (cw, g, row, gap) = (w - 2 * m, self.s(8), self.s(52), self.s(4));
        let snap = self.snap;
        let gi = game_info(snap, game);
        let cards = game_cards(&gi);

        // The game's name and what it is.
        let launcher = gi.launcher.as_ref().map_or(String::new(), |l| format!(" · {l}"));
        let subline = format!("{}.exe{launcher}", gi.exe);
        let st = rect(m, y - self.s(4), cw, self.s(28) + self.s(16));
        let run_w = if gi.running { self.tw(RUN_MARK, Font::Caption) } else { 0 };
        let sub_w = (st.width - self.s(8) - run_w).min(self.tw(&subline, Font::Caption));
        let name = format!("{}, {subline}{}", gi.name, if gi.running { ", running" } else { "" });
        let title = Draw::Title {
            name: gi.name.clone(),
            subline,
            sub_w,
            run_w,
        };
        self.add(Item::new(st, title).key("title").role(Role::Text).name(name));
        y = st.bottom() + g;
        let (top, from) = (y, self.items.len());

        if let Some(hint) = page_hint(snap, game) {
            y += self.hint_bar(rect(m, y, cw, 0), hint) + g;
        }

        // HDR: on, or never.
        self.group(rect(m, y, cw, row), 1);
        let flip = Command::SetGameHdr {
            exe: gi.exe.clone(),
            on: !gi.hdr,
        };
        self.card_toggle(
            rect(m, y, cw, row),
            Tile {
                key: "ghdr",
                icon: "hdr",
                label: "HDR",
                desc: cards[0].desc.clone(),
                on: gi.hdr,
                ends: (true, true),
                recording: false,
                off_word: "Never",
            },
            Action::Send(flip),
        );
        y += row + gap;
        y = self.bright_card(rect(m, y, cw, row), &gi) + gap;
        y = self.area_card(rect(m, y, cw, row), game, &gi, &cards[2]) + gap;
        let stretch = &cards[3];
        self.group(rect(m, y, cw, row), 1);
        let open = stretch.enabled.then_some(Action::Sub(Sub::Stretch));
        self.page_row(rect(m, y, cw, row), "card:stretch", stretch, true, open);
        y += row + gap;
        self.group(rect(m, y, cw, row), 1);
        self.page_row(rect(m, y, cw, row), "card:scaling", &cards[4], false, None);
        y += row;
        let content = y - top + self.s(4);

        let bar_h = self.s(48);
        let shown = flyout_body(self.metrics.work_area_h, self.s(12), top + self.s(8) + bar_h, content, row);
        self.scroller(from, rect(0, top, w, shown), content, row);
        y = top + shown + self.s(8);
        let file = flyout_file(&snap.app, "game", self.view.bright_open);
        self.games_footer(y, bar_h, format!("Saved in {}", file_name(file)), file);
        y + bar_h
    }

    /// A setup hint on the page: what has to be created in NVIDIA Control Panel, or the latest notification about
    /// this game. Returns its height.
    fn hint_bar(&mut self, r: Rect, text: String) -> i32 {
        let tx = self.s(14) + self.s(20) + self.s(12);
        let text_h = self.th(&text, Font::Caption, r.width - tx - self.s(12));
        let h = self.s(48).max(text_h + self.s(24));
        let draw = Draw::Hint {
            text: text.clone(),
            text_h,
        };
        self.add(Item::new(rect(r.x, r.y, r.width, h), draw).key("hint").role(Role::Text).name(text));
        h
    }

    /// A card of the page that isn't a switch: its icon, title and description, its value on the right and – when
    /// it opens a list – a chevron. click None: it can't be changed now, or it only informs.
    fn page_row(&mut self, r: Rect, key: &str, card: &GameCard, opens: bool, click: Option<Action>) {
        let draw = Draw::PageRow {
            card: card.clone(),
            opens,
            value_w: self.tw(&card.value, Font::Caption) + self.s(2),
        };
        let mut it = Item::new(r, draw)
            .key(key)
            .role(if opens { Role::Button } else { Role::Text })
            .name(format!("{}, {}", card.title, card.value))
            .tip(card.desc.clone());
        it.on = card.on;
        it.ring_inside = true;
        it.listed = opens && click.is_none();
        it.click = click;
        self.add(it);
    }

    /// SDR brightness: the level (or "Windows'") on the right; a click opens a slider 0–100 under it, with the
    /// nits it means, and "Use Windows' level". Returns where the card ends.
    fn bright_card(&mut self, row: Rect, gi: &GameInfo) -> i32 {
        let open = self.view.bright_open;
        let level = self.view.slide_level.unwrap_or(gi.brightness);
        let windows_now = self.snap.windows_sdr_level.unwrap_or(-1);
        let exp_h = if open {
            self.s(8) + self.s(32) + self.s(32) + self.s(12)
        } else {
            0
        };
        let whole = rect(row.x, row.y, row.width, row.height + exp_h);
        self.add(Item::new(whole, Draw::OpenCard { row_h: row.height }));
        let value = brightness_text(level);
        let draw = Draw::Bright {
            level,
            hdr: gi.hdr,
            open,
            value_w: self.tw(&value, Font::Caption) + self.s(2),
        };
        let mut it = Item::new(row, draw)
            .key("card:bright")
            .name("SDR brightness")
            .tip(if open { "Hide the slider" } else { "Set its own level" })
            .click(Action::Bright);
        it.on = level >= 0;
        it.ring_inside = true;
        it.expanded = Some(open);
        it.value = Some(value);
        self.add(it);
        if !open {
            return row.bottom();
        }

        // The slider: its track from the text column to the nits, the thumb 18 px.
        let (left, nits_w) = (row.x + self.s(46), self.s(64));
        let sx = left - self.s(9);
        let sr = rect(
            sx,
            row.bottom() + self.s(8),
            row.right() - self.s(12) - nits_w - self.s(8) - sx,
            self.s(32),
        );
        let slider = Draw::Slider {
            level,
            windows: windows_now,
            nits_w,
        };
        let mut it = Item::new(sr, slider)
            .key("slider")
            .role(Role::Slider)
            .name(format!("SDR brightness for {}", gi.name))
            .click(Action::Slide);
        it.radius = self.s(4);
        it.listed = true;
        it.slider = Some((sr.x + self.s(9), sr.width - self.s(18)));
        it.value = Some(if level < 0 {
            "Windows' level".to_string()
        } else {
            format!("{level}, {} nits", brightness_nits(level))
        });
        self.add(it);

        // "Use Windows' level": a check box. Unticked, the game gets Windows' level now as its own.
        let windows = level < 0;
        let label = "Use Windows' level";
        let cb_w = self.s(20) + self.s(8) + self.tw(label, Font::Body) + self.s(8);
        let cb = rect(left - self.s(4), sr.bottom(), cb_w + self.s(4), self.s(32));
        let set = Command::SetBrightness {
            exe: gi.exe.clone(),
            level: windows.then(|| step_brightness(-1, windows_now, 0)),
        };
        self.add(
            Item::new(cb, Draw::Check(label))
                .key("bright:windows")
                .role(Role::Check)
                .checked(windows)
                .name(label)
                .click(Action::Send(set)),
        );
        row.bottom() + exp_h
    }

    /// Competitive area: a switch. Off → on opens the list of sizes; on → off takes the area (and its stretch)
    /// away. While on, it shows the screen to scale with the area 1:1 in the middle and the stretched resolution
    /// inside it, and the size with "More…", which opens the full list. Returns where it ends.
    fn area_card(&mut self, row: Rect, game: &Game, gi: &GameInfo, card: &GameCard) -> i32 {
        let (full, inches) = screen_now(self.snap, game);
        let pw = row.width - self.s(46) - self.s(12);
        let ph = match full {
            // Why the limits: a display that reports a broken size must not make a picture taller than any screen.
            Some(f) if f.width > 0 => (f64::from(pw) * f64::from(f.height) / f64::from(f.width))
                .round_ties_even()
                .clamp(0.0, 4.0 * f64::from(pw)) as i32,
            _ => pw * 9 / 16,
        };
        let exp_h = match gi.area {
            Some(_) => self.s(10) + ph + self.s(8) + self.s(32) + self.s(12),
            None => 0,
        };
        let whole = rect(row.x, row.y, row.width, row.height + exp_h);
        self.add(Item::new(whole, Draw::OpenCard { row_h: row.height }));
        let click = match gi.area {
            Some(_) => Action::Send(Command::SetArea {
                exe: gi.exe.clone(),
                mode: None,
            }),
            None => Action::Sub(Sub::Res),
        };
        let on = gi.area.is_some();
        self.card_toggle(
            row,
            Tile {
                key: "garea",
                icon: "area",
                label: "Competitive area",
                desc: card.desc.clone(),
                on,
                ends: (true, !on),
                recording: false,
                off_word: "Off",
            },
            click,
        );
        let Some(area) = gi.area else { return row.bottom() };

        let label = area_label(Some(area), full, inches);
        let stretch = gi.stretch.map(mode_text);
        let scr = rect(row.x + self.s(46), row.bottom() + self.s(10), pw, ph);
        let over = stretch.as_ref().map_or(String::new(), |s| format!(", {s} stretched over it"));
        let preview = Draw::Preview {
            picture: area_preview(full, Some(area), gi.stretch),
            stretched: stretch.is_some(),
            line1: stretch.as_ref().map_or(label.clone(), |s| format!("{s} stretched")),
            line2: stretch.as_ref().map(|_| format!("over {label}")),
        };
        self.add(
            Item::new(scr, preview)
                .key("preview")
                .role(Role::Text)
                .name(format!("Competitive area {label}{over}")),
        );

        // The size: the one chosen, and More… for the full list (at the rate it is switched at).
        let seg = rect(scr.x, scr.bottom() + self.s(8), pw, self.s(32));
        self.add(Item::new(seg, Draw::Trough));
        let cur = if area.hz > 0 {
            format!("{} @ {} Hz", mode_text(area), area.hz)
        } else {
            mode_text(area)
        };
        let more_w = self.tw("More…", Font::Label) + self.s(32);
        let cur_r = rect(
            seg.x + self.s(2),
            seg.y + self.s(2),
            seg.width - self.s(4) - more_w,
            seg.height - self.s(4),
        );
        let more_r = rect(cur_r.right(), cur_r.y, more_w, cur_r.height);
        let mut it = Item::new(cur_r, Draw::Segment(cur.clone()))
            .key("seg:area")
            .role(Role::Radio)
            .checked(true)
            .name(format!("Competitive area {cur}"))
            .tip("Choose another size")
            .click(Action::Sub(Sub::Res));
        it.radius = self.s(3);
        self.add(it);
        let mut it = Item::new(more_r, Draw::Segment("More…".to_string()))
            .key("seg:more")
            .name("More sizes")
            .tip(format!("Every size the display has, at {} Hz", hz_for(self.snap, game)))
            .click(Action::Sub(Sub::Res));
        it.radius = self.s(3);
        self.add(it);
        row.bottom() + exp_h
    }

    // ---- Games: the lists ----

    /// A list under a view: the programs running with a window (to add one), or – from a game's page – every size
    /// the display offers at the game's rate, or the sizes that fit inside its area, to stretch over it. A pick
    /// saves it, applies it if the game runs, and goes back to the page.
    fn list(&mut self, y: i32) -> i32 {
        let (m, cw, g) = (self.m, self.w - 2 * self.m, self.s(8));
        self.row_h = self.s(44);
        let (snap, row_h) = (self.snap, self.row_h);
        let game = self.page.clone();
        let stretch_list = self.sub == Some(Sub::Stretch);
        let programs = self.programs;
        let names: Vec<&String> = match game {
            Some(_) => Vec::new(),
            None => {
                let has_hdr = |n: &String| snap.games.iter().any(|g| g.hdr && &g.exe == n);
                programs.iter().filter(|n| !has_hdr(n)).collect()
            }
        };
        // The sizes, under a first row for none: Off / Not stretched.
        let sizes = game.as_ref().map_or(Vec::new(), |g| size_list(snap, g, stretch_list));
        let count = if game.is_some() { 1 + sizes.len() } else { names.len() } as i32;
        let sub_view = game.is_some();
        let foot_h = if sub_view { self.s(52) } else { self.s(4) };
        let fixed = games_fixed(self.metrics.k, sub_view, false);
        let visible = flyout_rows(self.metrics.work_area_h, self.s(12), fixed, row_h, count);
        let c3 = rect(m, y + self.s(4), cw, visible * row_h + foot_h);
        self.rows(rect(c3.x, c3.y, c3.width, visible * row_h), count);
        if count == 0 {
            self.empty("No programs".to_string());
        }
        let row_at = |i: usize| rect(c3.x, c3.y + i as i32 * row_h, c3.width, row_h);
        for (i, name) in names.into_iter().enumerate() {
            let add = Command::SetGameHdr {
                exe: name.clone(),
                on: true,
            };
            let mut it = Item::new(row_at(i), Draw::Pick(name.clone()))
                .key(format!("pick:{name}"))
                .name(format!("Add {name}.exe"))
                .click(Action::SendBack(add));
            it.scrolls = true;
            it.ring_inside = true;
            self.add(it);
        }
        let mut hz = 0;
        if let Some(game) = &game {
            let (full, inches) = screen_now(snap, game);
            hz = hz_for(snap, game);
            let chosen = if stretch_list { game.area.and(game.stretch) } else { game.area };
            let rows = std::iter::once((None, None)).chain(sizes.into_iter().map(|r| (Some(r.mode), r.only)));
            for (i, (mode, only)) in rows.enumerate() {
                let size = mode.map_or("off".to_string(), |m: Mode| format!("{}x{}", m.width, m.height));
                let key = format!("mode:{}{size}", if stretch_list { "own:" } else { "" });
                let selected = match (mode, chosen) {
                    (None, None) => true,
                    (Some(m), Some(c)) => (m.width, m.height) == (c.width, c.height),
                    _ => false,
                };
                let (label, detail, pick) = if stretch_list {
                    (
                        mode.map_or("Not stretched".to_string(), mode_text),
                        mode.map_or("1:1 in the area".to_string(), aspect_text),
                        Command::SetStretch {
                            exe: game.exe.clone(),
                            mode,
                        },
                    )
                } else {
                    // A picked size keeps the rate the game's area had, not the row's.
                    let keep_hz = game.area.map_or(0, |a| a.hz);
                    (
                        mode.map_or("Off".to_string(), mode_text),
                        match mode {
                            Some(m) => size_text(m, full, inches),
                            None if full.is_none() => String::new(),
                            None => "Full screen".to_string(),
                        },
                        Command::SetArea {
                            exe: game.exe.clone(),
                            mode: mode.map(|m| Mode { hz: keep_hz, ..m }),
                        },
                    )
                };
                let mut it = match only {
                    // The display has this size, but not at this rate: shown, said, not to be picked.
                    Some(why) => {
                        let mut it = Item::new(
                            row_at(i),
                            Draw::ModeRow {
                                label: label.clone(),
                                detail: why.clone(),
                                selected: false,
                                only: true,
                            },
                        )
                        .name(format!("{label}, {why}, not at {hz} Hz"))
                        .tip(format!("The display has {label} {why}, not at {hz} Hz"));
                        it.listed = true;
                        it
                    }
                    None => {
                        let name = if detail.is_empty() {
                            label.clone()
                        } else {
                            format!("{label}, {detail}")
                        };
                        let row = Draw::ModeRow {
                            label,
                            detail,
                            selected,
                            only: false,
                        };
                        let mut it = Item::new(row_at(i), row).name(name).click(Action::SendBack(pick));
                        it.selected = selected;
                        it
                    }
                };
                it.key = Some(key);
                it.role = Role::Radio;
                it.scrolls = true;
                it.ring_inside = true;
                self.add(it);
            }
        }
        if let Some(game) = &game {
            let note = if stretch_list {
                let over = game.area.map_or("the area".to_string(), mode_text);
                format!("For borderless games. Stretched by the GPU over {over}.")
            } else {
                format!("Missing one? Create it in NVIDIA Control Panel, at {hz} Hz.")
            };
            let r = rect(
                c3.x + self.s(4),
                self.list_clip.bottom() + self.s(4),
                c3.width - self.s(8),
                foot_h - self.s(8),
            );
            let label = Draw::Label {
                text: note,
                font: Font::Caption,
                ink: Ink::Text2,
                on: Bg::Surface,
                align: Align::WrapMiddle,
            };
            self.add(Item::new(r, label));
        }
        let y = c3.bottom() + g;
        let view = match (&game, stretch_list) {
            (None, _) => "add",
            (_, true) => "stretch",
            _ => "res",
        };
        let file = flyout_file(&snap.app, view, false);
        let foot = if game.is_none() {
            "Programs with a window open".to_string()
        } else {
            format!("Saved in {}", file_name(file))
        };
        self.games_footer(y, self.s(48), foot, file);
        y + self.s(48)
    }
}

/// How an item looks right now. In the window each value runs on a spring; at rest it is where the item says.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub hover: f64,
    pub press: f64,
    pub on: f64,
    pub busy: f64,  // 0 → 1: a spinner takes the item's place
    pub width: f64, // a pill that sizes to what it says, in pixels
    pub shake: f64, // a sideways nudge, in pixels: something didn't work
}

impl Look {
    /// The item at rest, under the mouse or not.
    pub fn rest(item: &Item, hovered: bool) -> Look {
        let unit = |on: bool| if on { 1.0 } else { 0.0 };
        Look {
            hover: unit(hovered),
            press: 0.0,
            on: unit(item.on),
            busy: unit(item.busy),
            width: f64::from(item.width),
            shake: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop::{for_all, Gen};
    use crate::ui::render::{dump, scene};
    use crate::ui::sample::{sample_programs, tests::any_snapshot};

    /// A text measure the checks can count on: every character half its font's size wide, a line a third more
    /// than it high, wrapped by width alone.
    fn fake(k: f32) -> impl Fn(&str, Font, i32) -> (i32, i32) {
        move |text, font, wrap| {
            let w = (text.chars().count() as f32 * font.px() * k * 0.5).ceil() as i32;
            let line = (font.px() * k * 1.33).round() as i32;
            if wrap > 0 {
                (w.min(wrap), line * ((w + wrap - 1) / wrap).max(1))
            } else {
                (w, line)
            }
        }
    }

    const WORK: i32 = 1040; // a 1080p screen's working area

    fn lay(snap: &Snapshot, view: &View, k: f32, work_area_h: i32) -> Layout {
        let measure = fake(k);
        let metrics = Metrics {
            k,
            work_area_h,
            measure: &measure,
        };
        build(snap, view, &sample_programs(), &metrics)
    }

    /// What the harness lays out for this command line, at scale 1 on a 1080p screen.
    fn harness(line: &str) -> Layout {
        let args: Vec<String> = line.split(' ').map(String::from).collect();
        let (snap, mut view) = scene(&args);
        let layout = lay(&snap, &view, 1.0, WORK);
        match view.focus.as_ref().and_then(|key| layout.scroll_for(key)) {
            Some(scroll) => {
                view.scroll = scroll;
                lay(&snap, &view, 1.0, WORK)
            }
            None => layout,
        }
    }

    fn keys(layout: &Layout) -> Vec<&str> {
        layout.items.iter().filter_map(|it| it.key.as_deref()).collect()
    }

    const TABS3: [&str; 3] = ["tab:live", "tab:games", "tab:settings"];
    const LAYERS: [&str; 5] = ["layer:hdr", "layer:bright", "layer:area", "layer:stretch", "layer:scaling"];
    // The library by the name shown, as OrdinalIgnoreCase sorts it.
    const LIBRARY: [&str; 10] = [
        "r5apex",
        "bg3",
        "cs2",
        "cyberpunk2077",
        "eldenring",
        "forzahorizon5",
        "hades2",
        "helldivers2",
        "stardewvalley",
        "valorant",
    ];

    fn joined(parts: &[&[&str]]) -> Vec<String> {
        parts.iter().flat_map(|p| p.iter().map(|s| s.to_string())).collect()
    }

    #[test]
    fn live_lists_the_status_the_five_layers_what_holds_switching_back_and_the_update() {
        for state in ["running", "stretch", "grace", "recording", "idle"] {
            let layout = harness(&format!("--tab live --state {state}"));
            let wanted = joined(&[&TABS3, &["pause", "status"], &LAYERS, &["tile:recording", "update"]]);
            assert_eq!(wanted, keys(&layout), "{state}");
            assert_eq!(484, layout.height, "{state}: 48 + 44 + 8, the body's 324, 8 and the 52 px footer");
        }
        let paused = harness("--tab live --state paused");
        let wanted = joined(&[
            &TABS3,
            &["pause", "status"],
            &LAYERS,
            &["paused", "resume", "tile:recording", "update"],
        ]);
        assert_eq!(wanted, keys(&paused));
        assert_eq!(484 + 52 + 8, paused.height, "the caution bar and its gap");
        assert_eq!(Some("Resume switching"), paused.find("pause").unwrap().name.as_deref());

        let no_update = harness("--tab live --no-update");
        assert!(no_update.find("update").is_none());
        assert_eq!(100 + 324 + 12, no_update.height, "no footer: the margin under the body");
        let notice = harness("--tab live --notice A-notice-to-show");
        assert_eq!(484 + 6 + 16, notice.height, "the status card grows by the notice and its gap");
        assert_eq!(rect(12, 48, 348, 44 + 22), notice.card);
        assert!(notice
            .find("status")
            .unwrap()
            .name
            .as_ref()
            .unwrap()
            .ends_with(". A-notice-to-show"));
        assert!(notice.find("status").unwrap().in_card && !notice.find("status").unwrap().below);
        assert!(notice.find("layer:hdr").unwrap().below && notice.find("layer:hdr").unwrap().scrolls);
    }

    #[test]
    fn settings_lists_its_two_groups_and_the_footer() {
        let layout = harness("--tab settings");
        let wanted = joined(&[
            &TABS3,
            &["delay:3", "delay:10", "delay:30", "delay:60", "tile:recording", "shortcut"],
            &["tile:startup", "updates", "update", "switchlog", "openlog", "folder", "exit"],
        ]);
        assert_eq!(wanted, keys(&layout));
        assert_eq!(
            492, layout.height,
            "48, a body of 384 (two headers of 36 less 4, six rows of 52, 4), 8, the 52 px footer"
        );
        let chosen = layout.find("delay:3").unwrap();
        assert!(chosen.on && chosen.selected && chosen.role == Role::Radio && !layout.find("delay:10").unwrap().on);
        assert_eq!(Some(Action::Send(Command::SetDelay(30))), layout.find("delay:30").unwrap().click);
        let segments: i32 = ["delay:3", "delay:10", "delay:30", "delay:60"]
            .iter()
            .map(|key| layout.find(key).unwrap().rect.width)
            .sum();
        assert_eq!(
            140 - 4,
            segments,
            "the four segments fill the control, the last taking what is left"
        );
        assert!(harness("--tab settings --no-update").find("update").is_none());
        assert_eq!(Some(Action::Send(Command::Exit)), layout.find("exit").unwrap().click);
    }

    #[test]
    fn the_library_lists_every_game_by_name_each_with_its_switch() {
        let layout = harness("--tab games");
        let rows: Vec<String> = LIBRARY
            .iter()
            .flat_map(|exe| [format!("row:{exe}"), format!("hdr:{exe}")])
            .collect();
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        assert_eq!(joined(&[&TABS3, &["look", "add", "search"], &rows, &["edit"]]), keys(&layout));
        assert_eq!(
            372, layout.height,
            "48, 4, the search's 40, five rows of 44, 4, 8, the 48 px footer"
        );
        assert_eq!(
            (rect(12, 92, 348, 220), 220, 44),
            (layout.list_clip, layout.scroll_max, layout.row_h)
        );
        let row = layout.find("row:cs2").unwrap();
        assert_eq!(Some(Action::Page("cs2".to_string())), row.click);
        assert!(row.scrolls && row.right_opens && row.ring_inside);
        let flip = Action::Send(Command::SetGameHdr {
            exe: "cs2".to_string(),
            on: false,
        });
        assert_eq!(
            (Some(&flip), Some(&flip)),
            (row.space.as_ref(), layout.find("hdr:cs2").unwrap().click.as_ref())
        );
        assert_eq!(Some("Counter-Strike 2, running, HDR · SDR 40 · 2368 × 1332"), row.name.as_deref());
        assert!(layout.find("hdr:cs2").unwrap().arrow_skip && !layout.find("hdr:hades2").unwrap().on);

        let found = harness("--tab games --search cs2");
        assert_eq!(
            joined(&[&TABS3, &["look", "add", "search", "search:clear", "row:cs2", "hdr:cs2", "edit"]]),
            keys(&found)
        );
        assert_eq!(372 - 4 * 44, found.height, "one row");
        let none = harness("--tab games --search zzz");
        assert_eq!(joined(&[&TABS3, &["look", "add", "search", "search:clear", "edit"]]), keys(&none));
        assert_eq!(
            372 - 4 * 44,
            none.height,
            "never fewer than one row's room: it says nothing matches"
        );
        assert!(none
            .items
            .iter()
            .any(|it| matches!(&it.draw, Draw::Label { text, .. } if text == "No games match “zzz”")));
    }

    #[test]
    fn a_games_page_lists_its_cards_in_lives_order() {
        let page = ["back", "title", "tile:ghdr", "card:bright"];
        let area = ["tile:garea", "preview", "seg:area", "seg:more"];
        let rest = ["card:stretch", "card:scaling", "edit"];
        let cs2 = harness("--view game --game cs2");
        assert_eq!(joined(&[&page, &area, &rest]), keys(&cs2));
        // 96 to the cards; HDR 52 + 4, brightness 52 + 4, the area 52 + (10 + 163 + 8 + 32 + 12) + 4, stretch
        // 52 + 4, scaling 52, 4; then 8 and the 48 px footer. The picture: 290 wide, 290 × 1440 / 2560 high.
        assert_eq!(96 + 505 + 8 + 48, cs2.height);
        assert_eq!(rect(58, 270, 290, 163), cs2.find("preview").unwrap().rect);
        assert_eq!(Some(Action::Back), cs2.find("back").unwrap().click);
        assert_eq!(None, cs2.find("card:scaling").unwrap().click, "NVIDIA scaling only informs");
        assert_eq!(Role::Text, cs2.find("card:scaling").unwrap().role);
        assert_eq!(Some(Action::Sub(Sub::Stretch)), cs2.find("card:stretch").unwrap().click);
        assert_eq!(
            Some(Action::Edit(r"C:\Sample\HdrSwitch\resolutions.txt".to_string())),
            cs2.find("edit").unwrap().click
        );
        assert_eq!(Some("Edit resolutions.txt"), cs2.find("edit").unwrap().tip.as_deref());

        let open = harness("--view game --game cs2 --expand brightness");
        assert_eq!(joined(&[&page, &["slider", "bright:windows"], &area, &rest]), keys(&open));
        assert_eq!(cs2.height + 8 + 32 + 32 + 12, open.height);
        assert_eq!(Some("Edit brightness.txt"), open.find("edit").unwrap().tip.as_deref());
        let slider = open.find("slider").unwrap();
        assert_eq!(
            Some((58, 360 - 12 - 64 - 8 - 49 - 18)),
            slider.slider,
            "the track, from the text column to the nits"
        );
        assert_eq!(Some("40, 240 nits"), slider.value.as_deref());
        assert_eq!(Some(true), open.find("card:bright").unwrap().expanded);

        let hint = harness("--view game --game r5apex");
        assert_eq!(
            joined(&[&["back", "title", "hint", "tile:ghdr", "card:bright"], &area, &rest]),
            keys(&hint)
        );
        // Three lines of 16 px in the fake measure: the bar grows past its 48 px to keep 12 px round them.
        assert_eq!(rect(12, 96, 348, 3 * 16 + 24), hint.find("hint").unwrap().rect);
        assert_eq!(cs2.height + 72 + 8, hint.height, "the hint bar and its gap");
        let never = harness("--view game --game hades2");
        assert_eq!(joined(&[&page, &["tile:garea"], &rest]), keys(&never));
        assert_eq!(cs2.height - 225, never.height, "no area: its card is closed");
        let lone = never.find("card:stretch").unwrap();
        assert!(
            lone.click.is_none() && lone.listed,
            "stretch needs an area: kept for the keyboard, not clickable"
        );
        assert_eq!(Some(Action::Sub(Sub::Res)), never.find("tile:garea").unwrap().click);
        let stretched = harness("--view game --game valorant");
        assert_eq!(keys(&cs2), keys(&stretched));
        assert_eq!(cs2.height, stretched.height);
        assert_eq!(cs2.height, harness("--view game --game cs2 --no-nvidia").height);
        let unknown = harness("--view game --game nosuchgame");
        assert_eq!(
            keys(&never),
            keys(&unknown),
            "a game the library doesn't hold: a page with nothing set"
        );
    }

    #[test]
    fn the_lists_show_up_to_five_rows_over_their_footer() {
        let res = harness("--view res --game cs2");
        let k = keys(&res);
        assert_eq!(["back", "mode:off", "mode:2368x1332", "mode:1920x1080", "mode:1600x900"], k[..5]);
        assert!(
            k.contains(&"mode:2072x1296") && k.contains(&"mode:1024x768") && k.last() == Some(&"edit"),
            "{k:?}"
        );
        assert_eq!(48 + 4 + 5 * 44 + 52 + 8 + 48, res.height);
        let chosen = res.find("mode:2368x1332").unwrap();
        assert!(chosen.selected && chosen.role == Role::Radio);
        let pick = Command::SetArea {
            exe: "cs2".to_string(),
            mode: Some(Mode {
                width: 1920,
                height: 1080,
                hz: 0,
            }),
        };
        assert_eq!(
            Some(Action::SendBack(pick)),
            res.find("mode:1920x1080").unwrap().click,
            "the area's own rate is kept"
        );
        let only = res.find("mode:1280x720").unwrap();
        assert!(only.click.is_none() && only.listed, "a size at other rates only can't be picked");
        assert_eq!(Some("1280 × 720, only at 60, 120 Hz, not at 240 Hz"), only.name.as_deref());

        let stretch = harness("--view stretch --game valorant");
        let k = keys(&stretch);
        assert_eq!(["back", "mode:own:off"], k[..2]);
        assert!(
            k[2..k.len() - 1].iter().all(|key| key.starts_with("mode:own:")) && k.last() == Some(&"edit"),
            "{k:?}"
        );
        assert!(stretch.find("mode:own:1776x1332").unwrap().selected && !stretch.find("mode:own:off").unwrap().selected);
        assert_eq!(res.height, stretch.height);
        let closed = harness("--view stretch --game hades2");
        assert_eq!(
            keys(&harness("--view game --game hades2")),
            keys(&closed),
            "a stretch list without an area closes"
        );

        let add = harness("--view add");
        assert_eq!(["back", "pick:discord", "pick:obs64", "pick:spotify", "edit"], keys(&add)[..]);
        assert_eq!(48 + 4 + 3 * 44 + 4 + 8 + 48, add.height);
        let add_it = Command::SetGameHdr {
            exe: "obs64".to_string(),
            on: true,
        };
        assert_eq!(Some(Action::SendBack(add_it)), add.find("pick:obs64").unwrap().click);
        assert_eq!(keys(&add), keys(&harness("--view add --tab settings")), "a view lives under Games");
    }

    const VIEWS: [&str; 16] = [
        "--tab live --state running",
        "--tab live --state paused",
        "--tab live --state idle --no-update",
        "--tab live --notice A-notice-to-show",
        "--tab games",
        "--tab games --search counter",
        "--tab games --search zzz",
        "--tab settings",
        "--view game --game cs2",
        "--view game --game cs2 --expand brightness",
        "--view game --game valorant",
        "--view game --game r5apex",
        "--view game --game hades2",
        "--view res --game cs2",
        "--view stretch --game valorant",
        "--view add",
    ];

    fn contains(outer: Rect, inner: Rect) -> bool {
        inner.x >= outer.x && inner.y >= outer.y && inner.right() <= outer.right() && inner.bottom() <= outer.bottom()
    }

    #[test]
    fn nothing_overlaps_its_neighbour_and_everything_is_on_the_panel() {
        for line in VIEWS {
            let layout = harness(line);
            let panel = rect(0, 0, layout.width, layout.height);
            assert_eq!(372, layout.width, "{line}");
            // The list as long as it is, of which the clip shows a part.
            let list = Rect {
                height: layout.list_clip.height + layout.scroll_max,
                ..layout.list_clip
            };
            assert!(contains(panel, layout.list_clip), "{line}: the list {:?}", layout.list_clip);
            for it in &layout.items {
                // A section's header starts 4 px above its list, as in C#: only what can be pressed is held to it.
                let home = if it.scrolls && it.key.is_some() { list } else { panel };
                assert!(it.rect.width > 0 && it.rect.height > 0, "{line}: {:?} has no size", it.key);
                assert!(
                    contains(home, it.rect)
                        || (it.scrolls
                            && it.key.is_none()
                            && contains(
                                Rect {
                                    height: i32::MAX / 2,
                                    ..panel
                                },
                                it.rect
                            )),
                    "{line}: {:?} at {:?} is outside {home:?}",
                    it.key,
                    it.rect
                );
            }
            // Two controls share pixels only when one is inside the other (a row and its own switch).
            let keyed: Vec<&Item> = layout.items.iter().filter(|it| it.key.is_some()).collect();
            for (i, a) in keyed.iter().enumerate() {
                // A list's rows run on under what is below the list: there the clip hides them.
                for b in keyed[i + 1..].iter().filter(|b| b.scrolls == a.scrolls) {
                    let apart = a.rect.right() <= b.rect.x
                        || b.rect.right() <= a.rect.x
                        || a.rect.bottom() <= b.rect.y
                        || b.rect.bottom() <= a.rect.y;
                    let nested = contains(a.rect, b.rect) || contains(b.rect, a.rect);
                    assert!(apart || nested, "{line}: {:?} and {:?} overlap", a.key, b.key);
                }
            }
            let unique: std::collections::HashSet<&str> = keys(&layout).into_iter().collect();
            assert_eq!(unique.len(), keys(&layout).len(), "{line}: a key twice");
        }
    }

    #[test]
    fn focus_on_a_row_further_down_scrolls_it_to_the_lists_bottom_edge() {
        let top = harness("--tab games --focus row:eldenring");
        assert_eq!(0, top.scroll, "the fifth row is in view already");
        let last = harness("--tab games --focus row:valorant");
        assert_eq!((220, 220), (last.scroll, last.scroll_max));
        let row = last.find("row:valorant").unwrap();
        assert_eq!(last.list_clip.bottom(), last.on_screen(row).bottom(), "its bottom at the list's");
        let sixth = harness("--tab games --focus hdr:forzahorizon5");
        assert_eq!(44 - 8, sixth.scroll, "a row's switch: 8 px short of its row's bottom");
        let fixed = harness("--tab games --focus search");
        assert_eq!(
            (0, None),
            (fixed.scroll, fixed.scroll_for("search")),
            "not in the list: nothing scrolls"
        );
        assert_eq!(None, fixed.scroll_for("nosuchkey"));
        assert_eq!(0, harness("--tab settings --focus delay:10").scroll);
        let far = harness("--view res --game cs2 --focus mode:1024x768");
        assert_eq!(far.scroll_max, far.scroll);
        assert_eq!(far.list_clip.bottom(), far.on_screen(far.find("mode:1024x768").unwrap()).bottom());
    }

    #[test]
    fn a_low_screen_shows_fewer_rows_and_scrolls_the_rest() {
        let args = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        let (snap, view) = scene(&args("--tab games"));
        // 400 px of working area: 400 - 24 - the 152 px round the rows leaves room for five rows of 44; 300: two.
        assert_eq!(220, lay(&snap, &view, 1.0, 400).list_clip.height);
        let low = lay(&snap, &view, 1.0, 300);
        assert_eq!((2 * 44, 8 * 44), (low.list_clip.height, low.scroll_max));
        assert_eq!(372 - 3 * 44, low.height);
        assert_eq!(44, lay(&snap, &view, 1.0, 0).list_clip.height, "never fewer than one row");

        let (snap, view) = scene(&args("--tab live"));
        let low = lay(&snap, &view, 1.0, 400);
        // 400 - 24 - (100 above the body + 8 + the 52 px footer) = 216 of the body's 324.
        assert_eq!((rect(0, 100, 372, 216), 108), (low.list_clip, low.scroll_max));
        assert_eq!(100 + 216 + 8 + 52, low.height);
        let scrolled = View { scroll: 5000, ..view };
        assert_eq!(108, lay(&snap, &scrolled, 1.0, 400).scroll, "kept within the list");
    }

    #[test]
    fn lengths_scale_with_the_monitor_rounded_as_dotnet_rounds_them() {
        for (k, width) in [(1.25, 465), (1.5, 558), (2.0, 744), (1.75, 651)] {
            let (snap, view) = scene(&["--tab".to_string(), "settings".to_string()]);
            let layout = lay(&snap, &view, k, 4000);
            assert_eq!(width, layout.width, "372 × {k}");
            let s = |v: f64| (v * f64::from(k)).round_ties_even() as i32;
            let body = 2 * s(36.0) - s(4.0) + 6 * s(52.0) + s(4.0);
            assert_eq!(s(48.0) + body + s(8.0) + s(52.0), layout.height, "at {k}");
        }
        // 2.5 px is 2, 7.5 px is 8: ties go to the even number.
        let (snap, view) = scene(&[]);
        let layout = lay(&snap, &view, 1.25, 4000);
        assert_eq!((15, 10), (layout.items[0].rect.x, layout.find("tab:live").unwrap().rect.y - 2 + 4));
    }

    #[test]
    fn the_dump_has_a_line_of_numbers_for_every_item() {
        let layout = harness("--tab games --focus row:valorant");
        let text = dump(&layout);
        assert_eq!(layout.items.len(), text.lines().count());
        assert!(
            text.contains("tab:games\t62\t6\t55\t36\ttab\tGames\tin\t2\r\n"),
            "the second item told: {text}"
        );
        assert!(
            text.contains("row:valorant\t12\t268\t348\t44\tbutton\tVALORANT, HDR"),
            "where it is after scrolling: {text}"
        );
        assert!(text.contains("hdr:cs2\t") && text.contains("\tcheck\tHDR for Counter-Strike 2\t"));
        assert!(text.lines().all(|line| line.split('\t').count() == 9), "nine fields a line");
        let row = |key: &str| {
            text.lines()
                .find(|l| l.starts_with(key))
                .expect(key)
                .rsplit_once('\t')
                .unwrap()
                .0
                .to_string()
        };
        assert!(row("row:valorant\t").ends_with("\tin"), "a row in the list: {text}");
        assert!(row("row:forzahorizon5\t").ends_with("\tin"), "the first row in view");
        assert!(row("row:eldenring\t").ends_with("\tout"), "the row just above it is scrolled out");
        let top = text.lines().find(|l| l.starts_with("row:")).expect("the first row");
        assert!(top.contains("\tout\t"), "the first row is scrolled out of the list: {top}");
    }

    #[test]
    fn at_rest_an_item_looks_as_it_says() {
        let layout = harness("--tab live");
        let hdr = Look::rest(layout.find("layer:hdr").unwrap(), false);
        assert_eq!((1.0, 0.0, 0.0), (hdr.on, hdr.hover, hdr.busy));
        let update = layout.find("update").unwrap();
        let look = Look::rest(update, true);
        assert_eq!((1.0, 0.0, f64::from(update.width)), (look.hover, look.on, look.width));
        assert!(update.width > 0 && update.width <= update.rect.width, "the pill fits its place");
    }

    fn any_view(g: &mut Gen, snap: &Snapshot) -> View {
        let exes: Vec<String> = snap.games.iter().map(|game| game.exe.clone()).collect();
        let page = match g.int(0, 3) {
            0 => None,
            1 => Some(g.text("abc", 0, 4)),
            _ => exes.first().map(|_| g.pick(&exes)),
        };
        View {
            tab: g.pick(&TABS),
            picking: g.one_in(4),
            page,
            sub: g.pick(&[None, None, Some(Sub::Res), Some(Sub::Stretch)]),
            search: g.text(" abc2", 0, 5),
            bright_open: g.bool(),
            slide_level: g.pick(&[None, Some(0), Some(55), Some(100)]),
            log_empty: g.bool(),
            focus: None,
            hover: None,
            scroll: g.pick(&[0, 1, 44, 10_000, -5]),
            since_ms: g.int(0, 5000) as i32,
        }
    }

    #[test]
    fn prop_ui_any_snapshot_can_be_laid_out() {
        for_all(
            "every tab and view of any snapshot lays out at scales 1 to 3 without a panic, into rectangles on the panel",
            0,
            |g| {
                let snap = any_snapshot(g);
                let view = any_view(g, &snap);
                (
                    snap,
                    view,
                    g.double(1.0, 3.0) as f32,
                    g.pick(&[0, 300, 720, 1040, 2100, i32::MAX / 2]),
                )
            },
            |(snap, view, k, work)| {
                let layout = lay(snap, view, *k, *work);
                let s = |v: f64| (v * f64::from(*k)).round_ties_even() as i32;
                if layout.width != s(372.0) || layout.height <= 0 || layout.height > 100_000 {
                    return Some(format!("a panel of {} × {}", layout.width, layout.height));
                }
                if layout.scroll < 0 || layout.scroll > layout.scroll_max {
                    return Some(format!("scrolled to {} of {}", layout.scroll, layout.scroll_max));
                }
                let bad = |r: Rect| r.x < 0 || r.y < 0 || r.width < 0 || r.height < 0 || r.right() > layout.width;
                if let Some(it) = layout.items.iter().find(|it| bad(it.rect)) {
                    return Some(format!("{:?} is at {:?}", it.key, it.rect));
                }
                if let Some(it) = layout.items.iter().find(|it| !it.scrolls && it.rect.bottom() > layout.height) {
                    return Some(format!("{:?} at {:?} is below the panel's {}", it.key, it.rect, layout.height));
                }
                let keys = keys(&layout);
                let unique: std::collections::HashSet<&&str> = keys.iter().collect();
                if unique.len() != keys.len()
                    && snap.games.iter().map(|g| &g.exe).collect::<std::collections::HashSet<_>>().len() == snap.games.len()
                {
                    return Some(format!("a key twice: {keys:?}"));
                }
                dump(&layout);
                None
            },
        );
    }
}
