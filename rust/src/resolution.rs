//! The competitive resolution: a smaller desktop mode shown 1:1 in the middle of the panel while a game runs, or a
//! lower one of the game's own stretched over that area by the GPU's scaler. The rules that decide (profiles in
//! resolutions.txt, resolution.state, the fallbacks, keeping the mode, following the game's window) are plain
//! functions here; the displays' side is at the end; engine/modes.rs carries the decisions out.
//!
//! Why ChangeDisplaySettingsEx: with CDS_FULLSCREEN the change is temporary by design. Windows never writes it to the
//! registry, so a reboot, sign-out or a NULL-mode call always comes back at the mode saved in display settings.
//! DM_DISPLAYFIXEDOUTPUT = DMDFO_CENTER asks the driver to keep sending the panel its native signal and to show the
//! smaller desktop centred, with black borders (what NVIDIA calls "No scaling").
//!
//! A stretch: the desktop goes to the game's resolution, and the display path's desktop image region (where on the
//! signal Windows puts the desktop) is set to the centred area (SetDisplayConfig, virtual-mode aware). The driver
//! carries that out with its scan-out scaler, aimed at a smaller rectangle. It only holds while nothing else sets a
//! mode (a game in exclusive fullscreen makes Windows rebuild the path with the driver's own scaling); the scaler only
//! enlarges, so a mode that would have to shrink is never asked for; and Windows doesn't drop it when the process
//! dies, as it does a CDS_FULLSCREEN mode, so the next start puts it back.
//!
//! In a test run a display in `displays.fake` (hdr.rs) can have a fifth field, its modes, and then stands in for a
//! real one here too. Words separated by spaces, each optional:
//!   modes=2560x1440@240,2368x1332@240   the modes it offers (default: the current one)
//!   current=2560x1440@240               the desktop now (default: the first mode)
//!   saved=2560x1440@240                 the mode saved in display settings (default: the current one)
//!   panel=2560x1440                     the panel's native size, the signal (default: the saved mode's size)
//!   inches=27                           the diagonal from the EDID (default: 0, unknown)
//!   refuse=1920x1080@144                modes Windows refuses to set or go back to (failed(-1)); a mode not offered
//!                                       is bad-mode(-2)
//!   area=2368x1332                      the desktop is stretched over this centred area (the app writes it)
//!   scales                              the driver stretches a smaller mode instead of centring it
//!   refuse-stretch                      SetDisplayConfig refuses a stretch (sdc=87)
//!   hide-stretch                        SetDisplayConfig takes a stretch, but the picture isn't stretched
//! The app writes the line back when it sets a mode, and tells itself the display changed, as Windows would. A
//! script plays "the game set its own mode" by writing another current=, and "the user changed the settings" by
//! writing another saved= and current=; the once-a-second look finds it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::contract::{near, Mode};
use crate::data::Data;
use crate::games::{ignore_case, normalize};
use crate::hdr;
use crate::nvidia;

// ---- modes and pictures ----

/// "2368 × 1332" (`Resolution.Mode.Text`).
pub fn text(m: Mode) -> String {
    format!("{} × {}", m.width, m.height)
}

/// What the display path looks like: the desktop (source) and the signal the panel gets (target).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Picture {
    pub source: (i32, i32),
    pub target: (i32, i32),
    /// DISPLAYCONFIG_SCALING: 1 identity, 2 centered, 3 stretched, 4 aspect ratio, 128 preferred.
    pub scaling: i32,
}

impl Picture {
    pub fn centered(&self) -> bool {
        self.scaling == 2 || (self.scaling == 1 && self.source == self.target)
    }
}

/// The display path shows the desktop centred (or 1:1 on a signal of its own size).
pub fn centred(p: Option<Picture>) -> bool {
    p.is_some_and(|p| p.centered())
}

/// A competitive mode this app set (the C# `ActiveMode`).
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    /// Which one: the C# compares these by reference ("still the mode it was a moment ago").
    pub n: u64,
    pub gdi: String,
    /// The display, as it is known after a reboot (`Display::id`).
    pub id: String,
    pub mode: Mode,
    /// The saved mode it returns to.
    pub back: Option<Mode>,
    /// The competitive area `mode` is stretched over; None: `mode` is the area itself, shown 1:1.
    pub area: Option<Mode>,
    /// "" for a mode taken over after a restart, before its game is found.
    pub game: String,
    /// The NVIDIA scaling setting to put back, or -1 if this app didn't change it.
    pub scaling_back: i32,
    /// No scaling couldn't be taken (the desktop wasn't at its saved mode): tried again with the next re-apply.
    pub scaling_pending: bool,
    /// The stretched resolution the profile asks for, when the plain area is used instead.
    pub fell_back: Option<Mode>,
    /// A stretched mode that didn't show as stretched right after it was set: looked at again.
    pub unverified: bool,
    /// A 1:1 mode was shown centred right after it was set: losing that is a reset.
    pub centred: bool,
    /// When it was set again after a reset, for the budget.
    pub reapplied: Vec<i64>,
    /// The budget ran out, and the desktop hasn't been in this mode since.
    pub gave_up: bool,
    /// The last decision about it, and the mode the desktop was in then.
    pub last: Verdict,
    pub last_current: Option<Mode>,
}

impl Held {
    pub fn new(gdi: &str, id: &str, mode: Mode, back: Option<Mode>, area: Option<Mode>, game: &str, scaling_back: i32) -> Held {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Held {
            n: NEXT.fetch_add(1, Relaxed),
            gdi: gdi.to_string(),
            id: id.to_string(),
            mode,
            back,
            area,
            game: game.to_string(),
            scaling_back,
            scaling_pending: false,
            fell_back: None,
            unverified: false,
            centred: false,
            reapplied: Vec::new(),
            gave_up: false,
            last: Verdict::None,
            last_current: None,
        }
    }

    /// "2368 × 1332", or "1776 × 1332 stretched to 2368 × 1332".
    pub fn text(&self) -> String {
        match self.area {
            None => text(self.mode),
            Some(area) => format!("{} stretched to {}", text(self.mode), text(area)),
        }
    }

    /// As resolution.state has it.
    pub fn state(&self) -> ModeState {
        let (back, area) = (self.back.unwrap_or_default(), self.area.unwrap_or_default());
        ModeState {
            gdi: self.gdi.clone(),
            id: Some(self.id.clone()).filter(|id| !id.is_empty()),
            width: self.mode.width,
            height: self.mode.height,
            hz: self.mode.hz,
            scaling_back: self.scaling_back,
            area_width: area.width,
            area_height: area.height,
            back_width: back.width,
            back_height: back.height,
            back_hz: back.hz,
        }
    }
}

/// The mode this app set as the log writes it: "1776x1332@240/area=2368x1332(game=cs2,scalingBack=2)", or "-".
pub fn ours_text(m: Option<&Held>) -> String {
    let Some(m) = m else { return "-".to_string() };
    let area = m.area.map(|a| format!("/area={}x{}", a.width, a.height)).unwrap_or_default();
    let game = if m.game.is_empty() { "?" } else { &m.game };
    format!(
        "{}x{}@{}{area}(game={game},scalingBack={})",
        m.mode.width, m.mode.height, m.mode.hz, m.scaling_back
    )
}

/// The active mode is what this profile (and its stretched resolution, if it has one) asks for.
pub fn matches(a: &Held, p: Mode, own: Option<Mode>) -> bool {
    let area = a.area.unwrap_or(a.mode);
    // One Hz off is the same rate (`rate`).
    if p.width != area.width || p.height != area.height || (p.hz != 0 && (p.hz - a.mode.hz).abs() > 1) {
        return false;
    }
    let size = |m: Mode| (m.width, m.height);
    match (a.area, own) {
        // A plain area used because the stretch couldn't be had is still that profile's mode.
        (None, None) => true,
        (None, Some(own)) => a.fell_back.is_some_and(|f| size(f) == size(own)),
        (Some(_), own) => own.is_some_and(|own| size(own) == size(a.mode)),
    }
}

// ---- resolutions.txt ----

/// What a new resolutions.txt starts with.
pub const PROFILE_HEADER: [&str; 8] = [
    "# Display Switch - competitive resolutions. While one of these games runs, the screen switches to this",
    "# resolution, shown 1:1 in the middle with black borders, and goes back when the game closes.",
    "# One game per line: exe, resolution, optional @refresh rate (otherwise the current one). Text after # is a note.",
    "# The resolution must be in Windows' list: create it in NVIDIA Control Panel > Change resolution > Customize.",
    "# For a game in borderless (fullscreen windowed) mode, add  stretch 1776x1332  after the resolution: the game",
    "# then runs at that lower resolution, stretched over the competitive one. It has to fit inside it.",
    "# Easier: the tray icon, Games, then the game: its page sets both. Changes apply as soon as you save.",
    "",
];

/// One game's line of resolutions.txt.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub name: String,
    pub mode: Mode,
    /// The stretched resolution; None: none, or too small to be one.
    pub own: Option<Mode>,
    /// The note after #, "" for none.
    pub label: String,
}

/// One line of resolutions.txt: "cs2.exe  2368x1332", "cs2.exe 2368 × 1332 @ 240 Hz", "valorant.exe 2368x1332
/// stretch 1776x1332", each with an optional note after #. None for anything else: a note, a blank line, a typo.
// Why: the C# reads a line with the regular expression
//   ^(.+?)\s+(\d{3,5})\s*[x×]\s*(\d{3,5})(?:\s*@\s*(\d{2,4})(?:\s*hz)?)?(?:\s+stretch(?:ed)?\s*:?\s*(\d{3,5})\s*[x×]\s*(\d{3,5}))?$
// (ignoring case) on the trimmed text before the #; this reads the same lines by hand: the name is the shortest
// start of the line after which the rest matches. .NET's \d is any decimal digit; only 0 to 9 are read here (int.Parse
// then fails on the others in the C#, which ends that app).
pub fn parse_profile(raw: &str) -> Option<Profile> {
    let (line, label) = match raw.split_once('#') {
        Some((line, note)) => (line, note.trim()),
        None => (raw, ""),
    };
    let chars: Vec<char> = line.trim().chars().collect();
    let (name, mode, own) = (1..chars.len()).filter(|&at| chars[at].is_whitespace()).find_map(|at| {
        let mut rest = Cursor { s: &chars, at };
        rest.spaces();
        let (mode, own) = rest.profile()?;
        Some((chars[..at].iter().collect::<String>(), mode, own))
    })?;
    let name = normalize(&name)?;
    if mode.width < 320 || mode.height < 200 {
        return None;
    }
    let own = own.filter(|own| own.width >= 320 && own.height >= 200);
    Some(Profile {
        name,
        mode,
        own,
        label: label.to_string(),
    })
}

/// Reads a profile line's text after the name, by the parts of the C#'s regular expression.
struct Cursor<'a> {
    s: &'a [char],
    at: usize,
}

impl Cursor<'_> {
    fn spaces(&mut self) -> usize {
        let from = self.at;
        while self.s.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
        self.at - from
    }

    /// A run of digits, as long as the expression allows. Its whole run: a longer one leaves nothing that could follow.
    fn number(&mut self, min: usize, max: usize) -> Option<i32> {
        let from = self.at;
        while self.s.get(self.at).is_some_and(char::is_ascii_digit) {
            self.at += 1;
        }
        let digits: String = self.s[from..self.at].iter().collect();
        if (min..=max).contains(&digits.len()) {
            digits.parse().ok()
        } else {
            self.at = from;
            None
        }
    }

    fn word(&mut self, word: &str) -> bool {
        let n = word.chars().count();
        let there: String = self.s.iter().skip(self.at).take(n).collect();
        let same = there.chars().count() == n && ignore_case(&there) == ignore_case(word);
        if same {
            self.at += n;
        }
        same
    }

    /// W x H, with any spaces around the x (or ×).
    fn size(&mut self) -> Option<(i32, i32)> {
        let from = self.at;
        let size = (|| {
            let w = self.number(3, 5)?;
            self.spaces();
            if !(self.word("x") || self.word("\u{d7}")) {
                return None;
            }
            self.spaces();
            Some((w, self.number(3, 5)?))
        })();
        if size.is_none() {
            self.at = from;
        }
        size
    }

    /// An optional part: kept if it reads, else as if it weren't there.
    fn optional<T>(&mut self, part: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let from = self.at;
        let found = part(self);
        if found.is_none() {
            self.at = from;
        }
        found
    }

    fn profile(&mut self) -> Option<(Mode, Option<Mode>)> {
        let (width, height) = self.size()?;
        let hz = self.optional(|c| {
            c.spaces();
            c.word("@").then_some(())?;
            c.spaces();
            let hz = c.number(2, 4)?;
            c.optional(|c| {
                c.spaces();
                c.word("hz").then_some(())
            });
            Some(hz)
        });
        let own = self.optional(|c| {
            (c.spaces() > 0).then_some(())?;
            c.word("stretch").then_some(())?;
            c.word("ed");
            c.spaces();
            c.word(":");
            c.spaces();
            let (width, height) = c.size()?;
            Some(Mode { width, height, hz: 0 })
        });
        let mode = Mode {
            width,
            height,
            hz: hz.unwrap_or(0),
        };
        (self.at == self.s.len()).then_some((mode, own))
    }
}

/// "cs2.exe   2368x1332@240   stretch 1776x1332   # Counter-Strike 2" (no note if it would only repeat the name).
// Why: .NET's PadRight counts UTF-16 units, and TrimEnd takes off Unicode white space as str::trim_end does.
pub fn format_profile(game: &str, p: Mode, own: Option<Mode>, label: &str) -> String {
    let pad = |text: String, width: usize| {
        let units = text.encode_utf16().count();
        text + &" ".repeat(width.saturating_sub(units))
    };
    let rate = if p.hz > 0 { format!("@{}", p.hz) } else { String::new() };
    let mut line = pad(format!("{game}.exe"), 35) + " " + &pad(format!("{}x{}{rate}", p.width, p.height), 16);
    if let Some(own) = own {
        line = line + " " + &pad(format!("stretch {}x{}", own.width, own.height), 18);
    }
    if label == game {
        line.trim_end().to_string()
    } else {
        format!("{line} # {label}")
    }
}

/// resolutions.txt as it is to be saved, from the lines it has now (None: a new file, which gets the header). A game's
/// line whose resolution didn't change stays exactly as written; a changed one is rewritten in its place; a removed
/// one goes, as does a second line for the same game. Games that have no line yet are added at the end, by their
/// note. Every line that isn't a resolution (notes, blank lines, a line with a typo) stays where it is.
pub fn profile_file(
    old: Option<&[String]>,
    profiles: &BTreeMap<String, Mode>,
    stretches: &BTreeMap<String, Mode>,
    label_of: &dyn Fn(&str) -> String,
) -> Vec<String> {
    let header: Vec<String> = PROFILE_HEADER.iter().map(|line| line.to_string()).collect();
    let mut lines = Vec::new();
    let mut done: Vec<&str> = Vec::new();
    for raw in old.unwrap_or(&header) {
        let Some(line) = parse_profile(raw) else {
            lines.push(raw.clone());
            continue;
        };
        let Some((name, want)) = profiles.get_key_value(&line.name) else {
            continue;
        };
        if done.contains(&name.as_str()) {
            continue;
        }
        done.push(name);
        let want_own = stretches.get(name).copied();
        let same = line.mode == *want && line.own == want_own;
        lines.push(if same {
            raw.clone()
        } else {
            format_profile(name, *want, want_own, &label_of(name))
        });
    }
    // Why: .NET's OrderBy with OrdinalIgnoreCase is a stable sort on the upper-cased UTF-16 text.
    let mut new: Vec<(&String, &Mode)> = profiles.iter().filter(|(name, _)| !done.contains(&name.as_str())).collect();
    new.sort_by_cached_key(|(name, _)| ignore_case(&label_of(name)));
    lines.extend(
        new.into_iter()
            .map(|(name, p)| format_profile(name, *p, stretches.get(name).copied(), &label_of(name))),
    );
    lines
}

// ---- resolution.state ----

/// resolution.state: the mode this app set and what to put back. Width 0 is a record of the NVIDIA scaling setting
/// only, left to put back after the mode itself was gone.
#[derive(Clone, Debug, PartialEq)]
pub struct ModeState {
    /// \\.\DISPLAY1, as it was when written.
    pub gdi: String,
    /// The display across reboots (`Display::id`); None: a file from an older version.
    pub id: Option<String>,
    pub width: i32,
    pub height: i32,
    pub hz: i32,
    /// The NVIDIA scaling setting to put back, or -1.
    pub scaling_back: i32,
    /// The area a stretched mode fills, or 0.
    pub area_width: i32,
    pub area_height: i32,
    /// The saved mode when it was set (what it goes back to), or 0: not recorded.
    pub back_width: i32,
    pub back_height: i32,
    pub back_hz: i32,
}

impl Default for ModeState {
    fn default() -> ModeState {
        ModeState {
            gdi: String::new(),
            id: None,
            width: 0,
            height: 0,
            hz: 0,
            scaling_back: -1,
            area_width: 0,
            area_height: 0,
            back_width: 0,
            back_height: 0,
            back_hz: 0,
        }
    }
}

impl ModeState {
    /// The recorded mode to go back to.
    pub fn back(&self) -> Option<Mode> {
        (self.back_width > 0 && self.back_height > 0 && self.back_hz > 0).then_some(Mode {
            width: self.back_width,
            height: self.back_height,
            hz: self.back_hz,
        })
    }

    pub fn scaling_only(gdi: &str, back: i32, id: Option<&str>) -> ModeState {
        ModeState {
            gdi: gdi.to_string(),
            id: id.map(str::to_string),
            scaling_back: back,
            ..ModeState::default()
        }
    }
}

/// "\\.\DISPLAY1|2368|1332|240|7|0|0|\\?\DISPLAY#…|2560|1440|240": GDI name, mode, scaling to put back, stretched
/// area, display id, the mode to go back to (left out if it isn't known). Older versions read the first seven fields
/// the same way and ignore the rest.
pub fn format_mode_state(m: &ModeState) -> String {
    let id = m.id.as_deref().unwrap_or("");
    let rest = if m.back().is_some() {
        format!("|{id}|{}|{}|{}", m.back_width, m.back_height, m.back_hz)
    } else if id.is_empty() {
        String::new()
    } else {
        format!("|{id}")
    };
    format!(
        "{}|{}|{}|{}|{}|{}|{}{rest}",
        m.gdi, m.width, m.height, m.hz, m.scaling_back, m.area_width, m.area_height
    )
}

/// A number as .NET's int.TryParse reads one: spaces (tab to carriage return, and the space) around it, a sign.
pub(crate) fn net_int(s: &str) -> Option<i32> {
    s.trim_matches(|c| matches!(c, '\t'..='\r' | ' ')).parse().ok()
}

/// resolution.state as written by this version or an older one ("gdi|w|h|hz", "…|scaling", "…|scaling|areaW|areaH"),
/// or None if it isn't one.
// Why: .NET's Trim() takes Unicode white space off both ends, as str::trim does.
pub fn parse_mode_state(text: &str) -> Option<ModeState> {
    let f: Vec<&str> = text.trim().split('|').collect();
    if f.len() < 4 || f[0].trim().is_empty() {
        return None;
    }
    let (width, height, hz) = (net_int(f[1])?, net_int(f[2])?, net_int(f[3])?);
    let back = if f.len() > 4 { net_int(f[4])? } else { -1 };
    let (area_width, area_height) = if f.len() > 6 { (net_int(f[5])?, net_int(f[6])?) } else { (0, 0) };
    if width < 0 || height < 0 || hz < 0 || area_width < 0 || area_height < 0 {
        return None;
    }
    let id = f.get(7).map(|id| id.trim()).filter(|id| !id.is_empty());
    // A broken mode to go back to: as if none was recorded.
    let back_mode = if f.len() > 10 {
        match (net_int(f[8]), net_int(f[9]), net_int(f[10])) {
            (Some(w), Some(h), Some(hz)) if w > 0 && h > 0 && hz > 0 => (w, h, hz),
            _ => (0, 0, 0),
        }
    } else {
        (0, 0, 0)
    };
    Some(ModeState {
        gdi: f[0].trim().to_string(),
        id: id.map(str::to_string),
        width,
        height,
        hz,
        scaling_back: back.max(-1),
        area_width,
        area_height,
        back_width: back_mode.0,
        back_height: back_mode.1,
        back_hz: back_mode.2,
    })
}

// ---- when it can't be had exactly (the C#'s Fallback.cs) ----
//
// The refresh rate (`rate`). Windows reports whole Hz, and the same 239.76 Hz shows up as 239 on one size and 240 on
// another, so a size is looked for at the wanted rate (the profile's @Hz, or the desktop's current rate), then one
// Hz above or below it (logged, not notified), then, without an @Hz in the profile, at the highest rate it has that
// isn't above the desktop's (said), else not at all.
//
// The mode (`choose`), the first that exists: the stretch over the area at the wanted rate (or one Hz off); the
// plain area 1:1 at the wanted rate (or one Hz off), so the stretch is given up before the rate; without an @Hz,
// whichever of the two has the higher rate below the desktop's (the stretch if they are equal); else nothing, and a
// notification says what to create.

/// The highest of the rates that isn't above the desktop's, or 0.
pub fn lower(desktop_hz: i32, rates: &[i32]) -> i32 {
    rates.iter().copied().filter(|&r| r > 0 && r <= desktop_hz).max().unwrap_or(0)
}

/// The rate to switch a size at: the wanted one, one Hz off it, or (only if the profile names no rate) the highest
/// the size has up to the desktop's current rate. 0: none.
pub fn rate(wanted: i32, explicit_hz: bool, desktop_hz: i32, rates: &[i32]) -> i32 {
    let near = near(wanted, rates);
    if near > 0 || explicit_hz {
        near
    } else {
        lower(desktop_hz, rates)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// What the profile asks for, at the wanted rate.
    AsWanted,
    /// What the profile asks for, one Hz off: the same rate as Windows rounds it for this size.
    NearRate,
    /// What the profile asks for, at a lower rate.
    OtherRate,
    /// The plain area instead of the stretched resolution.
    NoStretch,
    /// Neither exists: nothing is switched.
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub kind: Kind,
    /// The desktop mode to set; None: nothing.
    pub mode: Option<Mode>,
    /// The area `mode` is stretched over; None: `mode` is shown 1:1.
    pub area: Option<Mode>,
    /// The notice's key: "missing", "no-stretch", "rate"; None: nothing to say.
    pub reason: Option<&'static str>,
    /// What the user is told.
    pub message: Option<String>,
    /// The choice in the log's words.
    pub why: String,
}

/// What to switch to. area and stretch give the sizes (stretch None: none wanted); rates, the refresh rates at which
/// the display offers each (the area's, the stretch's); game is the name used in the notification.
pub fn choose(
    area: Mode,
    stretch: Option<Mode>,
    wanted_hz: i32,
    explicit_hz: bool,
    desktop_hz: i32,
    (area_rates, stretch_rates): (&[i32], &[i32]),
    game: &str,
) -> Plan {
    let a_near = near(wanted_hz, area_rates);
    let nothing = |message: String, why: String| Plan {
        kind: Kind::Nothing,
        mode: None,
        area: None,
        reason: Some("missing"),
        message: Some(message),
        why,
    };
    let plain = |hz: i32, message: String, why: String| Plan {
        kind: Kind::NoStretch,
        mode: Some(at(area, hz)),
        area: None,
        reason: Some("no-stretch"),
        message: Some(message),
        why,
    };
    if let Some(stretch) = stretch {
        let s_near = near(wanted_hz, stretch_rates);
        if s_near > 0 {
            return stretch_plan(area, stretch, s_near, wanted_hz);
        }
        let none_at = format!("no {} at {wanted_hz} Hz{}", size(stretch), has(stretch_rates));
        if a_near > 0 {
            return plain(
                a_near,
                format!(
                    "{} at {wanted_hz} Hz doesn't exist yet: playing at {} without the stretch.",
                    text(stretch),
                    text(area)
                ),
                format!("no-stretch ({none_at}: the plain area {} at {a_near} Hz, 1:1)", size(area)),
            );
        }
        let (s_low, a_low) = if explicit_hz {
            (0, 0)
        } else {
            (lower(desktop_hz, stretch_rates), lower(desktop_hz, area_rates))
        };
        if s_low > 0 && s_low >= a_low {
            return stretch_plan(area, stretch, s_low, wanted_hz);
        }
        let both = format!("{none_at}, no {} at {wanted_hz} Hz{}", size(area), has(area_rates));
        if a_low > 0 {
            return plain(
                a_low,
                format!(
                    "Neither {} nor {} exists at {wanted_hz} Hz: playing at {} at {a_low} Hz without the stretch.",
                    text(stretch),
                    text(area),
                    text(area)
                ),
                format!("no-stretch ({both}: the plain area at {a_low} Hz, the highest it has up to the desktop's {desktop_hz} Hz)"),
            );
        }
        return nothing(
            format!(
                "No {} or {} at {wanted_hz} Hz for {game}. Create it as a custom resolution in NVIDIA Control Panel.",
                text(stretch),
                text(area)
            ),
            format!("nothing ({both}{})", no_lower(explicit_hz, desktop_hz)),
        );
    }
    let hz = rate(wanted_hz, explicit_hz, desktop_hz, area_rates);
    if hz == 0 {
        return nothing(
            format!(
                "No {} at {wanted_hz} Hz for {game}. Create it as a custom resolution in NVIDIA Control Panel.",
                text(area)
            ),
            format!(
                "nothing (no {} at {wanted_hz} Hz{}{})",
                size(area),
                has(area_rates),
                no_lower(explicit_hz, desktop_hz)
            ),
        );
    }
    let kind = kind_of(hz, wanted_hz);
    let other = kind == Kind::OtherRate;
    Plan {
        kind,
        mode: Some(at(area, hz)),
        area: None,
        reason: other.then_some("rate"),
        message: other.then(|| format!("{} doesn't exist at {wanted_hz} Hz: playing at {hz} Hz.", text(area))),
        why: rate_why(&size(area), hz, wanted_hz),
    }
}

fn stretch_plan(area: Mode, stretch: Mode, hz: i32, wanted_hz: i32) -> Plan {
    let kind = kind_of(hz, wanted_hz);
    let other = kind == Kind::OtherRate;
    Plan {
        kind,
        mode: Some(at(stretch, hz)),
        area: Some(at(area, hz)),
        reason: other.then_some("rate"),
        message: other.then(|| format!("{} doesn't exist at {wanted_hz} Hz: playing at {hz} Hz.", text(stretch))),
        why: rate_why(&format!("{} stretched over {}", size(stretch), size(area)), hz, wanted_hz),
    }
}

fn kind_of(hz: i32, wanted_hz: i32) -> Kind {
    match (hz - wanted_hz).abs() {
        0 => Kind::AsWanted,
        1 => Kind::NearRate,
        _ => Kind::OtherRate,
    }
}

fn rate_why(what: &str, hz: i32, wanted_hz: i32) -> String {
    match (hz - wanted_hz).abs() {
        0 => format!("as-wanted ({what} at {hz} Hz)"),
        1 => format!("near-rate ({what} at {hz} Hz: the wanted {wanted_hz} Hz as Windows rounds it for this size)"),
        _ => format!("other-rate ({what} at {hz} Hz: not at {wanted_hz} Hz, this is the highest it has up to the desktop's rate)"),
    }
}

fn at(m: Mode, hz: i32) -> Mode {
    Mode { hz, ..m }
}

fn size(m: Mode) -> String {
    format!("{}x{}", m.width, m.height)
}

fn has(rates: &[i32]) -> String {
    if rates.is_empty() {
        " (at no rate)".to_string()
    } else {
        format!(" (only at {} Hz)", join(rates))
    }
}

/// "60,144,240".
pub fn join(rates: &[i32]) -> String {
    rates.iter().map(i32::to_string).collect::<Vec<_>>().join(",")
}

fn no_lower(explicit_hz: bool, desktop_hz: i32) -> String {
    if explicit_hz {
        "; the profile names the rate, so no other is used".to_string()
    } else {
        format!("; none at or below the desktop's {desktop_hz} Hz")
    }
}

/// What to tell the user when a stretch that exists couldn't be had and the plain area is used instead.
pub fn stretch_failed_text(stretch: Mode, area: Mode) -> String {
    format!(
        "{} couldn't be stretched over {} (the graphics driver didn't take it): playing at {} without the stretch.",
        text(stretch),
        text(area),
        text(area)
    )
}

// ---- NVIDIA's No scaling ----

/// How setting No scaling went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    None,
    /// No NVIDIA driver, another GPU's display, or an error: nothing to do, nothing to say.
    Unreadable,
    /// It already keeps a smaller mode in the middle.
    AlreadyCentres,
    /// The desktop wasn't at its saved mode: tried again when our mode is next set from the saved one.
    NotAtSaved,
    /// The driver refused it.
    Refused,
    /// The driver took it, and reads back something that doesn't centre.
    NotStuck,
    /// The driver took it, and it can't be read back: taken for set.
    Unverified,
    Taken,
}

/// How setting No scaling went: what the driver answered, and what the setting reads back as.
pub fn took(set: bool, after: i32) -> Take {
    match (after >= 0, set) {
        (true, _) if nvidia::centres(after) => Take::Taken,
        (true, true) => Take::NotStuck,
        (false, true) => Take::Unverified,
        _ => Take::Refused,
    }
}

/// This app changed the setting and has one to put back.
pub fn changed(t: Take) -> bool {
    matches!(t, Take::Taken | Take::Unverified)
}

/// What to tell the user when No scaling isn't set; None: it is, or there is no NVIDIA driver to set it.
pub fn scaling_hint(t: Take) -> Option<String> {
    const WHAT: &str = "NVIDIA's scaling couldn't be set to No scaling: a game in exclusive fullscreen may fill the screen instead of staying in the middle. ";
    match t {
        Take::NotAtSaved => Some(format!(
            "{WHAT}The desktop wasn't at its normal resolution when the game started; it is tried again when the resolution is next set."
        )),
        Take::Refused | Take::NotStuck => Some(format!(
            "{WHAT}In NVIDIA Control Panel › Adjust desktop size and position, choose No scaling, or play in borderless mode."
        )),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restore {
    /// This app didn't change it.
    Nothing,
    /// Still the No scaling this app set, and the desktop is at its saved mode: put back now.
    PutBack,
    /// Still ours, but the desktop isn't at its saved mode: kept for the next opportunity.
    Defer,
    /// Can't be read right now: kept (in resolution.state too) for the next opportunity.
    Unreadable,
    /// Reads as something else: the user changed it, theirs is left alone and ours forgotten.
    UserChanged,
}

/// What to do with the scaling setting this app has to put back (back; below 0: none), given what the driver says
/// now (below 0: unreadable). Only a readable, different value means the user changed it.
pub fn restore_scaling(now: i32, back: i32, at_saved: bool) -> Restore {
    if back < 0 {
        Restore::Nothing
    } else if now < 0 {
        Restore::Unreadable
    } else if now != nvidia::NO_SCALING {
        Restore::UserChanged
    } else if at_saved {
        Restore::PutBack
    } else {
        Restore::Defer
    }
}

// ---- keeping the mode while its game runs (the C#'s ModeKeeper.cs) ----
//
// Windows and the driver put the desktop back at the mode saved in display settings for reasons of their own (HDR
// switched, waking up, a monitor plugged in again, a secure-desktop prompt, Alt+Tab out of an exclusive-fullscreen
// game). `decide` is the one place that says what to do about a desktop that isn't in our mode. The rules, in order:
//   1. Nothing of ours, paused, or no game with a resolution runs                       -> None (the grace period and
//      the revert deal with a mode nobody needs any more).
//   2. Asked by the scan less than QUIET_MS after Windows reported a display change, or
//      Windows gives no current mode (the monitor is off)                                -> Wait.
//   3. The desktop is in our mode, its picture as we left it                             -> Keep.
//   4. In our mode, but a stretch isn't stretched any more, or a centred 1:1 mode isn't  -> Reapply (see 7).
//   5. The saved mode is no longer the one it was when we switched (and isn't ours)      -> UserChanged (let go of).
//   6. The desktop is in a third mode, neither ours nor the saved one                    -> GameOwnMode (no fight).
//   7. Back at the saved mode: Windows reset it                                          -> Reapply, unless that was
//      done BUDGET times in the last minute, or was given up and only the scan or a retry asks -> GiveUp.
//      A re-apply right after this app's own HDR switch (which always resets the mode) doesn't count.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Verdict {
    #[default]
    None,
    Wait,
    Keep,
    Reapply,
    GameOwnMode,
    UserChanged,
    GiveUp,
}

/// What made us look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum How {
    /// Windows reported a display change; asked once the burst was over.
    #[default]
    DisplayChange,
    /// The PC woke up.
    Resume,
    /// Unlocked, or the console session came back.
    Session,
    /// The once-a-second scan found the desktop out of our mode.
    Scan,
    /// Right after this app switched HDR, which resets the mode.
    OwnSwitch,
    /// A moment after an HDR switch: some drivers reset the mode late.
    HdrVerify,
    /// A game with a resolution started (or Steam is starting one) while a mode is held.
    GameStart,
    /// A re-apply that Windows refused, tried once more.
    Retry,
    /// A stretched mode that didn't show as stretched 500 ms after it was set.
    StretchVerify,
}

/// Re-applies allowed per game in any 60 seconds.
pub const BUDGET: i32 = 3;
pub const BUDGET_MS: i64 = 60_000;
/// How long after the last reported display change the scan leaves the deciding to the display-change check.
pub const QUIET_MS: i32 = 1000;

/// Everything a decision is made from.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    /// The mode this app set; None: none.
    pub want: Option<Mode>,
    /// The area `want` is stretched over; None: shown 1:1.
    pub area: Option<Mode>,
    /// The saved mode when it was set.
    pub back: Option<Mode>,
    /// The desktop now; None: Windows gives none.
    pub current: Option<Mode>,
    /// The mode saved in display settings now.
    pub saved: Option<Mode>,
    /// The display path now; None: not readable.
    pub picture: Option<Picture>,
    /// A stretched mode: the desktop is stretched over `area` right now.
    pub stretched: bool,
    /// A 1:1 mode: it was centred right after this app set it.
    pub was_centred: bool,
    /// A game with a resolution runs (or is just starting).
    pub game_running: bool,
    pub paused: bool,
    /// Re-applies in the last 60 s.
    pub retries: i32,
    /// The budget ran out earlier and the desktop hasn't been in our mode since.
    pub gave_up: bool,
    /// Since Windows last reported a display change; -1: not known, or already waited for.
    pub since_change_ms: i32,
    pub how: How,
}

impl Default for Seen {
    fn default() -> Seen {
        Seen {
            want: None,
            area: None,
            back: None,
            current: None,
            saved: None,
            picture: None,
            stretched: false,
            was_centred: false,
            game_running: false,
            paused: false,
            retries: 0,
            gave_up: false,
            since_change_ms: -1,
            how: How::DisplayChange,
        }
    }
}

pub fn decide(s: &Seen) -> Verdict {
    let Some(want) = s.want.filter(|_| !s.paused && s.game_running) else {
        return Verdict::None;
    };
    let Some(current) = s.current else { return Verdict::Wait };
    if s.how == How::Scan && s.since_change_ms >= 0 && s.since_change_ms < QUIET_MS {
        return Verdict::Wait;
    }
    if want == current {
        let reset = if s.area.is_some() {
            !s.stretched
        } else {
            s.was_centred && s.picture.is_some_and(|p| !p.centered())
        };
        if !reset {
            return Verdict::Keep;
        }
    } else {
        if s.saved.is_some() && s.back.is_some() && s.saved != s.back && s.saved != Some(want) {
            return Verdict::UserChanged;
        }
        if Some(current) != s.saved {
            return Verdict::GameOwnMode;
        }
    }
    if s.how == How::OwnSwitch {
        Verdict::Reapply
    } else if s.retries >= BUDGET || (s.gave_up && matches!(s.how, How::Scan | How::Retry)) {
        Verdict::GiveUp
    } else {
        Verdict::Reapply
    }
}

/// The times (ms on any steady clock) of the re-applies that still count against the budget.
pub fn recent(at: &mut Vec<i64>, now: i64) -> i32 {
    at.retain(|&t| now - t < BUDGET_MS && t <= now);
    at.len() as i32
}

/// What a mode taken over after a crash goes back to. Normally the saved mode; but if our temporary mode is what got
/// saved (a Control Panel change mid-game does that), the mode resolution.state recorded, or else the size of the
/// signal the panel still gets (its native mode) at our rate. None if none of them is known.
pub fn recovered_back(ours: Mode, saved: Option<Mode>, recorded: Option<Mode>, picture: Option<Picture>) -> (Option<Mode>, &'static str) {
    if let Some(saved) = saved.filter(|&s| s != ours) {
        return (Some(saved), "the saved mode");
    }
    if let Some(recorded) = recorded.filter(|&r| r != ours) {
        return (
            Some(recorded),
            "the mode resolution.state recorded (our temporary mode is what is saved in display settings)",
        );
    }
    if let Some(p) = picture.filter(|p| p.target.0 > 0 && p.target.1 > 0 && p.target != (ours.width, ours.height)) {
        return (
            Some(Mode {
                width: p.target.0,
                height: p.target.1,
                hz: ours.hz,
            }),
            "the size of the signal to the panel, its native mode (our temporary mode is what is saved in display settings, and resolution.state recorded no other)",
        );
    }
    let why = if saved.is_none() {
        "nothing (Windows gave no saved mode)"
    } else {
        "the saved mode, which is our own (no other is known)"
    };
    (saved, why)
}

/// The verdict in the log's words.
pub fn verdict_text(v: Verdict, s: &Seen) -> String {
    match v {
        Verdict::None if s.paused => "none (paused)".to_string(),
        Verdict::None if s.want.is_none() => "none (no mode of ours)".to_string(),
        Verdict::None => "none (no game with a resolution runs)".to_string(),
        Verdict::Wait if s.current.is_none() => "wait (Windows gives no current mode: the display is off or gone)".to_string(),
        Verdict::Wait => format!("wait (the display changed {} ms ago: decided once that is over)", s.since_change_ms),
        Verdict::Keep => "keep (still in our mode)".to_string(),
        Verdict::Reapply => {
            let why = if s.want.is_some() && s.want == s.current {
                if s.area.is_some() {
                    "our mode is set but no longer stretched over its area"
                } else {
                    "our mode is set but no longer centred"
                }
            } else if s.how == How::OwnSwitch {
                "our own HDR switch reset the mode"
            } else {
                "Windows or the driver reset it to the saved mode"
            };
            format!("reapply ({why})")
        }
        Verdict::GameOwnMode => "game-own-mode (neither ours nor the saved mode: the game set its own, left alone)".to_string(),
        Verdict::UserChanged => {
            "user-changed (the saved mode itself changed: display settings were changed on purpose, our mode is let go of)".to_string()
        }
        Verdict::GiveUp => {
            let why = if s.retries >= BUDGET {
                format!("re-applied {} times in the last 60 s", s.retries)
            } else {
                "given up earlier, and nothing new happened".to_string()
            };
            format!("give-up ({why}: not re-applied)")
        }
    }
}

// ---- following the game's window (the C#'s Follow.cs) ----

/// Looks in a row a window must be on another screen before the mode follows.
pub const STABLE_SCANS: i32 = 2;
/// Moves per start of a game.
pub const MOVES: i32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    /// No window yet, the window is where the mode is, or it is on a screen that isn't connected.
    Stay,
    /// On another screen, but not for long enough.
    Wait,
    Go,
    /// It would move, but it already did MOVES times since the game started.
    Spent,
}

/// Whether a game's mode follows its window from the screen it is held on (or was last tried on) to another.
pub fn move_mode(held_on: Option<&str>, window_on: Option<&str>, connected: &[String], scans_there: i32, moves_so_far: i32) -> Move {
    let Some(window_on) = window_on.filter(|w| !w.is_empty() && Some(*w) != held_on) else {
        return Move::Stay;
    };
    if !connected.iter().any(|c| c == window_on) {
        Move::Stay
    } else if moves_so_far >= MOVES {
        Move::Spent
    } else if scans_there >= STABLE_SCANS {
        Move::Go
    } else {
        Move::Wait
    }
}

// ---- where a stretch is aimed ----

/// Whether the area is to be measured on the panel's native (preferred) mode instead of the signal it gets right
/// now: when the two differ in size (the monitor is doing the scaling at this moment, so the current signal says
/// nothing about the panel) and the native mode is known at the rate wanted (one Hz off counts), so that its timing
/// can be asked for as it is. Otherwise the current signal is kept.
pub fn aim_at_native(signal: (i32, i32), native: (i32, i32), native_hz: i32, hz: i32) -> bool {
    native.0 > 0 && native.1 > 0 && native != signal && (native_hz - hz).abs() <= 1
}

// ---- the displays ----

/// The mode the desktop is in right now.
pub fn current(data: &Data, gdi: &str) -> Option<Mode> {
    match fake(data, gdi) {
        Some(f) => f.current,
        None => win::current(gdi),
    }
}

/// The mode saved in Windows display settings: what a reboot comes back at.
pub fn saved(data: &Data, gdi: &str) -> Option<Mode> {
    match fake(data, gdi) {
        Some(f) => f.saved,
        None => win::saved(gdi),
    }
}

/// Every mode the display offers: each size at each refresh rate, once, largest first.
pub fn modes(data: &Data, gdi: &str) -> Vec<Mode> {
    let mut all = match fake(data, gdi) {
        Some(f) => f.modes,
        None => win::modes(gdi),
    };
    let mut seen = Vec::new();
    all.retain(|m| {
        let new = !seen.contains(m);
        seen.push(*m);
        new
    });
    // Why: .NET's OrderByDescending(area).ThenByDescending(rate) is a stable sort.
    all.sort_by_key(|m| (std::cmp::Reverse(i64::from(m.width) * i64::from(m.height)), std::cmp::Reverse(m.hz)));
    all
}

/// The refresh rates at which the display offers this size, lowest first.
pub fn rates(data: &Data, gdi: &str, width: i32, height: i32) -> Vec<i32> {
    let mut rates: Vec<i32> = modes(data, gdi)
        .into_iter()
        .filter(|m| m.width == width && m.height == height)
        .map(|m| m.hz)
        .collect();
    rates.sort_unstable();
    rates.dedup();
    rates
}

/// The desktop is in the mode saved in display settings.
pub fn at_saved(data: &Data, gdi: &str) -> bool {
    current(data, gdi).is_some_and(|now| Some(now) == saved(data, gdi))
}

/// Switches the desktop on this display to the mode, centred on the panel, until `restore` (or a reboot). Nothing is
/// written to the registry. ChangeDisplaySettingsEx's answer: 0 is done.
pub fn apply(data: &Data, gdi: &str, mode: Mode) -> i32 {
    match fake(data, gdi) {
        Some(mut f) => {
            let code = f.answer(mode);
            if code == 0 {
                f.current = Some(mode);
                f.area = None;
                f.write(data, gdi);
            }
            code
        }
        None => win::apply(gdi, mode, true),
    }
}

/// Switches to this mode and saves it in display settings, as the Settings app does.
pub fn save(data: &Data, gdi: &str, mode: Mode) -> i32 {
    match fake(data, gdi) {
        Some(mut f) => {
            let code = f.answer(mode);
            if code == 0 {
                (f.current, f.saved, f.area) = (Some(mode), Some(mode), None);
                f.write(data, gdi);
            }
            code
        }
        None => win::apply(gdi, mode, false),
    }
}

/// Back to the mode saved in display settings, scaling included.
pub fn restore(data: &Data, gdi: &str) -> i32 {
    match fake(data, gdi) {
        Some(f) if f.modes.is_empty() || f.saved.is_some_and(|s| f.refuse.contains(&s)) => -1,
        Some(mut f) => {
            (f.current, f.area) = (f.saved, None);
            f.write(data, gdi);
            0
        }
        None => win::restore(gdi),
    }
}

/// Shows the desktop at width × height, stretched over a centred area of the panel with black around it, until
/// `restore`. Whether it worked, and how it went step by step (for the log; the C#'s LastStretch). `cds` is set to
/// ChangeDisplaySettingsEx's last answer, as the C#'s LastCds.
pub fn apply_stretched(data: &Data, gdi: &str, mode: Mode, area: Mode, cds: &mut i32) -> (bool, String) {
    if mode.width > area.width || mode.height > area.height {
        return (false, "does-not-fit".to_string());
    }
    let Some(now) = current(data, gdi) else {
        return (false, "no-current-mode".to_string());
    };
    // In one step where it can be: the size and the region together. Another refresh rate, or a desktop layout
    // Windows won't take as supplied (more displays), needs the mode set first.
    let first = if now.hz == mode.hz {
        let (ok, how) = aim(data, gdi, mode, area);
        if ok {
            return (true, format!("one-step({how})"));
        }
        format!("one-step({how}),")
    } else {
        "one-step(skipped:hz-differs),".to_string()
    };
    *cds = apply(data, gdi, mode);
    if *cds != 0 {
        return (false, format!("{first}set-mode(cds={})", *cds));
    }
    let (ok, how) = aim(data, gdi, mode, area);
    if ok {
        return (true, format!("{first}set-mode(ok),aim({how})"));
    }
    *cds = restore(data, gdi);
    (false, format!("{first}set-mode(ok),aim({how}),restored"))
}

/// The desktop of this display is being stretched over that centred area of the panel right now.
pub fn stretched(data: &Data, gdi: &str, area_w: i32, area_h: i32) -> bool {
    match fake(data, gdi) {
        Some(f) => f.current.is_some() && !f.hide_stretch && f.area == Some((area_w, area_h)),
        None => win::stretched(gdi, area_w, area_h),
    }
}

/// Source and target size of this display's active path.
pub fn read(data: &Data, gdi: &str) -> Option<Picture> {
    match fake(data, gdi) {
        Some(f) => {
            let now = f.current?;
            let source = (now.width, now.height);
            let scaling = if f.area.is_some() || source == f.panel {
                1
            } else if f.scales {
                3
            } else {
                2
            };
            Some(Picture {
                source,
                target: f.panel,
                scaling,
            })
        }
        None => win::read(gdi),
    }
}

/// The panel's diagonal in inches from the monitor's EDID, or 0 if it doesn't say.
pub fn inches(data: &Data, gdi: &str) -> f64 {
    match fake(data, gdi) {
        Some(f) => f.inches,
        None => win::inches(gdi),
    }
}

/// Sets the desktop size and aims it at the centred area: the path's desktop image region. Not saved. Whether
/// Windows took it, and how it went for the log.
fn aim(data: &Data, gdi: &str, mode: Mode, area: Mode) -> (bool, String) {
    let (width, height, area_w, area_h) = (mode.width, mode.height, area.width, area.height);
    let Some(mut f) = fake(data, gdi) else {
        return win::aim(gdi, width, height, mode.hz, area_w, area_h);
    };
    let (tw, th) = f.panel;
    let signal = format!("signal={tw}x{th}");
    if width > area_w || height > area_h || area_w > tw || area_h > th {
        return (false, format!("does-not-fit:{signal}"));
    }
    if f.refuse_stretch {
        return (false, format!("sdc=87:{signal}"));
    }
    let now = f.current.unwrap_or_default();
    (f.current, f.area) = (Some(Mode { width, height, ..now }), Some((area_w, area_h)));
    f.write(data, gdi);
    (true, format!("sdc=0:{signal}"))
}

/// A made-up display's modes (see the top of this file).
#[derive(Clone, Debug, Default, PartialEq)]
struct FakeModes {
    modes: Vec<Mode>,
    current: Option<Mode>,
    saved: Option<Mode>,
    panel: (i32, i32),
    inches: f64,
    refuse: Vec<Mode>,
    area: Option<(i32, i32)>,
    scales: bool,
    refuse_stretch: bool,
    hide_stretch: bool,
}

/// "2368x1332@240", or "2368x1332" with no rate.
fn mode_of(text: &str) -> Option<Mode> {
    let (size, hz) = text.split_once('@').unwrap_or((text, "0"));
    let (w, h) = size.split_once('x')?;
    Some(Mode {
        width: w.parse().ok()?,
        height: h.parse().ok()?,
        hz: hz.parse().ok()?,
    })
}

fn mode_text(m: Mode) -> String {
    format!("{}x{}@{}", m.width, m.height, m.hz)
}

impl FakeModes {
    fn parse(field: &str) -> FakeModes {
        let mut f = FakeModes::default();
        let (mut panel, mut area) = (None, None);
        let list = |text: &str| text.split(',').filter_map(mode_of).collect::<Vec<Mode>>();
        for word in field.split_whitespace() {
            let (key, value) = word.split_once('=').unwrap_or((word, ""));
            match key {
                "modes" => f.modes = list(value),
                "current" => f.current = mode_of(value),
                "saved" => f.saved = mode_of(value),
                "panel" => panel = mode_of(value),
                "inches" => f.inches = value.parse().unwrap_or(0.0),
                "refuse" => f.refuse = list(value),
                "area" => area = mode_of(value),
                "scales" => f.scales = true,
                "refuse-stretch" => f.refuse_stretch = true,
                "hide-stretch" => f.hide_stretch = true,
                _ => {}
            }
        }
        f.current = f.current.or(f.modes.first().copied());
        f.saved = f.saved.or(f.current);
        if f.modes.is_empty() {
            f.modes.extend(f.current);
        }
        let size = |m: Mode| (m.width, m.height);
        f.panel = panel.or(f.saved).or(f.current).map(size).unwrap_or_default();
        f.area = area.map(size);
        f
    }

    fn line(&self) -> String {
        let list = |modes: &[Mode]| modes.iter().map(|&m| mode_text(m)).collect::<Vec<_>>().join(",");
        let mut words = vec![format!("modes={}", list(&self.modes))];
        words.extend(self.current.map(|m| format!("current={}", mode_text(m))));
        words.extend(self.saved.map(|m| format!("saved={}", mode_text(m))));
        words.push(format!("panel={}x{}", self.panel.0, self.panel.1));
        if self.inches > 0.0 {
            words.push(format!("inches={}", self.inches));
        }
        if !self.refuse.is_empty() {
            words.push(format!("refuse={}", list(&self.refuse)));
        }
        words.extend(self.area.map(|(w, h)| format!("area={w}x{h}")));
        for (set, word) in [
            (self.scales, "scales"),
            (self.refuse_stretch, "refuse-stretch"),
            (self.hide_stretch, "hide-stretch"),
        ] {
            if set {
                words.push(word.to_string());
            }
        }
        words.join(" ")
    }

    /// What ChangeDisplaySettingsEx answers for this mode: done, failed(-1) for one it refuses, bad-mode(-2) for one
    /// the display doesn't offer.
    fn answer(&self, mode: Mode) -> i32 {
        if self.refuse.contains(&mode) {
            -1
        } else if self.modes.contains(&mode) {
            0
        } else {
            -2
        }
    }

    /// Written back, and the app told the display changed, as Windows tells it.
    fn write(&self, data: &Data, gdi: &str) {
        hdr::write_fake_modes(data, gdi, &self.line());
        crate::tray::post(crate::tray::DISPLAY_CHANGED, 0);
    }
}

/// The made-up display's modes, if it stands in for this one.
fn fake(data: &Data, gdi: &str) -> Option<FakeModes> {
    hdr::fake_modes(data, gdi).map(|field| FakeModes::parse(&field))
}

/// Elsewhere than Windows there are only the made-up displays: one without modes has none.
#[cfg(not(windows))]
mod win {
    use super::{Mode, Picture};

    pub fn current(_: &str) -> Option<Mode> {
        None
    }

    pub fn saved(_: &str) -> Option<Mode> {
        None
    }

    pub fn modes(_: &str) -> Vec<Mode> {
        Vec::new()
    }

    pub fn apply(_: &str, _: Mode, _: bool) -> i32 {
        -1
    }

    pub fn restore(_: &str) -> i32 {
        -1
    }

    pub fn stretched(_: &str, _: i32, _: i32) -> bool {
        false
    }

    pub fn read(_: &str) -> Option<Picture> {
        None
    }

    pub fn inches(_: &str) -> f64 {
        0.0
    }

    pub fn aim(_: &str, _: i32, _: i32, _: i32, _: i32, _: i32) -> (bool, String) {
        (false, "no-display-config".to_string())
    }
}

/// The classic display settings API (EnumDisplaySettingsEx, ChangeDisplaySettingsEx) and the display configuration
/// API (QueryDisplayConfig, SetDisplayConfig) to read the path and aim a stretch.
#[cfg(windows)]
mod win {
    use super::{aim_at_native, Mode, Picture};
    use windows::core::PCWSTR;
    use windows::Win32::Devices::Display::{
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, SetDisplayConfig, DISPLAYCONFIG_DESKTOP_IMAGE_INFO,
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE, DISPLAYCONFIG_DEVICE_INFO_HEADER,
        DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_0, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SCALING_IDENTITY,
        DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_PREFERRED_MODE, QDC_ONLY_ACTIVE_PATHS, QDC_VIRTUAL_MODE_AWARE,
        QUERY_DISPLAY_CONFIG_FLAGS, SDC_APPLY, SDC_USE_SUPPLIED_DISPLAY_CONFIG, SDC_VIRTUAL_MODE_AWARE,
    };
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, POINTL, RECTL};
    use windows::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsExW, EnumDisplayDevicesW, EnumDisplaySettingsExW, CDS_FULLSCREEN, CDS_TYPE, CDS_UPDATEREGISTRY, DEVMODEW,
        DISPLAY_DEVICEW, DMDFO_CENTER, DM_DISPLAYFIXEDOUTPUT, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS,
        ENUM_DISPLAY_SETTINGS_FLAGS, ENUM_DISPLAY_SETTINGS_MODE, ENUM_REGISTRY_SETTINGS,
    };
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY};

    /// DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE: a WDDM 2.0 driver or later, which can take a desktop image region.
    const PATH_SUPPORT_VIRTUAL_MODE: u32 = 0x8;
    /// EnumDisplayDevices: the monitor's device interface name, which holds its id in the registry.
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// Text in a fixed array, up to its NUL.
    fn text(units: &[u16]) -> String {
        String::from_utf16_lossy(&units[..units.iter().position(|&c| c == 0).unwrap_or(units.len())])
    }

    fn devmode() -> DEVMODEW {
        DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        }
    }

    fn enumerate(gdi: &str, which: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
        let (name, mut dm) = (wide(gdi), devmode());
        // SAFETY: the name ends in a NUL and the DEVMODEW carries its own size; both outlive the call.
        let ok = unsafe { EnumDisplaySettingsExW(PCWSTR(name.as_ptr()), which, &mut dm, ENUM_DISPLAY_SETTINGS_FLAGS(0)) };
        ok.as_bool().then_some(dm)
    }

    fn mode_of(dm: &DEVMODEW) -> Mode {
        Mode {
            width: dm.dmPelsWidth as i32,
            height: dm.dmPelsHeight as i32,
            hz: dm.dmDisplayFrequency as i32,
        }
    }

    fn one(gdi: &str, which: ENUM_DISPLAY_SETTINGS_MODE) -> Option<Mode> {
        enumerate(gdi, which).filter(|dm| dm.dmPelsWidth != 0).map(|dm| mode_of(&dm))
    }

    pub fn current(gdi: &str) -> Option<Mode> {
        one(gdi, ENUM_CURRENT_SETTINGS)
    }

    pub fn saved(gdi: &str) -> Option<Mode> {
        one(gdi, ENUM_REGISTRY_SETTINGS)
    }

    /// Each one at 32 bits and in landscape, as the C# lists them (any scaling variant once).
    pub fn modes(gdi: &str) -> Vec<Mode> {
        let mut all = Vec::new();
        for i in 0.. {
            let Some(dm) = enumerate(gdi, ENUM_DISPLAY_SETTINGS_MODE(i)) else {
                break;
            };
            // SAFETY: a display's DEVMODEW holds the display variant of this union, as EnumDisplaySettingsEx fills it.
            let orientation = unsafe { dm.Anonymous1.Anonymous2.dmDisplayOrientation.0 };
            if dm.dmBitsPerPel == 32 && orientation == 0 {
                all.push(mode_of(&dm));
            }
        }
        all
    }

    /// CDS_FULLSCREEN with DMDFO_CENTER (temporary, centred), or CDS_UPDATEREGISTRY (saved, as Settings does).
    pub fn apply(gdi: &str, mode: Mode, temporary: bool) -> i32 {
        let mut dm = devmode();
        dm.dmPelsWidth = mode.width as u32;
        dm.dmPelsHeight = mode.height as u32;
        dm.dmDisplayFrequency = mode.hz as u32;
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
        let flags = if temporary {
            dm.Anonymous1.Anonymous2.dmDisplayFixedOutput = DMDFO_CENTER; // a display's DEVMODEW: its display variant
            dm.dmFields |= DM_DISPLAYFIXEDOUTPUT;
            CDS_FULLSCREEN
        } else {
            CDS_UPDATEREGISTRY
        };
        let name = wide(gdi);
        // SAFETY: the name ends in a NUL and the DEVMODEW carries its own size; both outlive the call.
        unsafe { ChangeDisplaySettingsExW(PCWSTR(name.as_ptr()), Some(&dm), None, flags, None) }.0
    }

    pub fn restore(gdi: &str) -> i32 {
        let name = wide(gdi);
        // SAFETY: the name ends in a NUL and outlives the call; no mode means "the one in the registry".
        unsafe { ChangeDisplaySettingsExW(PCWSTR(name.as_ptr()), None, None, CDS_TYPE(0), None) }.0
    }

    /// The active display configuration, and this display's path and its mode entries in it.
    struct Config {
        paths: Vec<DISPLAYCONFIG_PATH_INFO>,
        modes: Vec<DISPLAYCONFIG_MODE_INFO>,
        path: usize,
        source: usize,
        desktop: usize,
        target: usize,
    }

    fn gdi_of(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        // SAFETY: the packet starts with its header, which gives its own size, and lives for the call.
        (unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } == 0).then(|| text(&source.viewGdiDeviceName))
    }

    /// The display configuration: every active path and mode, read whole (tried again if a display came meanwhile).
    fn query(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> Option<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
        for _ in 0..3 {
            let (mut np, mut nm) = (0u32, 0u32);
            // SAFETY: both counts are plain numbers for Windows to fill in.
            if unsafe { GetDisplayConfigBufferSizes(flags, &mut np, &mut nm) } != ERROR_SUCCESS {
                return None;
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm.max(1) as usize];
            // SAFETY: each array is as long as the count passed with it, and both outlive the call.
            let read = unsafe { QueryDisplayConfig(flags, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None) };
            if read == ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            if read != ERROR_SUCCESS {
                return None;
            }
            paths.truncate(np as usize);
            modes.truncate(nm as usize);
            return Some((paths, modes));
        }
        None
    }

    /// None if the display isn't found or its path has no virtual modes (a driver older than WDDM 2.0).
    fn config(gdi: &str) -> Option<Config> {
        let (paths, modes) = query(QDC_ONLY_ACTIVE_PATHS | QDC_VIRTUAL_MODE_AWARE)?;
        let path = paths.iter().position(|p| gdi_of(p).as_deref() == Some(gdi))?;
        let p = &paths[path];
        if p.flags & PATH_SUPPORT_VIRTUAL_MODE == 0 {
            return None;
        }
        // With virtual modes each index field holds two 16-bit halves: source = clone group | source mode, target =
        // desktop image | target mode.
        // SAFETY: both halves of these unions are the same 32 bits; with QDC_VIRTUAL_MODE_AWARE Windows fills the
        // split form.
        let (s, t) = unsafe { (p.sourceInfo.Anonymous.modeInfoIdx, p.targetInfo.Anonymous.modeInfoIdx) };
        let (source, desktop, target) = ((s >> 16) as usize, (t & 0xFFFF) as usize, (t >> 16) as usize);
        if [source, desktop, target].iter().any(|&i| i >= modes.len()) {
            return None;
        }
        Some(Config {
            paths,
            modes,
            path,
            source,
            desktop,
            target,
        })
    }

    /// The signal a target mode entry describes.
    fn signal(mode: &DISPLAYCONFIG_MODE_INFO) -> (i32, i32) {
        // SAFETY: the entry was found as this path's target mode, which holds the target variant.
        let size = unsafe { mode.Anonymous.targetMode.targetVideoSignalInfo.activeSize };
        (size.cx as i32, size.cy as i32)
    }

    pub fn stretched(gdi: &str, area_w: i32, area_h: i32) -> bool {
        let Some(c) = config(gdi) else { return false };
        let (tw, th) = signal(&c.modes[c.target]);
        let (x, y) = ((tw - area_w) / 2, (th - area_h) / 2);
        // SAFETY: the entry was found as this path's desktop image, which holds that variant.
        let d = unsafe { c.modes[c.desktop].Anonymous.desktopImageInfo };
        let region = d.DesktopImageRegion;
        d.PathSourceSize.x == tw
            && d.PathSourceSize.y == th
            && (region.left, region.top, region.right, region.bottom) == (x, y, x + area_w, y + area_h)
    }

    /// The monitor's preferred mode, its native one: the packet, with its size and rate. None if Windows gives none.
    fn preferred(c: &Config) -> Option<(DISPLAYCONFIG_TARGET_PREFERRED_MODE, (i32, i32), i32)> {
        let target = &c.paths[c.path].targetInfo;
        let mut pref = DISPLAYCONFIG_TARGET_PREFERRED_MODE {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE,
                size: size_of::<DISPLAYCONFIG_TARGET_PREFERRED_MODE>() as u32,
                adapterId: target.adapterId,
                id: target.id,
            },
            ..Default::default()
        };
        // SAFETY: the packet starts with its header, which gives its own size, and lives for the call.
        if unsafe { DisplayConfigGetDeviceInfo(&mut pref.header) } != 0 {
            return None;
        }
        let v = pref.targetMode.targetVideoSignalInfo.vSyncFreq;
        let hz = if v.Denominator == 0 {
            0
        } else {
            (f64::from(v.Numerator) / f64::from(v.Denominator)).round() as i32
        };
        let size = (pref.width as i32, pref.height as i32);
        (size.0 > 0 && size.1 > 0).then_some((pref, size, hz))
    }

    pub fn aim(gdi: &str, width: i32, height: i32, hz: i32, area_w: i32, area_h: i32) -> (bool, String) {
        let Some(mut c) = config(gdi) else {
            return (false, "no-display-config".to_string());
        };
        let (mut tw, mut th) = signal(&c.modes[c.target]);
        let mut signal = format!("signal={tw}x{th}");
        if let Some((pref, (nw, nh), nhz)) = preferred(&c).filter(|(_, size, _)| *size != (tw, th)) {
            if aim_at_native((tw, th), (nw, nh), nhz, hz) {
                // The preferred mode's video signal becomes the path's target mode.
                let info = pref.targetMode.targetVideoSignalInfo;
                c.modes[c.target].Anonymous = DISPLAYCONFIG_MODE_INFO_0 {
                    targetMode: pref.targetMode,
                };
                let path = &mut c.paths[c.path].targetInfo;
                path.refreshRate = info.vSyncFreq;
                path.scanLineOrdering = info.scanLineOrdering;
                signal = format!("signal={nw}x{nh}(native@{nhz},was={tw}x{th})");
                (tw, th) = (nw, nh);
            } else {
                signal += &format!("(not-native:{nw}x{nh}@{nhz},kept)");
            }
        }
        // Only ever enlarging: see the top of resolution.rs.
        if width > area_w || height > area_h || area_w > tw || area_h > th {
            return (false, format!("does-not-fit:{signal}"));
        }
        let (x, y) = ((tw - area_w) / 2, (th - area_h) / 2);
        // SAFETY: the entry was found as this path's source mode, which holds the source variant.
        let mut source = unsafe { c.modes[c.source].Anonymous.sourceMode };
        (source.width, source.height) = (width as u32, height as u32);
        c.modes[c.source].Anonymous = DISPLAYCONFIG_MODE_INFO_0 { sourceMode: source };
        // The path source size (the signal), the desktop image region (the area on it), the clip (the whole desktop).
        c.modes[c.desktop].Anonymous = DISPLAYCONFIG_MODE_INFO_0 {
            desktopImageInfo: DISPLAYCONFIG_DESKTOP_IMAGE_INFO {
                PathSourceSize: POINTL { x: tw, y: th },
                DesktopImageRegion: RECTL {
                    left: x,
                    top: y,
                    right: x + area_w,
                    bottom: y + area_h,
                },
                DesktopImageClip: RECTL {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                },
            },
        };
        // Identity: the path's surface is the signal itself, the region does the rest.
        c.paths[c.path].targetInfo.scaling = DISPLAYCONFIG_SCALING_IDENTITY;
        let flags = SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VIRTUAL_MODE_AWARE;
        // SAFETY: the arrays are the ones QueryDisplayConfig filled, changed only in this path's entries.
        let r = unsafe { SetDisplayConfig(Some(&c.paths), Some(&c.modes), flags) };
        (r == 0, format!("sdc={r}:{signal}"))
    }

    pub fn read(gdi: &str) -> Option<Picture> {
        let (paths, modes) = query(QDC_ONLY_ACTIVE_PATHS)?;
        let p = paths.iter().find(|p| gdi_of(p).as_deref() == Some(gdi))?;
        // SAFETY: without virtual modes the index fields are plain indexes, as Windows fills them.
        let (s, t) = unsafe {
            (
                p.sourceInfo.Anonymous.modeInfoIdx as usize,
                p.targetInfo.Anonymous.modeInfoIdx as usize,
            )
        };
        if s >= modes.len() || t >= modes.len() {
            return None;
        }
        // SAFETY: the entry is this path's source mode, which holds the source variant.
        let source = unsafe { modes[s].Anonymous.sourceMode };
        Some(Picture {
            source: (source.width as i32, source.height as i32),
            target: signal(&modes[t]),
            scaling: p.targetInfo.scaling.0,
        })
    }

    /// From the monitor's EDID in the registry: the detailed timing's image size in mm, else the basic size in cm.
    pub fn inches(gdi: &str) -> f64 {
        let mut mon = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let name = wide(gdi);
        // SAFETY: the name ends in a NUL and the struct carries its own size; both outlive the call.
        if !unsafe { EnumDisplayDevicesW(PCWSTR(name.as_ptr()), 0, &mut mon, EDD_GET_DEVICE_INTERFACE_NAME) }.as_bool() {
            return 0.0;
        }
        // \\?\DISPLAY#DELA252#5&312b7513&0&UID4355#{guid} → Enum\DISPLAY\DELA252\5&312b7513&0&UID4355
        let id = text(&mon.DeviceID);
        let parts: Vec<&str> = id.split('#').collect();
        if parts.len() < 3 {
            return 0.0;
        }
        let key = wide(&format!(
            r"SYSTEM\CurrentControlSet\Enum\DISPLAY\{}\{}\Device Parameters",
            parts[1], parts[2]
        ));
        let mut edid = [0u8; 1024];
        let mut size = edid.len() as u32;
        // SAFETY: the names end in a NUL; the buffer is as long as the size passed with it and outlives the call.
        let read = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(key.as_ptr()),
                windows::core::w!("EDID"),
                RRF_RT_REG_BINARY,
                None,
                Some(edid.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if read != ERROR_SUCCESS || size < 128 {
            return 0.0;
        }
        let (mut w_cm, mut h_cm) = (f64::from(edid[21]), f64::from(edid[22]));
        if edid[54] != 0 || edid[55] != 0 {
            // The first descriptor is a detailed timing: the image size in mm.
            let w_mm = i32::from(edid[66]) | ((i32::from(edid[68]) & 0xF0) << 4);
            let h_mm = i32::from(edid[67]) | ((i32::from(edid[68]) & 0x0F) << 8);
            if w_mm > 0 && h_mm > 0 {
                (w_cm, h_cm) = (f64::from(w_mm) / 10.0, f64::from(h_mm) / 10.0);
            }
        }
        if w_cm <= 0.0 || h_cm <= 0.0 {
            return 0.0;
        }
        (w_cm * w_cm + h_cm * h_cm).sqrt() / 2.54
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::engine::Notices;
    use crate::hdr::tests::{damaged, display_id};
    use crate::prop::{self, Gen, DIGITS, LOWER, WORD};
    use crate::testkit::TempDir;

    const PATH_A: &str = r"\\?\DISPLAY#DEL41B8#5&2b9f1c3&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
    const PATH_B: &str = r"\\?\DISPLAY#GSM5B7F#5&2b9f1c3&0&UID4353#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
    /// NVIDIA's Full screen scaling: what the setting was before No scaling.
    const FULL_SCREEN: i32 = 2;
    const HOWS: [How; 9] = [
        How::DisplayChange,
        How::Resume,
        How::Session,
        How::Scan,
        How::OwnSwitch,
        How::HdrVerify,
        How::GameStart,
        How::Retry,
        How::StretchVerify,
    ];

    fn m(width: i32, height: i32, hz: i32) -> Mode {
        Mode { width, height, hz }
    }

    const NATIVE: Mode = Mode {
        width: 2560,
        height: 1440,
        hz: 240,
    };
    const COMP: Mode = Mode {
        width: 2368,
        height: 1332,
        hz: 240,
    };
    const OWN43: Mode = Mode {
        width: 1776,
        height: 1332,
        hz: 240,
    };
    const AREA_SIZE: Mode = Mode {
        width: 2368,
        height: 1332,
        hz: 0,
    };
    const STRETCH_SIZE: Mode = Mode {
        width: 1776,
        height: 1332,
        hz: 0,
    };

    fn mt(m: Option<Mode>) -> String {
        m.map_or("none".to_string(), mode_text)
    }

    fn pic(w: i32, h: i32, scaling: i32) -> Picture {
        Picture {
            source: (w, h),
            target: (2560, 1440),
            scaling,
        }
    }

    fn int(g: &mut Gen, lo: i32, hi: i32) -> i32 {
        g.int(i64::from(lo), i64::from(hi)) as i32
    }

    // ---- fallbacks (FallbackTests.cs) ----

    #[test]
    fn fallback_rate_exact_then_near() {
        assert_eq!(240, rate(240, true, 240, &[60, 144, 240]), "the wanted rate exists");
        assert_eq!(239, rate(240, true, 240, &[60, 239]), "one Hz below: the same rate, rounded down");
        assert_eq!(240, rate(239, false, 239, &[60, 240]), "one Hz above");
        assert_eq!(144, rate(143, true, 240, &[144]), "143 / 144");
        assert_eq!(240, rate(240, false, 240, &[239, 240, 241]), "exact wins over its neighbours");
        assert_eq!(241, rate(240, true, 240, &[239, 241]), "both neighbours: the upper one");
        assert_eq!(0, rate(240, true, 240, &[238, 242]), "two Hz off is another rate");
    }

    #[test]
    fn fallback_rate_lower_only_without_explicit_hz() {
        assert_eq!(
            144,
            rate(240, false, 240, &[60, 120, 144]),
            "no @Hz: the highest rate up to the desktop's"
        );
        assert_eq!(0, rate(240, true, 240, &[60, 120, 144]), "@240 in the profile: no other rate");
        assert_eq!(60, rate(144, false, 144, &[60, 165, 240]), "never above the desktop's rate");
        assert_eq!(0, rate(60, false, 60, &[144, 240]), "only higher rates: none");
        assert_eq!(0, rate(240, false, 240, &[]), "the size doesn't exist at all (or no rates known)");
        assert_eq!(0, rate(0, false, 0, &[60]), "no rate wanted and none on the desktop");
    }

    #[test]
    fn fallback_plan_plain_area() {
        let cs2 = "Counter-Strike 2";
        let p = choose(AREA_SIZE, None, 240, false, 240, (&[60, 240], &[]), cs2);
        assert_eq!(Kind::AsWanted, p.kind, "the area exists at the rate");
        assert_eq!("2368x1332@240", mt(p.mode), "the area at the rate");
        assert!(
            p.area.is_none() && p.message.is_none() && p.reason.is_none(),
            "shown 1:1, nothing to say"
        );

        let p = choose(AREA_SIZE, None, 240, true, 240, (&[60, 239], &[]), cs2);
        assert_eq!(Kind::NearRate, p.kind, "239 for 240");
        assert_eq!("2368x1332@239", mt(p.mode), "switched at 239");
        assert_eq!(None, p.message, "one Hz off is logged, not notified");
        assert!(
            p.why.contains("239") && p.why.contains("240"),
            "the log names both rates: {}",
            p.why
        );

        let p = choose(AREA_SIZE, None, 240, false, 240, (&[60, 144], &[]), cs2);
        assert_eq!(Kind::OtherRate, p.kind, "no @Hz and only lower rates");
        assert_eq!("2368x1332@144", mt(p.mode), "the highest up to the desktop's");
        assert_eq!(Some("rate"), p.reason, "its notice key");
        assert_eq!(
            Some("2368 × 1332 doesn't exist at 240 Hz: playing at 144 Hz."),
            p.message.as_deref(),
            "the user is told the rate"
        );

        let p = choose(AREA_SIZE, None, 240, true, 240, (&[60, 144], &[]), cs2);
        assert_eq!(Kind::Nothing, p.kind, "@240 in the profile and no 240");
        assert!(p.mode.is_none(), "nothing to switch to");
        assert_eq!(Some("missing"), p.reason, "its notice key");
        assert_eq!(
            Some("No 2368 × 1332 at 240 Hz for Counter-Strike 2. Create it as a custom resolution in NVIDIA Control Panel."),
            p.message.as_deref(),
            "what to create"
        );
        assert!(p.why.contains("60,144"), "the log says where it does exist: {}", p.why);

        let p = choose(AREA_SIZE, None, 60, false, 60, (&[144, 240], &[]), cs2);
        assert_eq!(Kind::Nothing, p.kind, "only above the desktop's rate: nothing");
    }

    #[test]
    fn fallback_plan_stretch() {
        let p = choose(AREA_SIZE, Some(STRETCH_SIZE), 240, false, 240, (&[240], &[240]), "VALORANT");
        assert_eq!(Kind::AsWanted, p.kind, "both exist");
        assert_eq!("1776x1332@240", mt(p.mode), "the desktop goes to the stretched resolution");
        assert_eq!("2368x1332@240", mt(p.area), "stretched over the area");
        assert_eq!(None, p.message, "nothing to say");

        let p = choose(AREA_SIZE, Some(STRETCH_SIZE), 240, false, 240, (&[], &[240]), "VALORANT");
        assert_eq!(
            Kind::AsWanted,
            p.kind,
            "the stretch only needs its own size to exist: the area is a rectangle on the panel"
        );

        let p = choose(AREA_SIZE, Some(STRETCH_SIZE), 240, true, 240, (&[240], &[239]), "VALORANT");
        assert_eq!(Kind::NearRate, p.kind, "the stretch at 239 for 240");
        assert_eq!("1776x1332@239", mt(p.mode), "at 239");
        assert_eq!("2368x1332@239", mt(p.area), "the area carries the same rate");
        assert_eq!(None, p.message, "not notified");
    }

    #[test]
    fn fallback_plan_stretch_missing() {
        let v = "VALORANT";
        let p = choose(AREA_SIZE, Some(STRETCH_SIZE), 240, false, 240, (&[60, 240], &[60]), v);
        assert_eq!(Kind::NoStretch, p.kind, "no stretch at the rate, but the area: the plain area");
        assert_eq!(
            "2368x1332@240",
            mt(p.mode),
            "the area at the wanted rate, before the stretch at a lower one"
        );
        assert!(p.area.is_none(), "shown 1:1");
        assert_eq!(Some("no-stretch"), p.reason, "its notice key");
        assert_eq!(
            Some("1776 × 1332 at 240 Hz doesn't exist yet: playing at 2368 × 1332 without the stretch."),
            p.message.as_deref(),
            "the user is told which size is missing"
        );

        let p = choose(AREA_SIZE, Some(STRETCH_SIZE), 240, true, 240, (&[239], &[]), v);
        assert_eq!(Kind::NoStretch, p.kind, "the area one Hz off still beats nothing");
        assert_eq!("2368x1332@239", mt(p.mode), "at 239");

        let p = choose(AREA_SIZE, Some(STRETCH_SIZE), 240, false, 240, (&[60, 120], &[60, 144]), v);
        assert_eq!(Kind::OtherRate, p.kind, "neither at 240, no @Hz: the one with the higher rate");
        assert_eq!("1776x1332@144", mt(p.mode), "the stretch at 144");
        assert_eq!("2368x1332@144", mt(p.area), "still stretched");
        assert_eq!(
            Some("1776 × 1332 doesn't exist at 240 Hz: playing at 144 Hz."),
            p.message.as_deref(),
            "told the rate"
        );

        let p = choose(AREA_SIZE, Some(STRETCH_SIZE), 240, false, 240, (&[60, 144], &[60, 144]), v);
        assert!(
            p.area.is_some() && p.mode.unwrap().hz == 144,
            "the same lower rate: the stretch is kept"
        );

        let p = choose(AREA_SIZE, Some(STRETCH_SIZE), 240, false, 240, (&[60, 144], &[60]), v);
        assert_eq!(Kind::NoStretch, p.kind, "the area has the higher rate: the plain area");
        assert_eq!("2368x1332@144", mt(p.mode), "at 144");
        assert_eq!(
            Some("Neither 1776 × 1332 nor 2368 × 1332 exists at 240 Hz: playing at 2368 × 1332 at 144 Hz without the stretch."),
            p.message.as_deref(),
            "told both"
        );

        let p = choose(AREA_SIZE, Some(STRETCH_SIZE), 240, true, 240, (&[60, 144], &[60, 144]), v);
        assert_eq!(Kind::Nothing, p.kind, "@240 in the profile: no lower rate, nothing");
        assert_eq!(
            Some("No 1776 × 1332 or 2368 × 1332 at 240 Hz for VALORANT. Create it as a custom resolution in NVIDIA Control Panel."),
            p.message.as_deref(),
            "what to create"
        );
        assert_eq!(Some("missing"), p.reason, "its notice key");

        let p = choose(AREA_SIZE, Some(STRETCH_SIZE), 240, false, 240, (&[], &[]), v);
        assert_eq!(Kind::Nothing, p.kind, "neither exists at all");
        assert!(p.mode.is_none() && p.area.is_none(), "nothing to switch to");
    }

    #[test]
    fn scaling_read_back() {
        assert_eq!(Take::Taken, took(true, nvidia::NO_SCALING), "set, and it reads No scaling");
        assert_eq!(Take::Taken, took(true, 7), "the other setting that centres counts");
        assert_eq!(
            Take::NotStuck,
            took(true, FULL_SCREEN),
            "the driver said yes, but it still reads Full screen"
        );
        assert_eq!(
            Take::Unverified,
            took(true, -1),
            "the driver said yes and it can't be read back: taken for set"
        );
        assert_eq!(Take::Refused, took(false, FULL_SCREEN), "refused");
        assert_eq!(Take::Refused, took(false, -1), "refused and unreadable");
        assert_eq!(
            Take::Taken,
            took(false, nvidia::NO_SCALING),
            "what it reads decides: it is there, so it is to put back"
        );
        assert!(
            changed(Take::Taken) && changed(Take::Unverified),
            "these have a setting to put back"
        );
        for t in [
            Take::NotStuck,
            Take::Refused,
            Take::NotAtSaved,
            Take::AlreadyCentres,
            Take::Unreadable,
        ] {
            assert!(!changed(t), "{t:?} doesn't");
        }
    }

    #[test]
    fn scaling_hint_only_when_it_matters() {
        assert_eq!(None, scaling_hint(Take::Taken), "taken: nothing to say");
        assert_eq!(None, scaling_hint(Take::Unverified), "taken, unverified: nothing to say");
        assert_eq!(None, scaling_hint(Take::AlreadyCentres), "it already centres");
        assert_eq!(
            None,
            scaling_hint(Take::Unreadable),
            "no NVIDIA driver: nothing to say on AMD or Intel"
        );
        for t in [Take::NotStuck, Take::Refused, Take::NotAtSaved] {
            assert!(
                scaling_hint(t)
                    .unwrap()
                    .starts_with("NVIDIA's scaling couldn't be set to No scaling: a game in exclusive fullscreen may fill the screen"),
                "{t:?}: said"
            );
        }
        assert!(
            scaling_hint(Take::NotAtSaved).unwrap().contains("tried again"),
            "not at the saved mode: it is tried again"
        );
    }

    #[test]
    fn restore_scaling_decision() {
        let no = nvidia::NO_SCALING;
        assert_eq!(Restore::Nothing, restore_scaling(no, -1, true), "this app didn't change it");
        assert_eq!(
            Restore::PutBack,
            restore_scaling(no, FULL_SCREEN, true),
            "still our No scaling, at the saved mode: put back"
        );
        assert_eq!(
            Restore::Defer,
            restore_scaling(no, FULL_SCREEN, false),
            "still ours, not at the saved mode: later"
        );
        assert_eq!(
            Restore::Unreadable,
            restore_scaling(-1, FULL_SCREEN, true),
            "unreadable is not changed: kept for later"
        );
        assert_eq!(
            Restore::Unreadable,
            restore_scaling(-1, FULL_SCREEN, false),
            "unreadable, wherever the desktop is"
        );
        assert_eq!(
            Restore::UserChanged,
            restore_scaling(1, FULL_SCREEN, true),
            "it reads as another setting: the user changed it"
        );
        assert_eq!(
            Restore::UserChanged,
            restore_scaling(FULL_SCREEN, FULL_SCREEN, false),
            "already what it was: nothing of ours left"
        );
        assert_eq!(
            Restore::UserChanged,
            restore_scaling(7, FULL_SCREEN, true),
            "another centring setting isn't the one this app set"
        );
        assert_eq!(
            Restore::Nothing,
            restore_scaling(-1, -1, false),
            "nothing to put back, unreadable or not"
        );
    }

    #[test]
    fn stretch_aims_at_the_native_mode() {
        assert!(
            !aim_at_native((2560, 1440), (2560, 1440), 240, 240),
            "the signal is native: nothing to change"
        );
        assert!(
            !aim_at_native((2560, 1440), (2560, 1440), 60, 240),
            "native size, whatever rate the preferred mode has"
        );
        assert!(
            aim_at_native((1920, 1080), (2560, 1440), 240, 240),
            "the monitor is scaling 1920 × 1080: the area is centred on the native mode"
        );
        assert!(aim_at_native((1776, 1332), (2560, 1440), 240, 239), "one Hz off is the same rate");
        assert!(
            !aim_at_native((1920, 1080), (2560, 1440), 60, 240),
            "the preferred mode is at another rate: its timing can't be used, the signal is kept"
        );
        assert!(
            !aim_at_native((1920, 1080), (0, 0), 0, 240),
            "Windows gives no preferred mode: the signal is kept"
        );
    }

    #[test]
    fn stretch_failed_says_what_is_played() {
        assert_eq!(
            "1776 × 1332 couldn't be stretched over 2368 × 1332 (the graphics driver didn't take it): playing at 2368 × 1332 without the stretch.",
            stretch_failed_text(m(1776, 1332, 240), m(2368, 1332, 240)),
            "names both sizes"
        );
    }

    // ---- keeping the competitive mode (KeepModeTests.cs) ----

    /// A 1:1 competitive mode held for a running game, the desktop still in it and centred.
    fn held() -> Seen {
        Seen {
            want: Some(COMP),
            back: Some(NATIVE),
            current: Some(m(2368, 1332, 240)),
            saved: Some(m(2560, 1440, 240)),
            picture: Some(pic(2368, 1332, 2)),
            was_centred: true,
            game_running: true,
            how: How::DisplayChange,
            ..Seen::default()
        }
    }

    /// A stretched mode held for a running game, the desktop still stretched over its area.
    fn held_stretched() -> Seen {
        Seen {
            want: Some(OWN43),
            area: Some(COMP),
            current: Some(m(1776, 1332, 240)),
            picture: Some(pic(1776, 1332, 1)),
            stretched: true,
            was_centred: false,
            ..held()
        }
    }

    #[test]
    fn keep_mode_nothing_to_judge() {
        assert_eq!(Verdict::None, decide(&Seen::default()), "nothing seen");
        let s = Seen { want: None, ..held() };
        assert_eq!(Verdict::None, decide(&s), "no mode of ours");
        let s = Seen {
            current: Some(NATIVE),
            paused: true,
            ..held()
        };
        assert_eq!(Verdict::None, decide(&s), "paused: nothing is set again");
        let s = Seen {
            current: Some(NATIVE),
            game_running: false,
            ..held()
        };
        assert_eq!(
            Verdict::None,
            decide(&s),
            "no game with a resolution runs: the grace period decides, not this"
        );
    }

    #[test]
    fn keep_mode_still_ours() {
        assert_eq!(Verdict::Keep, decide(&held()), "in our mode, centred");
        assert_eq!(Verdict::Keep, decide(&held_stretched()), "in our mode, stretched over its area");
        let s = Seen { picture: None, ..held() };
        assert_eq!(
            Verdict::Keep,
            decide(&s),
            "the display path can't be read: the mode alone says it is ours"
        );
        let s = Seen {
            picture: Some(pic(2368, 1332, 3)),
            was_centred: false,
            ..held()
        };
        assert_eq!(
            Verdict::Keep,
            decide(&s),
            "a driver that never centred it: not a reset, nothing to fight"
        );
        let s = Seen {
            saved: Some(m(2368, 1332, 240)),
            ..held()
        };
        assert_eq!(
            Verdict::Keep,
            decide(&s),
            "our temporary mode got saved (Control Panel mid-game): still ours, undone at the game's exit"
        );
        let s = Seen {
            retries: 3,
            gave_up: true,
            ..held()
        };
        assert_eq!(Verdict::Keep, decide(&s), "back in our mode after giving up");
        for how in HOWS {
            let s = Seen { how, ..held() };
            assert_eq!(Verdict::Keep, decide(&s), "in our mode, whatever made us look: {how:?}");
        }
    }

    #[test]
    fn keep_mode_reapplies_after_a_reset() {
        for how in HOWS {
            let s = Seen {
                current: Some(m(2560, 1440, 240)),
                picture: Some(pic(2560, 1440, 1)),
                how,
                ..held()
            };
            assert_eq!(
                Verdict::Reapply,
                decide(&s),
                "back at the saved mode under a running game – Windows reset it: {how:?}"
            );
        }
        let t = Seen {
            current: Some(m(2560, 1440, 240)),
            stretched: false,
            ..held_stretched()
        };
        assert_eq!(Verdict::Reapply, decide(&t), "a stretched mode reset to the saved mode");
        let t = Seen {
            stretched: false,
            ..held_stretched()
        };
        assert_eq!(
            Verdict::Reapply,
            decide(&t),
            "the size is ours but it is no longer stretched over its area"
        );
        let t = Seen {
            picture: Some(pic(2368, 1332, 3)),
            ..held()
        };
        assert_eq!(
            Verdict::Reapply,
            decide(&t),
            "the size is ours but it is no longer centred, and it was"
        );
        let t = Seen {
            current: Some(m(2560, 1440, 240)),
            retries: 2,
            ..held()
        };
        assert_eq!(
            Verdict::Reapply,
            decide(&t),
            "the third time in a minute is still within the budget"
        );
        let t = Seen {
            current: Some(m(2560, 1440, 240)),
            back: None,
            ..held()
        };
        assert_eq!(
            Verdict::Reapply,
            decide(&t),
            "no record of the saved mode at the start: at the saved mode is a reset all the same"
        );
    }

    #[test]
    fn keep_mode_leaves_the_games_own_mode() {
        let third = Some(m(1280, 960, 240));
        let s = Seen { current: third, ..held() };
        assert_eq!(
            Verdict::GameOwnMode,
            decide(&s),
            "a third mode, neither ours nor the saved one: the game's own"
        );
        let s = Seen {
            current: Some(m(2368, 1332, 144)),
            ..held()
        };
        assert_eq!(
            Verdict::GameOwnMode,
            decide(&s),
            "our size at another rate is the game's own mode too"
        );
        let s = Seen {
            current: Some(m(1920, 1080, 240)),
            stretched: false,
            ..held_stretched()
        };
        assert_eq!(
            Verdict::GameOwnMode,
            decide(&s),
            "a stretched profile, and the game set its own mode"
        );
        let s = Seen {
            current: third,
            retries: 3,
            gave_up: true,
            ..held()
        };
        assert_eq!(Verdict::GameOwnMode, decide(&s), "never fought, so the budget doesn't come into it");
        for how in HOWS {
            let s = Seen {
                current: third,
                how,
                ..held()
            };
            assert_eq!(
                Verdict::GameOwnMode,
                decide(&s),
                "the game's own mode is left alone, whatever made us look: {how:?}"
            );
        }
        let s = Seen {
            current: third,
            saved: None,
            ..held()
        };
        assert_eq!(
            Verdict::GameOwnMode,
            decide(&s),
            "no saved mode readable: not known to be a reset, so no fight"
        );
    }

    #[test]
    fn keep_mode_lets_go_when_settings_change() {
        let fhd = Some(m(1920, 1080, 240));
        let s = Seen {
            current: fhd,
            saved: fhd,
            ..held()
        };
        assert_eq!(
            Verdict::UserChanged,
            decide(&s),
            "the saved mode itself is another one now: changed in display settings"
        );
        let s = Seen {
            current: Some(m(2560, 1440, 144)),
            saved: Some(m(2560, 1440, 144)),
            ..held()
        };
        assert_eq!(
            Verdict::UserChanged,
            decide(&s),
            "only the refresh rate was changed: still on purpose"
        );
        let s = Seen {
            current: Some(m(1280, 960, 240)),
            saved: fhd,
            ..held()
        };
        assert_eq!(Verdict::UserChanged, decide(&s), "changed settings come before a game's own mode");
        let s = Seen {
            current: fhd,
            saved: fhd,
            how: How::OwnSwitch,
            ..held()
        };
        assert_eq!(Verdict::UserChanged, decide(&s), "even right after our own HDR switch");
        let s = Seen {
            current: fhd,
            saved: fhd,
            retries: 0,
            how: How::Scan,
            since_change_ms: 5000,
            ..held()
        };
        assert_eq!(Verdict::UserChanged, decide(&s), "found by the scan as well");
        let s = Seen {
            current: Some(m(2560, 1440, 240)),
            saved: Some(m(2368, 1332, 240)),
            ..held()
        };
        assert_eq!(
            Verdict::GameOwnMode,
            decide(&s),
            "our own mode saved is no change on purpose; the desktop elsewhere is left alone"
        );
    }

    #[test]
    fn keep_mode_budget() {
        let mut s = Seen {
            current: Some(m(2560, 1440, 240)),
            retries: BUDGET,
            ..held()
        };
        assert_eq!(3, BUDGET, "three re-applies a minute");
        assert_eq!(Verdict::GiveUp, decide(&s), "reset a fourth time within a minute: given up");
        s.retries = 7;
        assert_eq!(Verdict::GiveUp, decide(&s), "and beyond");
        let s = Seen {
            stretched: false,
            retries: 3,
            ..held_stretched()
        };
        assert_eq!(Verdict::GiveUp, decide(&s), "a stretch lost over and over is given up too");
        let s = Seen {
            current: Some(m(2560, 1440, 240)),
            retries: 3,
            how: How::OwnSwitch,
            ..held()
        };
        assert_eq!(
            Verdict::Reapply,
            decide(&s),
            "our own HDR switch always resets the mode: set again regardless"
        );

        // Given up: only something new brings it back, not the scan asking every second once the minute is over.
        let mut s = Seen {
            current: Some(m(2560, 1440, 240)),
            retries: 0,
            gave_up: true,
            how: How::Scan,
            since_change_ms: 90000,
            ..held()
        };
        assert_eq!(Verdict::GiveUp, decide(&s), "given up, and only the scan asks");
        s.how = How::Retry;
        assert_eq!(Verdict::GiveUp, decide(&s), "nor a retry");
        for how in [How::DisplayChange, How::Resume, How::Session, How::GameStart, How::HdrVerify] {
            s.how = how;
            assert_eq!(
                Verdict::Reapply,
                decide(&s),
                "given up, the minute is over and something new happened: {how:?}"
            );
            s.retries = 3;
            assert_eq!(Verdict::GiveUp, decide(&s), "but never past the budget: {how:?}");
            s.retries = 0;
        }

        // The budget's window.
        let mut at = vec![1000, 30000, 59000];
        assert_eq!(3, recent(&mut at, 60000), "three in the last minute");
        assert_eq!(2, recent(&mut at, 61000), "the oldest is over a minute ago");
        assert_eq!(0, recent(&mut at, 200000), "all long ago");
        assert!(at.is_empty(), "and forgotten");
        let mut at = vec![5000];
        assert_eq!(
            0,
            recent(&mut at, 4000),
            "a time from the future (the clock started again) doesn't count"
        );
    }

    #[test]
    fn keep_mode_waits_out_a_burst() {
        let mut s = Seen {
            current: Some(m(2560, 1440, 240)),
            how: How::Scan,
            since_change_ms: 0,
            ..held()
        };
        assert_eq!(
            Verdict::Wait,
            decide(&s),
            "the display changed this instant: the scan leaves it to the display-change check"
        );
        s.since_change_ms = QUIET_MS - 1;
        assert_eq!(Verdict::Wait, decide(&s), "still within the quiet time");
        s.since_change_ms = QUIET_MS;
        assert_eq!(Verdict::Reapply, decide(&s), "quiet for long enough");
        s.since_change_ms = -1;
        assert_eq!(
            Verdict::Reapply,
            decide(&s),
            "no display change was ever reported (a reset without a word from Windows)"
        );
        let s = Seen {
            current: Some(m(2560, 1440, 240)),
            how: How::DisplayChange,
            since_change_ms: 10,
            ..held()
        };
        assert_eq!(Verdict::Reapply, decide(&s), "the display-change check has done its own waiting");
        let s = Seen {
            how: How::Scan,
            since_change_ms: 10,
            current: Some(m(1280, 960, 240)),
            ..held()
        };
        assert_eq!(Verdict::Wait, decide(&s), "mid-burst nothing is called the game's own mode either");
        let mut s = Seen { current: None, ..held() };
        assert_eq!(
            Verdict::Wait,
            decide(&s),
            "Windows gives no mode (the monitor is off): asked again later"
        );
        s.retries = 3;
        assert_eq!(Verdict::Wait, decide(&s), "nothing to give up on while the display is off");
    }

    /// Every verdict has words for the log, and none of them panics on what `decide` can be given.
    #[test]
    fn keep_mode_log_text() {
        let text = |s: &Seen| verdict_text(decide(s), s);
        assert_eq!("none (no mode of ours)", text(&Seen::default()), "nothing seen");
        let mut s = Seen {
            current: Some(m(2560, 1440, 240)),
            ..held()
        };
        assert_eq!("reapply (Windows or the driver reset it to the saved mode)", text(&s), "a reset");
        s.how = How::OwnSwitch;
        assert_eq!("reapply (our own HDR switch reset the mode)", text(&s), "our own HDR switch");
        let s = Seen {
            current: Some(m(2560, 1440, 240)),
            retries: 3,
            ..held()
        };
        assert_eq!(
            "give-up (re-applied 3 times in the last 60 s: not re-applied)",
            text(&s),
            "the budget"
        );
        let s = Seen {
            stretched: false,
            ..held_stretched()
        };
        assert_eq!(
            "reapply (our mode is set but no longer stretched over its area)",
            text(&s),
            "a lost stretch"
        );
        let s = Seen { current: None, ..held() };
        assert!(text(&s).starts_with("wait ("), "the display off");
        assert!(text(&held()).starts_with("keep ("), "still ours");
        let mut s = Seen {
            current: Some(m(1280, 960, 240)),
            ..held()
        };
        assert!(text(&s).starts_with("game-own-mode ("), "the game's own mode");
        s.saved = Some(m(1920, 1080, 240));
        assert!(text(&s).starts_with("user-changed ("), "display settings changed");
    }

    /// After a crash: never go "back" to our own temporary mode because it happened to be saved.
    #[test]
    fn recovered_back_mode() {
        let p = Some(pic(2368, 1332, 2));
        let back = |saved, recorded, picture| recovered_back(COMP, saved, recorded, picture);
        assert_eq!(Some(NATIVE), back(Some(NATIVE), None, p).0, "normally the saved mode");
        assert_eq!(
            Some(NATIVE),
            back(Some(NATIVE), Some(m(1920, 1080, 60)), p).0,
            "the saved mode wins over an older record: the user may have changed it since"
        );
        let (mode, why) = back(Some(COMP), Some(NATIVE), p);
        assert_eq!(
            Some(NATIVE),
            mode,
            "our own mode is what is saved: the mode the state file recorded"
        );
        assert!(why.contains("resolution.state"), "and the log says where it came from");
        assert_eq!(
            Some(NATIVE),
            back(Some(COMP), None, p).0,
            "nothing recorded (an older file): the size of the signal to the panel, at our rate"
        );
        assert_eq!(
            Some(NATIVE),
            back(Some(COMP), Some(COMP), p).0,
            "a record that is our own mode is no better than none"
        );
        assert_eq!(
            Some(COMP),
            back(Some(COMP), None, None).0,
            "nothing else known: the saved mode as it is"
        );
        let own_signal = Picture {
            source: (2368, 1332),
            target: (2368, 1332),
            scaling: 1,
        };
        assert_eq!(
            Some(COMP),
            back(Some(COMP), None, Some(own_signal)).0,
            "the panel really gets our size as its signal: no native mode to be had from it"
        );
        assert_eq!(None, back(None, None, None).0, "no saved mode at all");
    }

    /// resolution.state carries the mode to go back to; files without it, and older versions reading it, still work.
    #[test]
    fn mode_state_back_mode() {
        let mut s = ModeState {
            gdi: r"\\.\DISPLAY1".to_string(),
            id: Some(PATH_A.to_string()),
            width: 2368,
            height: 1332,
            hz: 240,
            scaling_back: 2,
            back_width: 2560,
            back_height: 1440,
            back_hz: 240,
            ..ModeState::default()
        };
        let text = format_mode_state(&s);
        assert_eq!(
            format!(r"\\.\DISPLAY1|2368|1332|240|2|0|0|{PATH_A}|2560|1440|240"),
            text,
            "the mode to go back to after the Id"
        );
        let r = parse_mode_state(&text).unwrap();
        assert_eq!(Some(NATIVE), r.back(), "read back");
        assert_eq!(Some(PATH_A), r.id.as_deref(), "the Id is still the eighth field");
        s.id = None;
        let text = format_mode_state(&s);
        assert_eq!(
            r"\\.\DISPLAY1|2368|1332|240|2|0|0||2560|1440|240", text,
            "no Id: its field stays, empty"
        );
        let r = parse_mode_state(&text).unwrap();
        assert!(r.id.is_none() && r.back() == Some(NATIVE), "read back without an Id");
        let parse = |rest: &str| parse_mode_state(&format!(r"\\.\DISPLAY1|2368|1332|240{rest}"));
        assert_eq!(
            None,
            parse(&format!("|2|0|0|{PATH_A}")).unwrap().back(),
            "a file from before: none recorded"
        );
        assert_eq!(None, parse("").unwrap().back(), "the oldest format");
        let r = parse(&format!("|2|0|0|{PATH_A}|2560|x|240")).unwrap();
        assert!(
            r.back().is_none() && r.width == 2368,
            "a broken mode to go back to costs only itself"
        );
        assert_eq!(
            None,
            parse(&format!("|2|0|0|{PATH_A}|2560|1440")).unwrap().back(),
            "half of one is none"
        );
        assert!(
            format_mode_state(&ModeState::scaling_only(r"\\.\DISPLAY2", 5, Some(PATH_B))).ends_with(&format!("|{PATH_B}")),
            "a scaling-only record has none"
        );
    }

    // ---- resolution.state (StateTests.cs) ----

    #[test]
    fn mode_state_round_trip() {
        let s = ModeState {
            gdi: r"\\.\DISPLAY1".to_string(),
            id: Some(PATH_A.to_string()),
            width: 1776,
            height: 1332,
            hz: 240,
            scaling_back: 7,
            area_width: 2368,
            area_height: 1332,
            ..ModeState::default()
        };
        let text = format_mode_state(&s);
        assert_eq!(
            format!(r"\\.\DISPLAY1|1776|1332|240|7|2368|1332|{PATH_A}"),
            text,
            "all fields, the Id last"
        );
        let r = parse_mode_state(&text).expect("read back");
        assert_eq!(r"\\.\DISPLAY1", r.gdi, "GDI name");
        assert_eq!(Some(PATH_A), r.id.as_deref(), "Id");
        assert_eq!((1776, 1332, 240), (r.width, r.height, r.hz), "mode");
        assert_eq!(7, r.scaling_back, "scaling");
        assert_eq!((2368, 1332), (r.area_width, r.area_height), "area");
    }

    /// The mode is gone after a crash but the scaling setting isn't: it stays in the file, with its display, until it is back.
    #[test]
    fn mode_state_scaling_only() {
        let text = format_mode_state(&ModeState::scaling_only(r"\\.\DISPLAY2", 5, Some(PATH_B)));
        assert_eq!(format!(r"\\.\DISPLAY2|0|0|0|5|0|0|{PATH_B}"), text, "a scaling-only record");
        let r = parse_mode_state(&text).unwrap();
        assert!(
            r.width == 0 && r.scaling_back == 5,
            "read back after a second crash, scaling still to put back"
        );
        assert_eq!(Some(PATH_B), r.id.as_deref(), "on the display it came from");
        // A second crash rewrites the same record: nothing is lost on the way.
        let again = ModeState::scaling_only(&r.gdi, r.scaling_back, r.id.as_deref().or(Some(&r.gdi)));
        assert_eq!(text, format_mode_state(&again), "rewritten unchanged");
    }

    #[test]
    fn mode_state_old_formats() {
        let a = parse_mode_state(r"\\.\DISPLAY1|2368|1332|240").unwrap();
        assert!(a.scaling_back == -1 && a.id.is_none() && a.area_width == 0, "mode only (oldest)");
        let b = parse_mode_state(r"\\.\DISPLAY1|2368|1332|240|3").unwrap();
        assert!(b.scaling_back == 3 && b.id.is_none(), "with scaling");
        let c = parse_mode_state(r"\\.\DISPLAY1|1776|1332|240|-1|2368|1332").unwrap();
        assert!(c.scaling_back == -1 && c.area_width == 2368 && c.id.is_none(), "stretched");
        let d = parse_mode_state("\\\\.\\DISPLAY1|0|0|0|5\r\n").unwrap();
        assert!(
            d.width == 0 && d.scaling_back == 5 && d.id.is_none(),
            "scaling only, as older versions wrote it"
        );
    }

    #[test]
    fn mode_state_garbage() {
        // The C#'s ParseModeState(null), no file, is a file that isn't read here.
        for (text, what) in [
            ("", "empty"),
            ("hello", "one field"),
            (r"\\.\DISPLAY1|x|1332|240", "not a number"),
            (r"|2368|1332|240", "no display"),
            (r"\\.\DISPLAY1|2368|1332|240|3|a|b", "a broken area"),
            (r"\\.\DISPLAY1|-5|1332|240", "a negative size"),
        ] {
            assert_eq!(None, parse_mode_state(text), "{what}");
        }
    }

    // ---- following the window (FollowTests.cs) ----

    #[test]
    fn mode_follows_the_games_window() {
        let (d1, d2, d3) = (r"\\.\DISPLAY1", r"\\.\DISPLAY2", r"\\.\DISPLAY3");
        let two = [d1.to_string(), d2.to_string()];
        assert_eq!(Move::Stay, move_mode(Some(d1), None, &two, 5, 0), "no window yet");
        assert_eq!(
            Move::Stay,
            move_mode(Some(d1), Some(d1), &two, 5, 0),
            "the window is where the mode is"
        );
        assert_eq!(
            Move::Stay,
            move_mode(Some(d1), Some(d3), &two, 5, 0),
            "a screen that isn't connected"
        );
        assert_eq!(Move::Stay, move_mode(Some(d1), Some(d2), &[], 5, 0), "no list of screens");
        assert_eq!(
            Move::Wait,
            move_mode(Some(d1), Some(d2), &two, 1, 0),
            "on another screen for one look: not yet"
        );
        assert_eq!(
            Move::Go,
            move_mode(Some(d1), Some(d2), &two, 2, 0),
            "still there at the next look: move"
        );
        assert_eq!(
            Move::Go,
            move_mode(Some(d1), Some(d2), &two, 9, MOVES - 1),
            "the last move of the budget"
        );
        assert_eq!(
            Move::Spent,
            move_mode(Some(d1), Some(d2), &two, 9, MOVES),
            "moved three times since the game started: stays"
        );
        assert_eq!(
            Move::Go,
            move_mode(None, Some(d2), &two, 2, 0),
            "nothing held, tried nowhere it could be: goes to the window"
        );
    }

    // ---- resolutions.txt (GuardTests.cs, Tests.cs) ----

    /// The profiles as the app loads them: the last line for a game counts.
    fn profiles(lines: &[String], stretches: &mut BTreeMap<String, Mode>) -> BTreeMap<String, Mode> {
        let mut all = BTreeMap::new();
        for line in lines.iter().filter_map(|raw| parse_profile(raw)) {
            if let Some(own) = line.own {
                stretches.insert(line.name.clone(), own);
            }
            all.insert(line.name, line.mode);
        }
        all
    }

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn profile_lines() {
        let p = parse_profile("cs2.exe  2368x1332").expect("plain resolution");
        assert_eq!((2368, 0), (p.mode.width, p.mode.hz), "width, no rate");
        let p = parse_profile("cs2.exe 2368 × 1332 @ 240 Hz").expect("with × and a rate");
        assert_eq!(240, p.mode.hz, "rate");
        let p = parse_profile("valorant.exe 2368x1332@240 stretch 1776x1332").expect("with a stretched resolution");
        assert_eq!(Some(m(1776, 1332, 0)), p.own, "stretched width and height");
        assert_eq!(None, parse_profile("cs2.exe"), "no resolution");
    }

    #[test]
    fn profile_save_keeps_unparsed_lines() {
        let old = lines(&[
            "# my notes about these",
            "cs2.exe 2368x1332   # CS2",
            "valorant.exe 2368x1332@240 stretch 1776x1332",
            "apex.exe 1920 × 1080 @ 165 Hz",
            "",
            "fortnight.exe 1920 by 1080   # a typo: not a resolution",
            "tiny.exe 100x100",
        ]);
        let mut stretches = BTreeMap::new();
        let mut want = profiles(&old, &mut stretches);
        assert_eq!(3, want.len(), "three lines are resolutions");

        // From the flyout: CS2 gets a rate, Valorant is switched off, a new game gets one.
        want.insert("cs2".to_string(), m(2368, 1332, 240));
        want.remove("valorant");
        stretches.remove("valorant");
        want.insert("deadlock".to_string(), m(1920, 1080, 0));
        let label = |n: &str| if n == "cs2" { "CS2".to_string() } else { n.to_string() };

        let saved = profile_file(Some(&old), &want, &stretches, &label);
        assert_eq!("# my notes about these", saved[0], "a note stays first");
        assert!(
            saved[1].starts_with("cs2.exe") && saved[1].contains("2368x1332@240") && saved[1].ends_with("# CS2"),
            "a changed line is rewritten in its place: {}",
            saved[1]
        );
        assert_eq!("apex.exe 1920 × 1080 @ 165 Hz", saved[2], "an unchanged line stays as written");
        assert_eq!("", saved[3], "a blank line stays");
        assert_eq!(
            "fortnight.exe 1920 by 1080   # a typo: not a resolution", saved[4],
            "a line that isn't a resolution stays, word for word"
        );
        assert_eq!("tiny.exe 100x100", saved[5], "a resolution too small to use stays too");
        assert!(
            saved[6].starts_with("deadlock.exe") && saved[6].contains("1920x1080"),
            "a new game goes at the end"
        );
        assert_eq!(7, saved.len(), "the switched-off game's line went");

        let reloaded = profiles(&saved, &mut BTreeMap::new());
        assert_eq!(want, reloaded, "reads back the same games, and the same resolutions");
    }

    #[test]
    fn profile_save_keeps_stretch_and_drops_duplicates() {
        let same = |n: &str| n.to_string();
        let old = lines(&["valorant.exe 2368x1332 # mine", "valorant.exe 1920x1080"]);
        let mut stretches = BTreeMap::new();
        let want = profiles(&old, &mut stretches); // the second line wins when loading
        let saved = profile_file(Some(&old), &want, &stretches, &same);
        assert_eq!(1, saved.len(), "one line per game");
        assert!(
            saved[0].starts_with("valorant.exe") && saved[0].contains("1920x1080"),
            "the line says what was loaded: {}",
            saved[0]
        );

        let old = lines(&["valorant.exe 2368x1332 stretch 1776x1332 # mine"]);
        let mut stretches = BTreeMap::new();
        let want = profiles(&old, &mut stretches);
        let saved = profile_file(Some(&old), &want, &stretches, &same);
        assert_eq!(old, saved, "an unchanged stretched line stays as written");
    }

    #[test]
    fn profile_save_new_file() {
        let want = BTreeMap::from([("cs2".to_string(), m(2368, 1332, 0))]);
        let saved = profile_file(None, &want, &BTreeMap::new(), &|n: &str| n.to_string());
        assert!(
            saved[0].starts_with("# Display Switch - competitive resolutions"),
            "a new file starts with the explanation"
        );
        assert_eq!(
            "cs2.exe                             2368x1332",
            saved.last().unwrap(),
            "then the games"
        );
    }

    // ---- the made-up displays' modes ----

    const PANEL: &str = "modes=2560x1440@240,2560x1440@144,2368x1332@240,2368x1332@144,1920x1080@240,1920x1080@144,1776x1332@240,1776x1332@144 panel=2560x1440 inches=27";
    const D1: &str = r"\\.\DISPLAY1";

    fn fake_data(modes: &str) -> (TempDir, Data) {
        let dir = TempDir::new();
        let data = crate::data::locate(Some(dir.join("").into_os_string()));
        let lines = [
            format!(r"\\.\DISPLAY1|\\?\DISPLAY#LG#1|LG 27GR95QE|hdr primary|{modes}"),
            r"\\.\DISPLAY2|\\?\DISPLAY#X#2|Other|on".to_string(),
        ];
        std::fs::write(dir.join("displays.fake"), lines.join("\r\n")).unwrap();
        (dir, data)
    }

    #[test]
    fn fake_modes_read_and_write_back() {
        let f = FakeModes::parse(PANEL);
        assert_eq!(8, f.modes.len(), "every mode");
        assert_eq!((Some(NATIVE), Some(NATIVE)), (f.current, f.saved), "the first mode, saved");
        assert_eq!(((2560, 1440), 27.0), (f.panel, f.inches), "the panel");
        assert_eq!(f, FakeModes::parse(&f.line()), "written back, read the same");
        let g = FakeModes::parse(
            "modes=2560x1440@240 current=2368x1332@240 refuse=1920x1080@144 area=2368x1332 scales refuse-stretch hide-stretch",
        );
        assert_eq!(g, FakeModes::parse(&g.line()), "every word written back");
        assert_eq!(
            (Some(COMP), Some(COMP)),
            (g.current, g.saved),
            "saved is the current mode by default"
        );
        assert_eq!(
            (-1, 0, -2),
            (g.answer(m(1920, 1080, 144)), g.answer(NATIVE), g.answer(OWN43)),
            "refused, offered, not offered"
        );
        assert_eq!(FakeModes::default(), FakeModes::parse(""), "no field: no modes");
    }

    #[test]
    fn fake_display_sets_and_restores_modes() {
        let (_dir, data) = fake_data(PANEL);
        assert_eq!(Some(NATIVE), current(&data, D1), "the desktop");
        assert_eq!(vec![144, 240], rates(&data, D1, 2368, 1332), "a size's rates, lowest first");
        assert_eq!(NATIVE, modes(&data, D1)[0], "largest first");
        assert!(at_saved(&data, D1), "at the saved mode");
        assert_eq!(0, apply(&data, D1, COMP), "set");
        assert_eq!((Some(COMP), Some(NATIVE)), (current(&data, D1), saved(&data, D1)), "not saved");
        assert_eq!(Some(pic(2368, 1332, 2)), read(&data, D1), "centred on the panel");
        assert_eq!(-2, apply(&data, D1, m(1280, 960, 240)), "a mode it doesn't offer");
        assert_eq!(0, restore(&data, D1), "back");
        assert_eq!(Some(NATIVE), current(&data, D1), "at the saved mode");
        assert_eq!(27.0, inches(&data, D1), "the diagonal");

        let mut cds = 0;
        let (ok, how) = apply_stretched(&data, D1, OWN43, COMP, &mut cds);
        assert!(ok, "stretched: {how}");
        assert_eq!("one-step(sdc=0:signal=2560x1440)", how, "in one step at the same rate");
        assert!(stretched(&data, D1, 2368, 1332), "and it shows");
        assert_eq!(Some(pic(1776, 1332, 1)), read(&data, D1), "the desktop is at the game's size");
        let (ok, how) = apply_stretched(&data, D1, COMP, OWN43, &mut cds);
        assert_eq!((false, "does-not-fit"), (ok, how.as_str()), "the scaler only enlarges");

        let d2 = r"\\.\DISPLAY2";
        assert_eq!(None, current(&data, d2), "a made-up display without modes has none");
        assert_eq!(-1, restore(&data, d2), "and nothing to put back");
        assert_eq!(-2, apply(&data, d2, NATIVE), "nor a mode to set");
    }

    #[test]
    fn fake_display_refuses_what_it_is_told_to() {
        let (_dir, data) = fake_data(&format!("{PANEL} refuse=2368x1332@240 refuse-stretch"));
        assert_eq!(-1, apply(&data, D1, COMP), "refused");
        assert_eq!(Some(NATIVE), current(&data, D1), "nothing changed");
        let mut cds = 0;
        let (ok, how) = apply_stretched(&data, D1, OWN43, COMP, &mut cds);
        assert!(!ok, "a stretch is refused");
        assert_eq!(
            "one-step(sdc=87:signal=2560x1440),set-mode(ok),aim(sdc=87:signal=2560x1440),restored",
            how
        );
        assert_eq!(Some(NATIVE), current(&data, D1), "put back");

        let (_other, data) = fake_data(&format!("{PANEL} hide-stretch"));
        assert!(apply_stretched(&data, D1, OWN43, COMP, &mut cds).0, "taken");
        assert!(!stretched(&data, D1, 2368, 1332), "but it doesn't show");
    }

    // ---- properties (PropSafetyTests.cs) ----

    fn mode_state(g: &mut Gen, full: bool) -> ModeState {
        let scaling_only = !full && g.one_in(4);
        let stretched = full || g.one_in(3);
        let back = full || g.bool();
        let gdi = format!(r"\\.\DISPLAY{}", g.int(1, 9));
        let id = (full || g.bool()).then(|| display_id(g));
        let size = |g: &mut Gen, lo: i32, hi: i32, zero: bool| if zero { 0 } else { int(g, lo, hi) };
        let (width, height, hz) = (
            size(g, 320, 7680, scaling_only),
            size(g, 200, 4320, scaling_only),
            size(g, 24, 500, scaling_only),
        );
        let scaling_back = if scaling_only {
            int(g, 0, 128)
        } else {
            let any = int(g, 0, 128);
            g.pick(&[-1, -1, any])
        };
        let area = stretched && !scaling_only;
        ModeState {
            gdi,
            id,
            width,
            height,
            hz,
            scaling_back,
            area_width: size(g, 320, 7680, !area),
            area_height: size(g, 200, 4320, !area),
            back_width: size(g, 320, 7680, !back),
            back_height: size(g, 200, 4320, !back),
            back_hz: size(g, 24, 500, !back),
        }
    }

    // resolution.state is what puts the desktop back after a crash. Every record comes back as written – also the
    // record of the NVIDIA scaling alone (no mode), which used to be lost to a second crash, and the display's Id
    // in the eighth field, without which the scaling went back on whichever display was the target. (4271c60)
    #[test]
    fn prop_safe_mode_state_round_trip() {
        prop::for_all(
            "resolution.state reads back as written",
            0,
            |g| mode_state(g, false),
            |s| {
                let text = format_mode_state(s);
                let r = parse_mode_state(&format!("{text}\r\n"));
                (r.as_ref() != Some(s)).then(|| format!("read back as {r:?} from {text:?}"))
            },
        );
    }

    // Versions before and after read each other's resolution.state: the first seven fields mean what they always
    // did, a file that stops after the mode, the scaling, the area or the Id is one an older version wrote, and
    // fields a later version adds at the end change nothing. (4271c60)
    #[test]
    fn prop_safe_mode_state_across_versions() {
        prop::for_all(
            "a resolution.state cut to an older version's fields reads as that version's record",
            0,
            |g| (mode_state(g, true), g.pick(&[4, 5, 7, 8, 11, 12, 13])),
            |(s, n)| {
                let n: usize = *n;
                let text = format_mode_state(s);
                let f: Vec<&str> = text.split('|').collect();
                if f.len() != 11 {
                    return Some(format!("written with {} fields", f.len()));
                }
                let seven = format!(
                    "{}|{}|{}|{}|{}|{}|{}",
                    s.gdi, s.width, s.height, s.hz, s.scaling_back, s.area_width, s.area_height
                );
                if f[..7].join("|") != seven {
                    return Some("the first seven fields are not what older versions read".to_string());
                }
                let text = f[..n.min(11)].join("|") + &"|later".repeat(n.saturating_sub(11));
                let want = ModeState {
                    gdi: s.gdi.clone(),
                    width: s.width,
                    height: s.height,
                    hz: s.hz,
                    scaling_back: if n > 4 { s.scaling_back } else { -1 },
                    area_width: if n > 6 { s.area_width } else { 0 },
                    area_height: if n > 6 { s.area_height } else { 0 },
                    id: if n > 7 { s.id.clone() } else { None },
                    back_width: if n > 10 { s.back_width } else { 0 },
                    back_height: if n > 10 { s.back_height } else { 0 },
                    back_hz: if n > 10 { s.back_hz } else { 0 },
                };
                let r = parse_mode_state(&text);
                (r.as_ref() != Some(&want)).then(|| format!("read as {r:?} from {text:?}"))
            },
        );
    }

    // A damaged resolution.state never panics, and what is read from it can be acted on: the display is the one the
    // file names, no size or rate is negative, and the mode to go back to is whole or absent. (4271c60)
    #[test]
    fn prop_safe_mode_state_refuses_what_it_cant_read() {
        prop::for_all(
            "a damaged resolution.state is refused or gives a record that can be used",
            0,
            |g| {
                let full = g.bool();
                let good = format_mode_state(&mode_state(g, full));
                damaged(g, &good)
            },
            |text| {
                let r = parse_mode_state(text)?;
                let f: Vec<&str> = text.trim().split('|').collect();
                if r.gdi.is_empty() || r.gdi != f[0].trim() {
                    return Some(format!("a display the file doesn't name: {:?}", r.gdi));
                }
                if let Some(id) = &r.id {
                    if id.is_empty() || f.len() < 8 || id != f[7].trim() {
                        return Some(format!("an Id the file doesn't have: {id:?}"));
                    }
                }
                if r.width < 0 || r.height < 0 || r.hz < 0 || r.area_width < 0 || r.area_height < 0 || r.scaling_back < -1 {
                    return Some(format!("a negative number: {r:?}"));
                }
                let none = r.back_width == 0 && r.back_height == 0 && r.back_hz == 0;
                let whole = r.back_width > 0 && r.back_height > 0 && r.back_hz > 0;
                (!none && !whole).then(|| format!("half a mode to go back to: {r:?}"))
            },
        );
    }

    const GAMES: [&str; 10] = [
        "cs2",
        "valorant",
        "r5apex",
        "half life 2",
        "doom 64",
        "game_x-1",
        "a.b",
        "2048",
        "cyberpunk2077",
        "hades",
    ];

    pub(crate) fn game(g: &mut Gen) -> String {
        if g.one_in(4) {
            format!("g{}", g.text(&format!("{LOWER}{DIGITS}"), 0, 7))
        } else {
            g.pick(&GAMES).to_string()
        }
    }

    /// A game's exe as someone might type it: any case, with or without .exe, perhaps in quotes.
    pub(crate) fn spelled(g: &mut Gen, name: &str) -> String {
        let cased: String = name.chars().map(|c| if g.one_in(3) { c.to_ascii_uppercase() } else { c }).collect();
        let s = cased + g.pick(&[".exe", ".exe", ".EXE", ".Exe", ""]);
        if g.one_in(5) {
            format!("\"{s}\"")
        } else {
            s
        }
    }

    pub(crate) fn note(g: &mut Gen) -> String {
        if g.one_in(3) {
            let at = g.pick(&[" # ", "#", "   # ", "\t# "]);
            at.to_string() + &g.text(&format!("{WORD}  #"), 0, 14)
        } else {
            String::new()
        }
    }

    fn any_mode(g: &mut Gen, with_rate: bool) -> Mode {
        let w = int(g, 320, 7680);
        let width = g.pick(&[w, 1920, 2368, 2560, 10240]);
        let h = int(g, 200, 4320);
        let height = g.pick(&[h, 1080, 1332, 1440]);
        let hz = if with_rate && g.bool() {
            let r = int(g, 24, 1000);
            g.pick(&[r, 60, 144, 240])
        } else {
            0
        };
        m(width, height, hz)
    }

    fn profile_line(g: &mut Gen, name: &str) -> String {
        let p = any_mode(g, true);
        let mut line = g.pick(&["", "", " ", "\t"]).to_string() + &spelled(g, name);
        line += g.pick(&[" ", "  ", "\t", "     "]);
        line += &format!("{}{}{}", p.width, g.pick(&["x", "X", "\u{d7}", " x ", " \u{d7} "]), p.height);
        if p.hz > 0 {
            line += &format!("{}{}{}", g.pick(&["@", " @ ", "@ "]), p.hz, g.pick(&["", "", "hz", " Hz", "HZ"]));
        }
        if g.one_in(3) {
            let own = any_mode(g, false);
            line += g.pick(&[" stretch ", "  stretched ", " Stretch: ", " stretch:"]);
            let width = if g.one_in(8) { 100 } else { own.width };
            line += &format!("{width}{}{}", g.pick(&["x", "\u{d7}"]), own.height);
        }
        line + &note(g) + g.pick(&["", "", " "])
    }

    /// A line that is no game's line: a note, a blank, a typo, something the user keeps there.
    pub(crate) fn other_line(g: &mut Gen, name: &str) -> String {
        let (a, b) = (g.text(&format!("{WORD}  "), 0, 20), g.text(&format!("{WORD}  .-"), 0, 20));
        g.pick(&[
            String::new(),
            "   ".to_string(),
            format!("# {a}"),
            "#".to_string(),
            format!("#{name}.exe 1920x1080"),
            format!("{name}.exe"),
            format!("{name}.exe 1920 by 1080"),
            format!("{name}.exe 100x100"),
            "1920x1080".to_string(),
            format!("{name}.exe 1920x"),
            format!("{name}.exe 2368x1332 stretch"),
            format!("; {name}"),
            format!("{name}.exe 140"),
            format!("{name}.exe sixty"),
            format!("{name}.exe 1000 %"),
            b,
            "\t".to_string(),
        ])
    }

    /// The name shown for a game: its own for most, something else for some (as with a note in games.txt).
    pub(crate) fn label(name: &str) -> String {
        if name.len().is_multiple_of(3) {
            format!("The {name} game")
        } else {
            name.to_string()
        }
    }

    fn profiles_text(profiles: &BTreeMap<String, Mode>, stretches: &BTreeMap<String, Mode>) -> String {
        let one = |(k, p): (&String, &Mode)| {
            let stretch = stretches
                .get(k)
                .map(|s| format!(" stretch {}x{}", s.width, s.height))
                .unwrap_or_default();
            format!("{k} {}x{}@{}{stretch}", p.width, p.height, p.hz)
        };
        profiles.iter().map(one).collect::<Vec<_>>().join(", ")
    }

    #[derive(Debug)]
    struct ProfilesFile {
        /// resolutions.txt as it is; None: there is none yet.
        old: Option<Vec<String>>,
        want: BTreeMap<String, Mode>,
        want_stretch: BTreeMap<String, Mode>,
    }

    fn profiles_file(g: &mut Gen, one_line_per_game: bool, changes: bool) -> ProfilesFile {
        let mut old = Vec::new();
        let mut seen = HashSet::new();
        for _ in 0..g.sized(0, 14) {
            let name = game(g);
            if g.one_in(3) {
                old.push(other_line(g, &name));
            } else if seen.insert(name.clone()) || !one_line_per_game {
                old.push(profile_line(g, &name));
            }
        }
        let mut want_stretch = BTreeMap::new();
        let mut want = profiles(&old, &mut want_stretch);
        let mut old = Some(old);
        if changes {
            if g.one_in(10) {
                old = None;
                want.clear();
                want_stretch.clear();
            }
            for _ in 0..g.sized(0, 5) {
                // What the flyout can do.
                let names: Vec<String> = want.keys().cloned().collect();
                let name = if names.is_empty() || g.one_in(3) { game(g) } else { g.pick(&names) };
                match g.int(0, 3) {
                    0 => {
                        want.insert(name, any_mode(g, true));
                    }
                    1 => {
                        want.remove(&name);
                        want_stretch.remove(&name);
                    }
                    2 => {
                        if want.contains_key(&name) {
                            want_stretch.insert(name, any_mode(g, false));
                        }
                    }
                    _ => {
                        want_stretch.remove(&name);
                    }
                }
            }
        }
        ProfilesFile { old, want, want_stretch }
    }

    // Saving resolutions.txt used to write the file anew from what the app understood. Now a save that changes
    // nothing changes nothing: every line comes back exactly as it was written, in any spelling. (6140340)
    #[test]
    fn prop_safe_profile_save_without_changes_is_the_same_file() {
        prop::for_all(
            "resolutions.txt loaded and saved again is the same file, line for line",
            0,
            |g| profiles_file(g, true, false),
            |f| {
                let saved = profile_file(f.old.as_deref(), &f.want, &f.want_stretch, &label);
                (Some(&saved) != f.old.as_ref()).then(|| format!("saved as {saved:?}"))
            },
        );
    }

    // … and a save that does change something – a game's resolution set, changed or switched off in the flyout –
    // keeps every line that isn't a game's resolution where it was, leaves an unchanged game's line as written,
    // rewrites a changed one in its place, adds new ones at the end, and reads back as exactly what was wanted. (6140340)
    #[test]
    fn prop_safe_profile_save_keeps_the_users_lines() {
        prop::for_all(
            "saving resolutions.txt keeps every line that is not a changed game's",
            0,
            |g| profiles_file(g, false, true),
            |f| {
                let saved = profile_file(f.old.as_deref(), &f.want, &f.want_stretch, &label);
                let mut stretches = BTreeMap::new();
                let reloaded = profiles(&saved, &mut stretches);
                if profiles_text(&reloaded, &stretches) != profiles_text(&f.want, &f.want_stretch) {
                    return Some(format!("reads back as {}", profiles_text(&reloaded, &stretches)));
                }
                if saved.iter().filter(|l| parse_profile(l).is_some()).count() != f.want.len() {
                    return Some(format!("not one line per game: {saved:?}"));
                }
                if profile_file(Some(&saved), &f.want, &f.want_stretch, &label) != saved {
                    return Some("saved a second time, it changes again".to_string());
                }
                let Some(old) = &f.old else {
                    return (saved.len() <= f.want.len()).then(|| "a new file has no explanation at its top".to_string());
                };
                let mut at = 0;
                let mut done = HashSet::new();
                for raw in old {
                    let Some(line) = parse_profile(raw) else {
                        if saved.get(at) != Some(raw) {
                            return Some(format!("a line that is no resolution changed or moved: {raw:?} in {saved:?}"));
                        }
                        at += 1;
                        continue;
                    };
                    // Switched off, or a second line for the game.
                    let Some(want) = f.want.get(&line.name) else { continue };
                    if !done.insert(line.name.clone()) {
                        continue;
                    }
                    let same = line.mode == *want && line.own == f.want_stretch.get(&line.name).copied();
                    let Some(there) = saved.get(at) else {
                        return Some(format!("the line of {} is missing", line.name));
                    };
                    if same && there != raw {
                        return Some(format!("an unchanged line was rewritten: {raw:?} became {there:?}"));
                    }
                    if parse_profile(there).is_none_or(|p| p.name != line.name) {
                        return Some(format!("{} is not where its line was: {saved:?}", line.name));
                    }
                    at += 1;
                }
                let added = &saved[at..];
                let new = f.want.keys().filter(|k| !done.contains(*k)).count();
                (!(added.iter().all(|l| parse_profile(l).is_some()) && added.len() == new))
                    .then(|| format!("after the old lines come {added:?}"))
            },
        );
    }

    // ---- properties (PropSwitchTests.cs) ----

    const MODE_POOL: [(i32, i32, i32); 7] = [
        (2560, 1440, 240),
        (2368, 1332, 240),
        (1776, 1332, 240),
        (1920, 1080, 240),
        (2560, 1440, 144),
        (2368, 1332, 144),
        (1280, 960, 240),
    ];
    const SIZE_POOL: [(i32, i32); 13] = [
        (3840, 2160),
        (2560, 1440),
        (2560, 1080),
        (2368, 1332),
        (2368, 1080),
        (1920, 1440),
        (1920, 1080),
        (1776, 1332),
        (1600, 900),
        (1440, 1080),
        (1280, 960),
        (1024, 768),
        (800, 600),
    ];
    const RATE_POOL: [i32; 14] = [59, 60, 61, 120, 143, 144, 145, 165, 238, 239, 240, 241, 242, 360];

    fn sw_mode(g: &mut Gen) -> Mode {
        let (w, h, hz) = g.pick(&MODE_POOL);
        m(w, h, hz)
    }

    /// A mode from the pool that isn't this one.
    fn sw_other(g: &mut Gen, not: Mode) -> Mode {
        loop {
            let m = sw_mode(g);
            if m != not {
                return m;
            }
        }
    }

    fn sw_rates(g: &mut Gen) -> Vec<i32> {
        let rates = RATE_POOL.iter().copied().filter(|_| g.one_in(4)).collect();
        g.shuffle(rates)
    }

    /// Written out again here, so the checks don't lean on the function they check: the rate itself or one Hz off it.
    fn has_near(wanted: i32, rates: Option<&[i32]>) -> bool {
        rates.is_some_and(|rates| rates.iter().any(|&r| r > 0 && (r - wanted).abs() <= 1))
    }

    fn highest_up_to(limit: i32, rates: Option<&[i32]>) -> i32 {
        rates
            .unwrap_or(&[])
            .iter()
            .copied()
            .filter(|&r| r > 0 && r <= limit)
            .max()
            .unwrap_or(0)
    }

    /// Anything the app might see, likely or not.
    fn sw_seen(g: &mut Gen) -> Seen {
        let want = if g.one_in(12) { None } else { Some(sw_mode(g)) };
        let area = match want {
            Some(want) if !g.bool() => Some(sw_other(g, want)),
            _ => None,
        };
        let back = if g.one_in(6) { None } else { Some(sw_mode(g)) };
        // The desktop: ours, the saved mode, or any other; now and then Windows gives none.
        let saved = if g.one_in(8) {
            None
        } else if g.bool() {
            Some(back.unwrap_or_else(|| sw_mode(g)))
        } else {
            Some(sw_mode(g))
        };
        let current = match g.int(0, 9) {
            0 => None,
            1..=3 => Some(want.unwrap_or_else(|| sw_mode(g))),
            4..=6 => Some(saved.unwrap_or_else(|| sw_mode(g))),
            _ => Some(sw_mode(g)),
        };
        let shown = current.unwrap_or(NATIVE);
        let picture = if g.one_in(5) {
            None
        } else {
            Some(Picture {
                source: (shown.width, shown.height),
                target: (2560, 1440),
                scaling: g.pick(&[1, 2, 3, 4]),
            })
        };
        let (stretched, was_centred, game_running, paused) = (g.bool(), g.bool(), !g.one_in(8), g.one_in(8));
        let (retries, gave_up) = (int(g, 0, 5), g.one_in(3));
        let (soon, later) = (int(g, 1, QUIET_MS - 1), int(g, QUIET_MS, 90000));
        let since_change_ms = g.pick(&[-1, 0, soon, QUIET_MS, later]);
        Seen {
            want,
            area,
            back,
            current,
            saved,
            picture,
            stretched,
            was_centred,
            game_running,
            paused,
            retries,
            gave_up,
            since_change_ms,
            how: g.pick(&HOWS),
        }
    }

    fn mid_burst(s: &Seen) -> bool {
        s.how == How::Scan && s.since_change_ms >= 0 && s.since_change_ms < QUIET_MS
    }

    // The competitive mode was fought for where it shouldn't have been, and dropped where it shouldn't: a mode picked
    // by hand in display settings was overridden, a game's own exclusive-fullscreen mode was set over, and a desktop
    // that was still in our mode was touched (7d3d54d, 3d4e7d5; the rules are `decide`'s since b52a232).
    // Whatever is seen: our mode is only ever set again when the desktop is back at the saved mode or our own mode
    // has lost its picture – never over changed settings, never over a third mode, never when it is intact.
    #[test]
    fn prop_sw_only_a_reset_is_fought() {
        prop::for_all(
            "the mode is set again only after a reset: never over changed settings, a game's own mode, or our mode still intact",
            0,
            sw_seen,
            |s| {
                let v = decide(s);
                let Some(want) = s.want.filter(|_| !s.paused && s.game_running) else {
                    return (v != Verdict::None).then(|| format!("nothing of ours to judge, but {v:?}"));
                };
                if v == Verdict::None {
                    return Some("a held mode under a running game wasn't judged".to_string());
                }
                let Some(current) = s.current else {
                    return (v != Verdict::Wait).then(|| format!("Windows gives no mode, but {v:?}"));
                };
                let fought = matches!(v, Verdict::Reapply | Verdict::GiveUp);
                if want == current {
                    let intact = if s.area.is_some() {
                        s.stretched
                    } else {
                        !(s.was_centred && s.picture.is_some_and(|p| !p.centered()))
                    };
                    if intact && v != Verdict::Keep && v != Verdict::Wait {
                        return Some(format!("the desktop is in our mode, picture intact, but {v:?}"));
                    }
                    if !intact && v == Verdict::Keep {
                        return Some("our mode lost its picture, but it is kept as it is".to_string());
                    }
                    if matches!(v, Verdict::GameOwnMode | Verdict::UserChanged) {
                        return Some(format!("the desktop is in our mode, but {v:?}"));
                    }
                } else {
                    let on_purpose = s.saved.is_some() && s.back.is_some() && s.saved != s.back && s.saved != Some(want);
                    if on_purpose && fought {
                        return Some(format!("the saved mode was changed on purpose, but {v:?}"));
                    }
                    if Some(current) != s.saved && fought {
                        return Some(format!("the desktop is in a third mode (the game's own), but {v:?}"));
                    }
                    if v == Verdict::Keep {
                        return Some("the desktop isn't in our mode, but it is called kept".to_string());
                    }
                    if v == Verdict::UserChanged && !on_purpose {
                        return Some("let go of, though the saved mode is what it was".to_string());
                    }
                    if v == Verdict::GameOwnMode && Some(current) == s.saved {
                        return Some("back at the saved mode, but called the game's own".to_string());
                    }
                }
                (v == Verdict::Wait && !mid_burst(s)).then(|| "waits, though no display change is under way".to_string())
            },
        );
    }

    /// Our mode held for a running game and lost to a reset: the desktop back at the saved mode, or still at our size
    /// with the stretch gone. Budget, give-up and what made us look are anything.
    fn sw_reset(g: &mut Gen) -> Seen {
        let want = sw_mode(g);
        let back = if g.one_in(6) { None } else { Some(sw_other(g, want)) };
        let saved = back.unwrap_or_else(|| sw_other(g, want));
        let area = if g.bool() { Some(sw_other(g, want)) } else { None };
        let lost_stretch = area.is_some() && g.one_in(3);
        let current = if lost_stretch { want } else { saved };
        let was_centred = g.bool();
        let picture = if g.one_in(4) {
            None
        } else {
            Some(Picture {
                source: (current.width, current.height),
                target: (2560, 1440),
                scaling: g.pick(&[1, 2, 3]),
            })
        };
        let (retries, gave_up, how) = (int(g, 0, 5), g.one_in(3), g.pick(&HOWS));
        let later = int(g, QUIET_MS, 90000);
        Seen {
            want: Some(want),
            area,
            back,
            current: Some(current),
            saved: Some(saved),
            picture,
            stretched: false,
            was_centred,
            game_running: true,
            paused: false,
            retries,
            gave_up,
            since_change_ms: g.pick(&[-1, QUIET_MS, later]),
            how,
        }
    }

    // A competitive mode that Windows reset under a running game was never set again (b52a232), and after this app's
    // own HDR switch – which always resets it – the mode was lost and let go of (7d3d54d). A reset is answered by
    // setting the mode again: always after our own HDR switch, otherwise unless that was done three times in the last
    // minute, or was given up and only the scan or a retry is asking. Then, and only then, it is given up.
    #[test]
    fn prop_sw_a_reset_is_set_again() {
        prop::for_all(
            "a reset mode is set again – always after our own HDR switch, else within the budget – and given up only past it",
            0,
            sw_reset,
            |s| {
                let v = decide(s);
                let again = s.how == How::OwnSwitch || (s.retries < BUDGET && !(s.gave_up && matches!(s.how, How::Scan | How::Retry)));
                let expected = if again { Verdict::Reapply } else { Verdict::GiveUp };
                (v != expected).then(|| format!("expected {expected:?}, got {v:?}"))
            },
        );
    }

    // The other half of b52a232: a driver that resets the mode every time must not be fought for ever. Decisions are
    // carried out here the way the engine's check_mode does (re-applies are timed, `recent` counts them, waking and
    // unlocking clear the give-up, the notice goes through Notices). Over any session: no more than three re-applies
    // in any 60 s (our own HDR switch aside), nothing set again on the scan's or a retry's asking once it was given
    // up, and "Windows keeps resetting the resolution" said at most once per start of the game.
    #[test]
    fn prop_sw_reapplies_stay_in_budget() {
        // One step of a game's session: ms since the step before, what happened (0 a look at a reset desktop, 1 a
        // look at a desktop back in our mode, 2 the game was started again), and what made us look.
        let session = |g: &mut Gen| {
            g.list(1, 60, |x| {
                let ms = if x.one_in(4) { x.int(0, 70000) } else { x.int(0, 15000) };
                let what = x.pick(&[0, 0, 0, 0, 0, 0, 1, 2]);
                let how = x.pick(&[
                    How::Scan,
                    How::Scan,
                    How::Scan,
                    How::Retry,
                    How::DisplayChange,
                    How::DisplayChange,
                    How::Resume,
                    How::Session,
                    How::HdrVerify,
                    How::GameStart,
                    How::OwnSwitch,
                ]);
                (ms, what, how)
            })
        };
        prop::for_all(
            "over any session: at most three re-applies in any minute, none after giving up until something new happens, and that said once per start",
            0,
            session,
            |steps| {
                let (want, native) = (m(2368, 1332, 240), NATIVE);
                let mut at = Vec::new(); // Held::reapplied
                let mut done = Vec::new(); // every counted re-apply, never trimmed
                let mut notices = Notices::default();
                let (mut gave_up, mut stuck, mut said, mut now) = (false, false, 0, 0);
                for &(ms, what, how) in steps {
                    now += ms;
                    if what == 2 {
                        notices.launch("cs2");
                        said = 0;
                        continue;
                    }
                    if matches!(how, How::Resume | How::Session) {
                        gave_up = false;
                    }
                    if !matches!(how, How::Scan | How::Retry) {
                        stuck = false;
                    }
                    let s = Seen {
                        want: Some(want),
                        back: Some(native),
                        saved: Some(native),
                        current: Some(if what == 1 { want } else { native }),
                        game_running: true,
                        retries: recent(&mut at, now),
                        gave_up,
                        how,
                        ..Seen::default()
                    };
                    match decide(&s) {
                        Verdict::Keep => (gave_up, stuck) = (false, false),
                        Verdict::Reapply => {
                            if stuck {
                                return Some(format!(
                                    "given up, nothing new happened, and set again at {now} ms because the {how:?} asked"
                                ));
                            }
                            if how != How::OwnSwitch {
                                at.push(now);
                                done.push(now);
                            }
                        }
                        Verdict::GiveUp => {
                            (gave_up, stuck) = (true, true);
                            if notices.tell("cs2", "reset", "Windows keeps resetting the resolution") {
                                said += 1;
                                if said > 1 {
                                    return Some(format!("the give-up was said twice since the game was started, at {now} ms"));
                                }
                            }
                        }
                        v => return Some(format!("a reset under a running game got {v:?}")),
                    }
                }
                let budget = BUDGET as usize;
                done.windows(budget + 1)
                    .find(|w| w[budget] - w[0] < BUDGET_MS)
                    .map(|w| format!("{} re-applies within a minute: at {w:?} ms", budget + 1))
            },
        );
    }

    // A burst of display changes got a decision each, and the scan could set the mode in the middle of one (b52a232:
    // keep_mode_waits_out_a_burst). While Windows reported a change less than a second ago the scan decides nothing
    // at all; once it is quiet, how long ago the change was makes no difference to what is decided.
    #[test]
    fn prop_sw_scan_waits_out_a_burst() {
        prop::for_all(
            "the scan decides nothing within a second of a display change, and the same thing whenever it asks after that",
            0,
            |g| {
                let mut s = sw_seen(g);
                s.want = s.want.or_else(|| Some(sw_mode(g)));
                s.current = s.current.or_else(|| Some(sw_mode(g)));
                (s.game_running, s.paused, s.how) = (true, false, How::Scan);
                s
            },
            |s| {
                let v = decide(s);
                let quiet = s.since_change_ms < 0 || s.since_change_ms >= QUIET_MS;
                if !quiet {
                    return (v != Verdict::Wait).then(|| format!("decided {v:?} in the middle of a burst"));
                }
                if v == Verdict::Wait {
                    return Some("still waiting, though the display has been quiet".to_string());
                }
                let settled = decide(&Seen {
                    since_change_ms: -1,
                    ..s.clone()
                });
                (v != settled).then(|| format!("{v:?} this long after the change, {settled:?} when none was reported"))
            },
        );
    }

    // After a crash the mode to "go back" to was whatever display settings had saved – also when that was this app's
    // own temporary mode, which then stayed for good (b52a232). Whenever anything else is known – another saved
    // mode, the mode resolution.state recorded, or a panel signal of another size – the mode gone back to is never
    // ours; a saved mode that isn't ours always wins; and only with nothing else known is the saved mode returned as is.
    #[test]
    fn prop_sw_recovered_back_is_never_our_own() {
        prop::for_all(
            "after a crash the mode gone back to is never our own temporary one while any other is known",
            0,
            |g| {
                let ours = sw_mode(g);
                let (saved, recorded, pic) = (g.int(0, 3), g.int(0, 3), g.int(0, 3));
                let one = |g: &mut Gen, n| match n {
                    0 => None,
                    1 => Some(ours),
                    _ => Some(sw_other(g, ours)),
                };
                let saved = one(g, saved);
                let recorded = one(g, recorded);
                let picture = (pic != 0).then(|| {
                    let scaling = g.pick(&[1, 2, 3]);
                    let target = match pic {
                        1 => (ours.width, ours.height),
                        2 => (0, 0),
                        _ => (g.pick(&[2560, 3840, ours.width]), g.pick(&[1440, 2160])),
                    };
                    Picture {
                        source: (ours.width, ours.height),
                        target,
                        scaling,
                    }
                });
                (ours, saved, recorded, picture)
            },
            |&(ours, saved, recorded, picture)| {
                let (back, why) = recovered_back(ours, saved, recorded, picture);
                if why.is_empty() {
                    return Some("the log isn't told where the mode came from".to_string());
                }
                if saved.is_some_and(|s| s != ours) {
                    return (saved != back).then(|| format!("a saved mode that isn't ours didn't win: {}", mt(back)));
                }
                let from_record = recorded.is_some_and(|r| r != ours);
                let signal = picture.filter(|p| p.target.0 > 0 && p.target.1 > 0 && p.target != (ours.width, ours.height));
                if from_record {
                    return (recorded != back).then(|| format!("the recorded mode wasn't used: {}", mt(back)));
                }
                if let Some(p) = signal {
                    let used = back.is_some_and(|b| (b.width, b.height) == p.target && b.hz == ours.hz);
                    return (!used).then(|| format!("the panel's signal wasn't used: {}", mt(back)));
                }
                (back != saved).then(|| format!("nothing else is known, but the saved mode wasn't returned as it is: {}", mt(back)))
            },
        );
    }

    // The mode to go back to wasn't in resolution.state, so a crash while our temporary mode was the saved one had
    // nothing to recover from (b52a232). Whatever is written is read back the same, the mode to go back to
    // included, and an older version – which reads the first seven fields – still gets the same mode, scaling and area.
    #[test]
    fn prop_sw_state_keeps_the_mode_to_go_back_to() {
        prop::for_all(
            "resolution.state reads back as written, the mode to go back to included, and its first seven fields as before",
            0,
            |g| {
                let (size, area) = (g.pick(&SIZE_POOL), g.pick(&SIZE_POOL));
                let (stretched, back) = (g.one_in(3), !g.one_in(4));
                let gdi = format!(r"\\.\DISPLAY{}", g.int(1, 9));
                let id = if g.one_in(3) {
                    None
                } else {
                    Some(format!(r"\\?\DISPLAY#{}", g.text(&format!("{WORD}#&{{}}-"), 1, 30)))
                };
                let (hz, scaling_back) = (g.pick(&RATE_POOL), int(g, -1, 9));
                let (back_width, back_height) = if back { (int(g, 320, 7680), int(g, 200, 4320)) } else { (0, 0) };
                ModeState {
                    gdi,
                    id,
                    width: size.0,
                    height: size.1,
                    hz,
                    scaling_back,
                    area_width: if stretched { area.0 } else { 0 },
                    area_height: if stretched { area.1 } else { 0 },
                    back_width,
                    back_height,
                    back_hz: if back { g.pick(&RATE_POOL) } else { 0 },
                }
            },
            |s| {
                let text = format_mode_state(s);
                let Some(r) = parse_mode_state(&text) else {
                    return Some(format!("not read back: {text}"));
                };
                let seven = |r: &ModeState| (r.gdi.clone(), r.width, r.height, r.hz, r.scaling_back, r.area_width, r.area_height);
                if seven(&r) != seven(s) || r.id != s.id {
                    return Some(format!(
                        "the mode, scaling, area or Id changed on the way: {text} -> {}",
                        format_mode_state(&r)
                    ));
                }
                if r.back() != s.back() {
                    return Some(format!(
                        "the mode to go back to was {}, read back as {}: {text}",
                        mt(s.back()),
                        mt(r.back())
                    ));
                }
                let old = parse_mode_state(&text.split('|').take(7).collect::<Vec<_>>().join("|"));
                (old.as_ref().map(seven) != Some(seven(s))).then(|| format!("the first seven fields no longer say what they did: {text}"))
            },
        );
    }

    // A size reported at 239 Hz didn't count for 240, and a profile without @Hz got nothing instead of the highest
    // rate up to the desktop's (ccdc640). For any rates a size has: the wanted rate if it is there, else one Hz off
    // it, else – only when the profile names no rate – the highest that isn't above the desktop's, else none; and
    // never a rate the size doesn't have.
    #[test]
    fn prop_sw_rate_is_one_the_size_has() {
        prop::for_all(
            "the rate a size is switched at: the wanted one, else one Hz off, else (no @Hz) the highest up to the desktop's – never one it doesn't have",
            0,
            |g| {
                let wanted = g.pick(&[60, 144, 239, 240, 241, 165]);
                let explicit = g.bool();
                let desktop = g.pick(&[wanted, 60, 144, 240, 360]);
                (wanted, explicit, desktop, sw_rates(g))
            },
            |(wanted, explicit, desktop, rates)| {
                let (wanted, desktop) = (*wanted, *desktop);
                let hz = rate(wanted, *explicit, desktop, rates);
                if hz != 0 && !rates.contains(&hz) {
                    return Some(format!("chose {hz} Hz, which the size doesn't have"));
                }
                if rates.contains(&wanted) {
                    return (hz != wanted).then(|| format!("the wanted rate is there, but {hz} was chosen"));
                }
                if has_near(wanted, Some(rates)) {
                    return ((hz - wanted).abs() != 1).then(|| format!("one Hz off is there, but {hz} was chosen"));
                }
                if *explicit {
                    return (hz != 0).then(|| format!("the profile names {wanted} Hz, but {hz} was chosen"));
                }
                let highest = highest_up_to(desktop, Some(rates));
                (hz != highest).then(|| format!("expected the highest up to the desktop's, {highest}, got {hz}"))
            },
        );
    }

    // The same bug from the other side (ccdc640, and 4ead73a for the lists): 239 and 240 are one rate whichever of
    // the two is asked for. `near` finds a rate in itself, finds b from a exactly when it finds a from b, and that is
    // exactly when the two are at most one Hz apart.
    #[test]
    fn prop_sw_near_goes_both_ways() {
        prop::for_all(
            "one Hz off counts in both directions, two never do",
            0,
            |g| {
                let a = int(g, 24, 500);
                let b = if g.one_in(3) { int(g, 24, 500) } else { a + int(g, -3, 3) };
                (a, b)
            },
            |&(a, b)| {
                if near(a, &[a]) != a {
                    return Some(format!("{a} Hz isn't found in itself"));
                }
                let (ab, ba) = (near(a, &[b]), near(b, &[a]));
                let close = (a - b).abs() <= 1;
                if (ab > 0) != close {
                    return Some(format!("asked for {a}, has {b}: {ab}"));
                }
                if (ba > 0) != close {
                    return Some(format!("asked for {b}, has {a}: {ba}"));
                }
                (close && (ab != b || ba != a)).then(|| "found, but not the rate the size has".to_string())
            },
        );
    }

    #[derive(Debug)]
    struct Choice {
        area: Mode,
        stretch: Option<Mode>,
        wanted: i32,
        explicit: bool,
        desktop: i32,
        area_rates: Vec<i32>,
        /// None: the C#'s null list, no rates known.
        stretch_rates: Option<Vec<i32>>,
    }

    // A game started at the wrong size without a word: a stretched resolution missing at the rate skipped the whole
    // switch, though the plain area was there (ccdc640). For any sizes and rates the display has: nothing is
    // switched only if neither the stretch nor the area exists at an acceptable rate; the stretch is used whenever it
    // exists at the wanted rate (or one Hz off), else the plain area at that rate – the stretch is given up before the
    // rate; a lower rate only without @Hz, and then the highest either has up to the desktop's; and the mode chosen
    // is always one the display has.
    #[test]
    fn prop_sw_plan_takes_what_exists() {
        prop::for_all(
            "the plan is nothing only when neither stretch nor area exists at an acceptable rate, and never a mode the display doesn't have",
            0,
            |g| {
                let (a, s) = (g.pick(&SIZE_POOL), g.pick(&SIZE_POOL));
                let wanted = g.pick(&[60, 144, 239, 240, 165]);
                let stretch = g.bool() && s != a;
                let explicit = g.bool();
                let desktop = g.pick(&[wanted, wanted, 60, 144, 240, 360]);
                let area_rates = if g.one_in(8) { Vec::new() } else { sw_rates(g) };
                let stretch_rates = if g.one_in(10) { None } else { Some(sw_rates(g)) };
                Choice {
                    area: m(a.0, a.1, 0),
                    stretch: stretch.then_some(m(s.0, s.1, 0)),
                    wanted,
                    explicit,
                    desktop,
                    area_rates,
                    stretch_rates,
                }
            },
            |c| {
                let (wanted, desktop, explicit) = (c.wanted, c.desktop, c.explicit);
                let (a_rates, s_rates) = (Some(c.area_rates.as_slice()), c.stretch_rates.as_deref());
                let p = choose(
                    c.area,
                    c.stretch,
                    wanted,
                    explicit,
                    desktop,
                    (&c.area_rates, s_rates.unwrap_or(&[])),
                    "Game",
                );
                let s_near = c.stretch.is_some() && has_near(wanted, s_rates);
                let a_near = has_near(wanted, a_rates);
                let s_low = if c.stretch.is_none() || explicit { 0 } else { highest_up_to(desktop, s_rates) };
                let a_low = if explicit { 0 } else { highest_up_to(desktop, a_rates) };
                let possible = s_near || a_near || s_low > 0 || a_low > 0;

                if p.mode.is_none() != (p.kind == Kind::Nothing) {
                    return Some(format!("kind {:?} with mode {}", p.kind, mt(p.mode)));
                }
                let Some(mode) = p.mode else {
                    if possible {
                        return Some("nothing is switched, though something exists at an acceptable rate".to_string());
                    }
                    let told = p.area.is_none() && p.reason == Some("missing") && p.message.is_some();
                    return (!told).then(|| "nothing can be switched, and the user isn't told what to create".to_string());
                };
                if !possible {
                    return Some(format!("switches to {}, which can't exist", mt(p.mode)));
                }
                let has = |rates: Option<&[i32]>, hz: i32| rates.is_some_and(|r| r.contains(&hz));
                let stretched = p.area.is_some();
                if let Some(area) = p.area {
                    let Some(stretch) = c.stretch else {
                        return Some("stretched, though the profile has no stretch".to_string());
                    };
                    if (mode.width, mode.height) != (stretch.width, stretch.height) {
                        return Some(format!("stretched, but the desktop isn't at the stretch's size: {}", mt(p.mode)));
                    }
                    if (area.width, area.height, area.hz) != (c.area.width, c.area.height, mode.hz) {
                        return Some(format!("stretched over {}, not the area at the same rate", mt(p.area)));
                    }
                    if !has(s_rates, mode.hz) {
                        return Some(format!("the stretch doesn't exist at {} Hz", mode.hz));
                    }
                } else {
                    if (mode.width, mode.height) != (c.area.width, c.area.height) {
                        return Some(format!("1:1, but not at the area's size: {}", mt(p.mode)));
                    }
                    if !has(a_rates, mode.hz) {
                        return Some(format!("the area doesn't exist at {} Hz", mode.hz));
                    }
                }

                let at_rate = (mode.hz - wanted).abs() <= 1;
                if s_near && !(stretched && at_rate) {
                    return Some(format!("the stretch exists at the rate, but the plan is {:?} {}", p.kind, mt(p.mode)));
                }
                if !s_near && a_near && (stretched || !at_rate) {
                    return Some(format!(
                        "the area exists at the rate (the stretch doesn't), but the plan is {:?} {}",
                        p.kind,
                        mt(p.mode)
                    ));
                }
                let wanted_there = if stretched {
                    has(s_rates, wanted)
                } else {
                    !s_near && has(a_rates, wanted)
                };
                if wanted_there && mode.hz != wanted {
                    return Some(format!("the wanted rate is there, but {} was chosen", mode.hz));
                }
                if !at_rate {
                    if explicit {
                        return Some(format!("the profile names {wanted} Hz, but the plan is at {}", mode.hz));
                    }
                    if mode.hz > desktop {
                        return Some(format!("{} Hz is above the desktop's {desktop}", mode.hz));
                    }
                    if mode.hz != s_low.max(a_low) {
                        return Some(format!(
                            "not the highest rate either has up to the desktop's ({}): {}",
                            s_low.max(a_low),
                            mode.hz
                        ));
                    }
                    if stretched != (s_low >= a_low) {
                        return Some(
                            "at a lower rate the stretch is kept exactly when it has the higher or the same rate".to_string(),
                        );
                    }
                }

                let kind = if c.stretch.is_some() && !stretched {
                    Kind::NoStretch
                } else if mode.hz == wanted {
                    Kind::AsWanted
                } else if at_rate {
                    Kind::NearRate
                } else {
                    Kind::OtherRate
                };
                if p.kind != kind {
                    return Some(format!("expected kind {kind:?}, got {:?}", p.kind));
                }
                let told = matches!(kind, Kind::NoStretch | Kind::OtherRate);
                if told != p.message.is_some() || told != p.reason.is_some() {
                    let how = if told { " isn't said" } else { " is said, though there is nothing to say" };
                    return Some(format!("{kind:?}{how}"));
                }
                p.why.is_empty().then(|| "nothing for the log".to_string())
            },
        );
    }

    // RestoreScaling took a setting it couldn't read for one the user had changed, and forgot the value to put back
    // (ccdc640); only a No scaling this app set is put back, a change by the user is kept, and the setting is only
    // written while the desktop is at its saved mode, because the driver saves the current mode with it (4be2b60).
    #[test]
    fn prop_sw_scaling_is_put_back_only_when_ours() {
        prop::for_all(
            "the scaling to put back is never forgotten over an unreadable setting, and only written at the saved mode over our own No scaling",
            0,
            |g| (int(g, -2, 8), int(g, -2, 8), g.bool()),
            |&(now, back, at_saved)| {
                let r = restore_scaling(now, back, at_saved);
                if back < 0 {
                    return (r != Restore::Nothing).then(|| format!("nothing of ours to put back, but {r:?}"));
                }
                if r == Restore::Nothing {
                    return Some("a setting to put back was forgotten".to_string());
                }
                if now < 0 {
                    return (r != Restore::Unreadable).then(|| format!("the setting can't be read, but {r:?}"));
                }
                if now != nvidia::NO_SCALING {
                    return (r != Restore::UserChanged).then(|| format!("the user changed it, but {r:?}"));
                }
                let expected = if at_saved { Restore::PutBack } else { Restore::Defer };
                (r != expected).then(|| format!("still our No scaling, at_saved={at_saved}, but {r:?}"))
            },
        );
    }

    // What was set wasn't checked: a driver that said yes and kept Full screen left the app with a setting to "put
    // back" and nothing said (ccdc640). The app only has a setting to put back when No scaling really is there – or
    // the driver took it and it can't be read – and it says so exactly when it isn't.
    #[test]
    fn prop_sw_scaling_read_back_decides() {
        prop::for_all(
            "No scaling counts as taken only if it reads back as centring (or can't be read after a yes); otherwise the user is told",
            0,
            |g| (g.bool(), int(g, -2, 8)),
            |&(set, after)| {
                let t = took(set, after);
                let ours = if after >= 0 { nvidia::centres(after) } else { set };
                if changed(t) != ours {
                    let why = if ours {
                        ": nothing to put back, though the setting is ours"
                    } else {
                        ": a setting to put back, though ours isn't there"
                    };
                    return Some(format!("{t:?}{why}"));
                }
                let why = if ours { " is said, though it worked" } else { " isn't said" };
                (scaling_hint(t).is_none() != ours).then(|| format!("{t:?}{why}"))
            },
        );
    }

    const SCREENS: [&str; 4] = [r"\\.\DISPLAY1", r"\\.\DISPLAY2", r"\\.\DISPLAY3", r"\\.\DISPLAY4"];

    // The mode stayed on the screen it was first set on when the game's window was elsewhere (4feec3b). The looks
    // are counted here as the engine's follow_mode_screen counts them. For any path a window takes: the mode follows
    // once the window has been on another connected screen for two looks in a row, and only then – never after a
    // single look, never to a screen that isn't connected – and at most three times per start of the game.
    #[test]
    fn prop_sw_mode_follows_its_window() {
        prop::for_all(
            "the mode follows its game's window after two looks on another connected screen, never after one, never to an unplugged one, three times at most",
            0,
            |g| {
                let connected: Vec<String> = SCREENS.iter().filter(|_| g.bool()).map(|s| s.to_string()).collect();
                let path = g.list(1, 50, |x| {
                    if x.one_in(6) {
                        None
                    } else if x.one_in(3) {
                        Some(x.pick(&SCREENS))
                    } else {
                        Some(x.pick(&SCREENS[..2]))
                    }
                });
                (connected, path)
            },
            |(connected, path)| {
                let mut held = SCREENS[0];
                let (mut following, mut before): (Option<&str>, Option<&str>) = (None, None);
                let (mut scans, mut moves) = (0, 0);
                for (i, &on) in path.iter().enumerate() {
                    let look = i + 1;
                    let previous = before;
                    before = on;
                    let Some(on) = on.filter(|&on| on != held) else {
                        if move_mode(Some(held), on, connected, 9, 0) != Move::Stay {
                            return Some(format!(
                                "look {look}: the window is where the mode is (or nowhere), and it doesn't stay"
                            ));
                        }
                        (following, scans) = (None, 0);
                        continue;
                    };
                    if following == Some(on) {
                        scans += 1;
                    } else {
                        (following, scans) = (Some(on), 1);
                    }
                    let v = move_mode(Some(held), Some(on), connected, scans, moves);
                    let there = connected.iter().any(|c| c == on);
                    let due = there && previous == Some(on);
                    if v == Move::Go {
                        if !there {
                            return Some(format!("look {look}: moved to {on}, which isn't connected"));
                        }
                        if previous != Some(on) {
                            return Some(format!("look {look}: moved after a single look at {on}"));
                        }
                        moves += 1;
                        if moves > MOVES {
                            return Some(format!("look {look}: moved a {moves}th time since the game started"));
                        }
                        held = on;
                        (following, scans) = (None, 0);
                        before = None; // the count starts again: the next move needs two new looks
                    } else if due && moves < MOVES && scans >= 2 {
                        return Some(format!("look {look}: on {on} for two looks, but the mode {v:?}s on {held}"));
                    } else if due && moves >= MOVES && v != Move::Spent {
                        return Some(format!("look {look}: the moves are spent, but {v:?}"));
                    }
                }
                None
            },
        );
    }

    // ---- what the game's page shows of the switch (the UI's side of it) ----

    #[test]
    fn game_page_shows_the_games_problem() {
        use crate::ui::games::{setup_hint, GameInfo};
        let s = GameInfo {
            exe: "valorant".to_string(),
            name: "VALORANT".to_string(),
            hdr: true,
            area: Some(AREA_SIZE),
            stretch: Some(STRETCH_SIZE),
            ..GameInfo::default()
        };
        // The notice the switch itself gives when the stretch is missing.
        let p = choose(AREA_SIZE, Some(STRETCH_SIZE), 240, false, 240, (&[240], &[60]), &s.name);
        let problem = p.message.unwrap();
        assert_eq!(
            "1776 × 1332 at 240 Hz doesn't exist yet: playing at 2368 × 1332 without the stretch.",
            problem
        );
        assert_eq!(
            Some(&problem),
            setup_hint(&s, None, true, false, 240, Some(&problem)).as_ref(),
            "the game's own latest problem, though it doesn't name the game"
        );
        assert_eq!(
            Some(&problem),
            setup_hint(&s, Some("VALORANT started."), true, true, 240, Some(&problem)).as_ref(),
            "before a general notice"
        );
        assert!(
            setup_hint(&s, None, true, false, 240, None).is_some_and(|h| h.starts_with("Create 1776 × 1332")),
            "none: what to create, as before"
        );
        assert_eq!(
            None,
            setup_hint(&s, None, true, true, 240, Some("")),
            "none and nothing missing: no bar"
        );
        let failed = stretch_failed_text(STRETCH_SIZE, AREA_SIZE);
        assert_eq!(
            Some(&failed),
            setup_hint(&s, None, true, true, 240, Some(&failed)).as_ref(),
            "a stretch the driver didn't take, though both sizes exist"
        );
    }

    // A size the display has at 239 Hz was missing from the list of a game switched at 240, while the switch itself
    // would have taken it; and a stretch larger than its area could be offered. A size is listed once; it can be
    // picked exactly when `near` (the switch's own test) finds it, at a rate the display really has, the exact one if
    // there; the others come after, with no rate and every rate they exist at; nothing beyond the panel, or the area
    // for a stretch, is listed; and the order the display reports its modes in makes no difference.
    #[test]
    fn prop_sw_size_list_agrees_with_the_switch() {
        use crate::ui::sizes::{size_rows, SizeRow};
        let shown = |rows: &[SizeRow]| -> String {
            rows.iter()
                .map(|r| {
                    format!(
                        "{}x{}@{}:{}",
                        r.mode.width,
                        r.mode.height,
                        r.mode.hz,
                        r.only.as_deref().unwrap_or("-")
                    )
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        prop::for_all(
            "a size is listed once, can be picked exactly when the switch would find it (the rate or one Hz off), and always fits inside the panel or the area",
            0,
            |g| {
                let hz = g.pick(&[60, 144, 240, 239, 240, 0]);
                // C#'s null entries are left out: a Rust list of modes has none.
                let all = g.list(0, 40, |x| {
                    let (w, h) = x.pick(&SIZE_POOL);
                    let w = if x.one_in(30) { 0 } else { w };
                    let rate = if x.one_in(20) {
                        0
                    } else if x.bool() {
                        x.pick(&RATE_POOL)
                    } else {
                        hz + int(x, -2, 2)
                    };
                    m(w, h, rate)
                });
                let ((fw, fh), (aw, ah), stretch) = (g.pick(&SIZE_POOL), g.pick(&SIZE_POOL), g.bool());
                let full = (!(stretch && g.bool())).then(|| m(fw, fh, hz));
                (all, hz, full, stretch.then(|| m(aw, ah, 0)))
            },
            |(all, hz, full, area)| {
                let (hz, rows) = (*hz, size_rows(all, *hz, *full, *area));
                let limit = area.or(*full).unwrap();
                // What should be there, worked out separately: each size inside the limit, with its rates.
                let mut rates: BTreeMap<(i32, i32), Vec<i32>> = BTreeMap::new();
                for x in all.iter().filter(|x| x.width > 0 && x.height > 0 && x.hz > 0) {
                    if x.width > limit.width || x.height > limit.height || (x.width, x.height) == (limit.width, limit.height) {
                        continue;
                    }
                    rates.entry((x.width, x.height)).or_default().push(x.hz);
                }
                let (mut seen, mut greyed) = (HashSet::new(), false);
                for r in &rows {
                    let key = (r.mode.width, r.mode.height);
                    let name = format!("{}x{}", key.0, key.1);
                    if !seen.insert(key) {
                        return Some(format!("{name} is listed twice"));
                    }
                    let Some(has) = rates.get(&key) else {
                        return Some(format!("{name} is listed, but doesn't fit inside {} or the display doesn't have it", mt(Some(limit))));
                    };
                    let switchable = hz > 0 && near(hz, has) > 0;
                    let one_off = has.iter().any(|&x| (x - hz).abs() <= 1);
                    if hz > 0 && switchable != one_off {
                        return Some(format!("{name}: the switch's own test disagrees with one Hz off"));
                    }
                    if switchable != r.only.is_none() {
                        return Some(if switchable {
                            format!("{name} exists at the rate or one Hz off, but can't be picked")
                        } else {
                            format!("{name} doesn't exist at the rate, but can be picked")
                        });
                    }
                    match &r.only {
                        None if greyed => return Some(format!("{name} can be picked, but comes after a size that can't")),
                        None if !has.contains(&r.mode.hz) => {
                            return Some(format!("{name} is offered at {} Hz, which the display doesn't have it at", r.mode.hz))
                        }
                        None if has.contains(&hz) && r.mode.hz != hz => {
                            return Some(format!("{name} exists at {hz} Hz, but is offered at {}", r.mode.hz))
                        }
                        None => {}
                        Some(only) => {
                            greyed = true;
                            if r.mode.hz != 0 {
                                return Some(format!("{name} can't be picked, but carries a rate"));
                            }
                            if let Some(rate) = has.iter().find(|x| !only.contains(&x.to_string())) {
                                return Some(format!("{name} doesn't say it exists at {rate} Hz: {only}"));
                            }
                        }
                    }
                }
                if let Some((w, h)) = rates.keys().find(|k| !seen.contains(*k)) {
                    return Some(format!("{w}x{h} fits and the display has it, but it isn't listed"));
                }
                let reversed: Vec<Mode> = all.iter().rev().copied().collect();
                let again = size_rows(&reversed, hz, *full, *area);
                (shown(&again) != shown(&rows)).then(|| {
                    format!("the same modes in another order give another list: {} / {}", shown(&rows), shown(&again))
                })
            },
        );
    }
}
