//! The panel's decisions that need no window: which monitor it stays on and where it sits there, how many list rows
//! and how much of a tab's body fit above the taskbar, what Enter and Space do after the mouse took over or while
//! held, how far the wheel and a touchpad scroll, the way back out of a view, and which file the pencil opens.

use crate::contract::AppInfo;

/// The monitor the flyout uses: the one it opened on while that one is still there, else the one under the mouse.
pub fn flyout_screen<'a>(opened_on: Option<&'a str>, present: &[String], under_mouse: &'a str) -> &'a str {
    opened_on.filter(|on| present.iter().any(|p| p == on)).unwrap_or(under_mouse)
}

/// A rectangle on the desktop, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }
}

/// Where a panel this size (width, height) sits on a monitor: in the corner by the taskbar, margin in, and the
/// offset it slides in from (towards the taskbar). The taskbar is wherever the working area stops short of the
/// monitor's bounds. Both as (x, y).
pub fn flyout_corner(work: Rect, bounds: Rect, size: (i32, i32), margin: i32, slide: i32) -> ((i32, i32), (i32, i32)) {
    let (mut x, mut y) = (work.right() - margin - size.0, work.bottom() - margin - size.1);
    let mut slide_from = (0, slide); // taskbar at the bottom
    if work.y > bounds.y {
        y = work.y + margin; // at the top
        slide_from = (0, -slide);
    } else if work.x > bounds.x {
        x = work.x + margin;
        slide_from = (-slide, 0);
    } else if work.right() < bounds.right() {
        slide_from = (slide, 0);
    }
    ((x, y), slide_from)
}

/// How many list rows the flyout shows: up to five, but only as many as fit in the working area's height with the
/// rest of the panel (fixed_h: everything but the rows) and the margin above and below it. Never fewer than one:
/// the list scrolls. All in pixels, at the monitor's scale.
pub fn flyout_rows(work_area_h: i32, margin: i32, fixed_h: i32, row_h: i32, count: i32) -> i32 {
    let fit = if row_h > 0 {
        (work_area_h - 2 * margin - fixed_h) / row_h
    } else {
        1
    };
    count.min(5).min(fit).max(1)
}

/// How tall the scrolling body of the Live and Settings tabs is: all of its content when it fits in the working
/// area with the rest of the panel (fixed_h) and the margin above and below, else what fits (it then scrolls), but
/// never less than one card row (min_h). In pixels, at the monitor's scale.
pub fn flyout_body(work_area_h: i32, margin: i32, fixed_h: i32, content_h: i32, min_h: i32) -> i32 {
    let fit = work_area_h - 2 * margin - fixed_h;
    content_h.min(min_h).max(content_h.min(fit))
}

/// The Games tab's height without its list rows, in pixels at scale k: the tab bar (or a view's back header), the
/// gap above the list, the search box above the library's list (search), below it a view's note (sub_view) or a
/// small gap, and the footer bar.
pub fn games_fixed(k: f32, sub_view: bool, search: bool) -> i32 {
    // Why ties to even: the flyout's lengths are rounded with .NET's Math.Round.
    let s = |v: f64| (v * f64::from(k)).round_ties_even() as i32;
    s(48.0) + s(4.0) + if search { s(40.0) } else { 0 } + if sub_view { s(52.0) } else { s(4.0) } + s(8.0) + s(48.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlyoutKey {
    Nothing,
    Ring,
    Click,
}

/// What Enter or Space does. A held key (auto-repeat) does nothing; with the ring hidden (the mouse took over) the
/// first press only shows where the keyboard is; then it clicks.
pub fn flyout_key_action(ring_shown: bool, repeat: bool, has_focus: bool) -> FlyoutKey {
    match (repeat || !has_focus, ring_shown) {
        (true, _) => FlyoutKey::Nothing,
        (false, true) => FlyoutKey::Click,
        (false, false) => FlyoutKey::Ring,
    }
}

/// How far one wheel notch (120) scrolls the list, in pixels: half a row for each line of Windows' "lines to
/// scroll" setting (3, the default: one and a half rows), never more than the list less a row, so a notch always
/// leaves a row of what was in view. "One screen at a time" (-1) scrolls that much; 0 doesn't scroll.
pub fn wheel_step(lines: i32, row_h: i32, visible_rows: i32) -> i32 {
    let page = (visible_rows - 1).max(1) * row_h;
    match lines {
        0 => 0,
        ..0 => page,
        _ => page.min((lines * row_h / 2).max(1)),
    }
}

/// The pixels a wheel delta scrolls (positive: towards the top), step per 120. What doesn't make a whole pixel
/// stays in carry for the next delta, so many small touchpad deltas move exactly as far as one notch.
pub fn wheel_pixels(carry: &mut i32, delta: i32, step: i32) -> i32 {
    let total = i64::from(*carry) + i64::from(delta) * i64::from(step);
    let px = total / 120;
    *carry = (total - px * 120) as i32;
    px as i32
}

/// The file the flyout's pencil opens: the one behind what it shows. view: games (the library) and add (the
/// programs to add): games.txt; game (a game's page): resolutions.txt, or brightness.txt while its SDR brightness
/// card is open (bright_open); res and stretch (the lists opened from the page): resolutions.txt.
pub fn flyout_file<'a>(app: &'a AppInfo, view: &str, bright_open: bool) -> &'a str {
    match view {
        "game" if bright_open => &app.brightness_file,
        "game" | "res" | "stretch" => &app.resolutions_file,
        _ => &app.games_file,
    }
}

/// The way back through the flyout's views: for each open one, the control that opened it and where the list below
/// was scrolled.
#[derive(Default)]
pub struct FlyoutTrail {
    steps: Vec<(String, f64)>,
}

impl FlyoutTrail {
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.steps.len()
    }

    pub fn clear(&mut self) {
        self.steps.clear();
    }

    pub fn push(&mut self, from: &str, scroll: f64) {
        self.steps.push((from.to_string(), scroll));
    }

    /// Back to this many open views (one level or several at once): where the outermost one closed was entered
    /// from, and how far the list under it was scrolled. None: nothing that deep is open.
    pub fn pop(&mut self, depth: i32) -> Option<(String, f64)> {
        let depth = depth.max(0) as usize;
        self.steps.drain(depth.min(self.steps.len())..).next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop::{for_all, Gen};

    fn file_name(path: &str) -> &str {
        path.rsplit('\\').next().unwrap_or(path)
    }

    fn files() -> AppInfo {
        AppInfo {
            games_file: r"C:\Data\games.txt".to_string(),
            resolutions_file: r"C:\Data\resolutions.txt".to_string(),
            brightness_file: r"C:\Data\brightness.txt".to_string(),
            ..AppInfo::default()
        }
    }

    /// The flyout's S(): a length at scale k, rounded as the flyout rounds it.
    fn px(v: f64, k: f64) -> i32 {
        (v * k).round_ties_even() as i32
    }

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect { x, y, width, height }
    }

    fn monitors(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    // ---- the flyout ----

    #[test]
    fn flyout_stays_on_its_monitor() {
        let (one, two) = (r"\\.\DISPLAY1", r"\\.\DISPLAY2");
        let both = monitors(&[one, two]);
        assert_eq!(
            one,
            flyout_screen(Some(one), &both, two),
            "the mouse on another monitor doesn't move it"
        );
        assert_eq!(
            two,
            flyout_screen(Some(one), &monitors(&[two]), two),
            "its monitor unplugged: the one under the mouse"
        );
        assert_eq!(two, flyout_screen(None, &both, two), "not opened yet: the one under the mouse");
    }

    #[test]
    fn flyout_corner_by_the_taskbar() {
        let size = (376, 600);
        let (p, slide) = flyout_corner(rect(0, 0, 1920, 1032), rect(0, 0, 1920, 1080), size, 12, 24);
        assert_eq!((1920 - 12 - 376, 1032 - 12 - 600), p, "taskbar at the bottom: bottom right");
        assert_eq!((0, 24), slide, "slides up from the taskbar");
        let (p, _) = flyout_corner(rect(1920, 0, 2560, 1392), rect(1920, 0, 2560, 1440), size, 18, 36);
        assert_eq!(
            (1920 + 2560 - 18 - 376, 1392 - 18 - 600),
            p,
            "on the second monitor: in that monitor's corner"
        );
        let (p, slide) = flyout_corner(rect(0, 48, 1920, 1032), rect(0, 0, 1920, 1080), size, 12, 24);
        assert_eq!((1920 - 12 - 376, 48 + 12), p, "taskbar at the top: top right");
        assert_eq!((0, -24), slide, "slides down from it");
        let (p, slide) = flyout_corner(rect(62, 0, 1858, 1080), rect(0, 0, 1920, 1080), size, 12, 24);
        assert_eq!((62 + 12, 1080 - 12 - 600), p, "taskbar on the left: bottom left");
        assert_eq!((-24, 0), slide, "slides in from the left");
    }

    /// The rows the Games tab shows on a monitor of this height at scale k, taskbar 48 px (at 100 %) tall.
    fn rows_on(screen_h: i32, k: f64, choosing: bool, count: i32) -> i32 {
        let work_area = screen_h - px(48.0, k);
        let fixed_h = games_fixed(k as f32, choosing, !choosing);
        let rows = flyout_rows(work_area, px(12.0, k), fixed_h, px(44.0, k), count);
        if rows > 1 {
            assert!(
                fixed_h + rows * px(44.0, k) <= work_area - 2 * px(12.0, k),
                "fits above the taskbar at {} % on {screen_h}p",
                k * 100.0
            );
        }
        rows
    }

    #[test]
    fn flyout_rows_fit_the_working_area() {
        // The parts around the list, as the flyout lays them out: tab bar 48, 4 above the list, the library's
        // search box and the gap under it 40, a view's note 52 (else 4), 8, the footer bar 48. The status card and
        // the settings rows live in their own tabs now.
        assert_eq!(
            152,
            games_fixed(1.0, false, true),
            "the library's frame at 100 % (U3: with the search box)"
        );
        assert_eq!(112, games_fixed(1.0, false, false), "the programs to add, at 100 %");
        assert_eq!(160, games_fixed(1.0, true, false), "a game's resolution list's frame at 100 %");
        assert_eq!(320, games_fixed(2.0, true, false), "… at 200 %");
        // A game's resolution list (the tallest list), 20 resolutions. Before U1: 5, 5, 3, 1; U1: 5, 4, 1, 1.
        assert_eq!(5, rows_on(1080, 1.00, true, 20), "1080p at 100 %: five rows");
        assert_eq!(5, rows_on(1080, 1.50, true, 20), "1080p at 150 %: five rows (U1: four)");
        assert_eq!(5, rows_on(1080, 1.75, true, 20), "1080p at 175 %: five rows (U1: one)");
        assert_eq!(5, rows_on(1080, 2.00, true, 20), "1080p at 200 %: five rows (U1: one)");
        assert_eq!(5, rows_on(1440, 1.75, true, 20), "1440p at 175 %: five rows");
        assert_eq!(5, rows_on(1440, 2.00, true, 20), "1440p at 200 %: five rows (U1: four)");
        assert_eq!(2, rows_on(720, 2.00, true, 20), "720p at 200 %: two rows, the list scrolls");
        // The library, search box included. Before U1: 4 at 175 %, 2 at 200 %; U1: 3 and 1.
        assert_eq!(5, rows_on(1080, 1.50, false, 20), "games at 1080p 150 %: five rows");
        assert_eq!(5, rows_on(1080, 1.75, false, 20), "games at 1080p 175 %: five rows (U1: three)");
        assert_eq!(5, rows_on(1080, 2.00, false, 20), "games at 1080p 200 %: five rows (U1: one)");
        assert_eq!(
            3,
            rows_on(720, 2.00, false, 20),
            "games at 720p 200 %: three rows, the list scrolls"
        );
        // Never more than the list has, never fewer than one.
        assert_eq!(2, rows_on(1080, 1.00, false, 2), "two games: two rows");
        assert_eq!(1, rows_on(1080, 1.00, false, 0), "no games: one row for the message");
        assert_eq!(1, flyout_rows(300, 12, 800, 44, 20), "nothing fits: still one row");
        assert_eq!(
            1,
            flyout_rows(1032, 12, 152, 0, 20),
            "rows of no height: one, and no division by nothing"
        );
    }

    /// Live's height outside its scrolling body at scale k, as the flyout lays it out: tab bar 48, the status
    /// (title 28, line 16) and 8 below it, then 8 and the update's footer bar (52) – or, without an update, the
    /// 12 px margin.
    fn live_fixed(k: f64, update: bool) -> i32 {
        px(48.0, k) + px(28.0, k) + px(16.0, k) + px(8.0, k) + if update { px(8.0, k) + px(52.0, k) } else { px(12.0, k) }
    }

    #[test]
    fn flyout_live_and_settings_scroll_when_too_tall() {
        // Live's body: five layer rows, 8, the recording card, 4 below: 52 × 6 + 12 at 100 %.
        let (body1, body2) = (6 * 52 + 12, 6 * 104 + 24);
        assert_eq!(
            body1,
            flyout_body(1032, 12, live_fixed(1.0, true), body1, 52),
            "1080p at 100 %: all of it"
        );
        let body15 = 6 * 78 + 18;
        assert_eq!(
            body15,
            flyout_body(1080 - 72, 18, live_fixed(1.5, true), body15, 78),
            "1080p at 150 % with an update: all of it"
        );
        let shown = flyout_body(1080 - 96, 24, live_fixed(2.0, true), body2, 104);
        assert!(shown < body2, "1080p at 200 % with an update: the body scrolls");
        assert_eq!(984 - 48 - live_fixed(2.0, true), shown, "… and fills the working area");
        assert_eq!(104, flyout_body(500, 24, 600, body2, 104), "nothing fits: still one row");
        assert_eq!(40, flyout_body(500, 24, 600, 40, 104), "never more than there is");
    }

    #[test]
    fn flyout_enter_after_the_mouse() {
        assert_eq!(FlyoutKey::Click, flyout_key_action(true, false, true), "ring shown: Enter presses");
        assert_eq!(
            FlyoutKey::Ring,
            flyout_key_action(false, false, true),
            "the mouse hid the ring (Tab to Exit, then the mouse): Enter only shows it"
        );
        assert_eq!(
            FlyoutKey::Nothing,
            flyout_key_action(true, true, true),
            "held down: the repeats press nothing"
        );
        assert_eq!(
            FlyoutKey::Nothing,
            flyout_key_action(false, true, true),
            "held down with the ring hidden: nothing"
        );
        assert_eq!(
            FlyoutKey::Nothing,
            flyout_key_action(true, false, false),
            "nothing focused: nothing"
        );
        // Held Space on a game's switch: the first press flips it, every repeat after it does nothing.
        let flips = [false, true, true, true, true]
            .into_iter()
            .filter(|&held| flyout_key_action(true, held, true) == FlyoutKey::Click)
            .count();
        assert_eq!(1, flips, "a held key flips a switch once");
    }

    #[test]
    fn flyout_wheel_step() {
        assert_eq!(66, wheel_step(3, 44, 5), "Windows' default (3 lines): one and a half rows a notch");
        assert_eq!(22, wheel_step(1, 44, 5), "1 line: half a row");
        assert_eq!(176, wheel_step(20, 44, 5), "many lines: the list less a row");
        assert_eq!(176, wheel_step(-1, 44, 5), "one screen at a time: the list less a row");
        assert_eq!(44, wheel_step(3, 44, 1), "a one-row list: a row");
        assert_eq!(0, wheel_step(0, 44, 5), "scrolling turned off: nothing");
    }

    fn wheel(step: i32, deltas: &[i32]) -> i32 {
        let mut carry = 0;
        deltas.iter().map(|&d| wheel_pixels(&mut carry, d, step)).sum()
    }

    #[test]
    fn flyout_touchpad_scrolls_like_a_notch() {
        let notch = wheel(66, &[120]);
        assert_eq!(66, notch, "one notch");
        assert_eq!(
            notch,
            wheel(66, &[10, 20, 30, 60]),
            "touchpad deltas that add up to 120 scroll as far as a notch"
        );
        assert_eq!(notch, wheel(66, &[1; 120]), "120 deltas of 1: the same");
        assert_eq!(notch, wheel(66, &[7, 13, 29, 31, 40]), "uneven deltas: the same");
        assert_eq!(-2 * notch, wheel(66, &[-15, -45, -60, -30, -90]), "two notches down, in pieces");
        assert_eq!(0, wheel(66, &[30, -30, 60, -60]), "back and forth: back where it was");
        assert_eq!(
            wheel(66, &[120, 120, 120]),
            wheel(66, &[25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 10]),
            "three notches' worth"
        );
    }

    #[test]
    fn flyout_back_restores_the_row() {
        let step = |from: &str, at: f64| Some((from.to_string(), at));
        let mut trail = FlyoutTrail::default();
        trail.push("row:doom", 132.0); // a game's row, scrolled down to: into its page
        trail.push("card:stretch", 210.0); // its Stretch card, the page scrolled: into the stretch list
        assert_eq!(
            step("card:stretch", 210.0),
            trail.pop(1),
            "back from the stretch list: on the Stretch card again, the page scrolled as it was"
        );
        assert_eq!(
            step("row:doom", 132.0),
            trail.pop(0),
            "back from the page: on the game's row again, the library scrolled where it was"
        );
        assert_eq!(None, trail.pop(0), "nothing more to go back to");

        trail.push("row:doom", 132.0);
        trail.push("seg:more", 96.0); // More… under the area: into the resolutions
        assert_eq!(
            step("seg:more", 96.0),
            trail.pop(1),
            "a size picked: back to the page, not the library; on More… again, the page where it was"
        );
        assert_eq!(1, trail.count(), "the page's own step stays, for its back button");
        trail.push("card:stretch", 0.0);
        assert_eq!(step("row:doom", 132.0), trail.pop(-3), "a depth below nothing: all the way back");
        trail.push("row:doom", 1.0);
        trail.clear();
        assert_eq!((0, None), (trail.count(), trail.pop(0)), "cleared: nothing open");
    }

    #[test]
    fn flyout_pencil_file() {
        let app = files();
        let file = |view, bright_open| file_name(flyout_file(&app, view, bright_open));
        assert_eq!("games.txt", file("games", false), "the library: games.txt");
        assert_eq!("games.txt", file("add", false), "the programs to add: games.txt");
        assert_eq!("resolutions.txt", file("game", false), "a game's page: resolutions.txt");
        assert_eq!(
            "brightness.txt",
            file("game", true),
            "… with its SDR brightness card open: brightness.txt"
        );
        assert_eq!("resolutions.txt", file("res", false), "the area's resolutions: resolutions.txt");
        assert_eq!("resolutions.txt", file("stretch", false), "the stretch list: resolutions.txt");
    }

    // ---- the property checks ----

    const SCALES: [f64; 9] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0, 3.5];

    const MONITORS: [&str; 5] = [r"\\.\DISPLAY1", r"\\.\DISPLAY2", r"\\.\DISPLAY3", r"\\.\DISPLAY4", r"\\.\DISPLAY5"];

    // The flyout asked for the mouse's monitor on every rebuild and every frame, so moving the mouse to another
    // monitor while it was open carried it there. It keeps the monitor it opened on until it closes (54e813c).
    #[test]
    fn prop_ui_flyout_keeps_its_monitor() {
        for_all(
            "an open flyout stays on the monitor it opened on, wherever the mouse goes",
            0,
            |g| {
                let mut present = g.shuffle(monitors(&MONITORS));
                present.truncate(g.int(1, MONITORS.len() as i64) as usize);
                let opened = g.pick(&present);
                let mouse = g.list(1, 12, |x| x.pick(&present));
                (opened, present, mouse)
            },
            |(opened, present, mouse)| {
                // Opening: nothing kept yet, so it opens under the mouse.
                if flyout_screen(None, present, opened) != opened {
                    return Some("it didn't open under the mouse".to_string());
                }
                let mut on = opened.as_str();
                for mouse in mouse {
                    on = flyout_screen(Some(on), present, mouse);
                    if on != opened {
                        return Some(format!("moved to {on} with the mouse on {mouse}"));
                    }
                }
                None
            },
        );

        for_all(
            "a flyout whose monitor was unplugged goes to the one under the mouse, which is always one that is there",
            0,
            |g| {
                let mut present = g.shuffle(monitors(&MONITORS));
                let opened = present.remove(0);
                present.truncate(g.int(1, present.len() as i64) as usize);
                let mouse = g.list(1, 6, |x| x.pick(&present));
                (opened, present, mouse)
            },
            |(opened, present, mouse)| {
                mouse
                    .iter()
                    .find(|m| flyout_screen(Some(opened), present, m) != m.as_str())
                    .map(|m| format!("not the mouse's monitor {m}"))
            },
        );
    }

    #[derive(Debug)]
    struct Panel {
        k: f64,
        bounds: Rect,
        work: Rect,
        edge: i64, // the taskbar: 0 bottom, 1 top, 2 left, 3 right, 4 none (hidden)
        sub_view: bool,
        search: bool,
        extra: i32, // more above the rows than the frame: an update bar, a notice
        count: i32,
    }

    fn any_panel(g: &mut Gen) -> Panel {
        let (k, edge, sub_view) = (g.pick(&SCALES), g.int(0, 4), g.bool());
        let count = if g.one_in(8) { 0 } else { g.int(1, 30) as i32 };
        let search = !sub_view && g.bool();
        let extra = if g.one_in(3) { px(g.pick(&[52.0, 60.0, 112.0]), k) } else { 0 };
        let bar = px(g.pick(&[40.0, 48.0, 62.0]), k);
        // Wide enough for the panel beside a taskbar; any height from a small laptop's up.
        let (w, h) = (g.int((px(372.0 + 24.0, k) + bar).into(), 5120) as i32, g.int(480, 2880) as i32);
        let bounds = rect(g.pick(&[0, 0, -w, 1920, 2560]), g.pick(&[0, 0, -h, 1080]), w, h);
        let mut work = bounds;
        match edge {
            0 => work.height -= bar,
            1 => {
                work.y += bar;
                work.height -= bar;
            }
            2 => {
                work.x += bar;
                work.width -= bar;
            }
            3 => work.width -= bar,
            _ => {}
        }
        Panel {
            k,
            bounds,
            work,
            edge,
            sub_view,
            search,
            extra,
            count,
        }
    }

    // The flyout always showed five list rows, which ran off the top of a 1080p screen at 175 % (and at 150 % with
    // an update button and a notice). The rows are as many as fit in the working area, at most five, at least one,
    // and the panel sits in the corner by the taskbar, inside the working area (54e813c).
    #[test]
    fn prop_ui_flyout_rows_fit_the_working_area() {
        for_all(
            "the list shows as many rows as fit above the taskbar, at most five and at least one, and the panel lies inside the working area",
            0,
            any_panel,
            |c| {
                let (margin, row_h) = (px(12.0, c.k), px(44.0, c.k));
                let fixed_h = games_fixed(c.k as f32, c.sub_view, c.search) + c.extra;
                let rows = flyout_rows(c.work.height, margin, fixed_h, row_h, c.count);
                let room = c.work.height - 2 * margin - fixed_h;
                if !(1..=5).contains(&rows) {
                    return Some(format!("{rows} rows"));
                }
                if rows > c.count.max(1) {
                    return Some(format!("{rows} rows for a list of {}", c.count));
                }
                if rows > 1 && rows * row_h > room {
                    return Some(format!("{rows} rows of {row_h} px don't fit in {room} px"));
                }
                if rows < c.count.min(5) && (rows + 1) * row_h <= room {
                    return Some(format!("only {rows} rows, and one more would fit in {room} px"));
                }

                let size = (px(372.0, c.k), fixed_h + rows * row_h);
                if size.1 > c.work.height - 2 * margin {
                    return None; // one row that can't fit either: nothing more to say
                }
                let ((x, y), slide) = flyout_corner(c.work, c.bounds, size, margin, px(24.0, c.k));
                let r = rect(x, y, size.0, size.1);
                if r.x < c.work.x || r.y < c.work.y || r.right() > c.work.right() || r.bottom() > c.work.bottom() {
                    return Some(format!("the panel {r:?} is not inside the working area"));
                }
                // In the corner by the taskbar, a margin in from it.
                let by_the_bar = if c.edge == 1 {
                    r.y == c.work.y + margin
                } else {
                    r.bottom() == c.work.bottom() - margin
                };
                if !by_the_bar {
                    return Some(format!("not a margin from the taskbar's side, vertically: {r:?}"));
                }
                let by_the_bar = if c.edge == 2 {
                    r.x == c.work.x + margin
                } else {
                    r.right() == c.work.right() - margin
                };
                if !by_the_bar {
                    return Some(format!("not a margin from the taskbar's side, horizontally: {r:?}"));
                }
                // It slides in from the taskbar's side.
                let want = match c.edge {
                    1 => (0, -1),
                    2 => (-1, 0),
                    3 => (1, 0),
                    _ => (0, 1),
                };
                ((slide.0.signum(), slide.1.signum()) != want).then(|| format!("slides in from {slide:?}"))
            },
        );
    }

    // The same for Live and Settings, whose body is not a list of rows: all of it when it fits above the taskbar,
    // else what fits (it scrolls), never less than one card row and never more than there is (54e813c).
    #[test]
    fn prop_ui_flyout_body_fits_the_working_area() {
        for_all(
            "Live's and Settings' body is all of its content when that fits above the taskbar, else what fits, never under one row",
            0,
            |g| [g.int(300, 2880), g.int(8, 42), g.int(60, 900), g.int(0, 2400), g.int(30, 160)].map(|v| v as i32),
            |&[work_h, margin, fixed_h, content, min_h]| {
                let (shown, room) = (flyout_body(work_h, margin, fixed_h, content, min_h), work_h - 2 * margin - fixed_h);
                if shown > content {
                    return Some(format!("{shown} px shown of {content}"));
                }
                if shown < content.min(min_h) {
                    return Some(format!("{shown} px: less than a row"));
                }
                if shown > content.min(min_h) && shown > room {
                    return Some(format!("{shown} px don't fit in {room}"));
                }
                (shown < content && shown < room).then(|| format!("{shown} px shown, with room for {room} of {content}"))
            },
        );
    }

    // Enter and Space pressed the focused control even after the mouse had hidden the focus ring (Tab to Exit, use
    // the mouse, Enter: the app quit), and a held key pressed it with every repeat. The first press after the mouse
    // only shows the ring, and repeats press nothing (54e813c).
    #[test]
    fn prop_ui_flyout_enter_presses_only_with_the_ring() {
        // 0: the mouse moves (hides the ring), 1: Tab or an arrow (shows it), 2: Enter goes down or repeats,
        // 3: Enter comes up, 4: the focus goes to nothing, 5: … to a control.
        for_all(
            "whatever the mouse and the keys do, Enter presses a control only on a fresh key-down with the ring showing, once per hold",
            0,
            |g| g.list(1, 40, |x| x.pick(&[0, 1, 2, 2, 2, 2, 3, 3, 4, 5])),
            |events| {
                let (mut ring, mut down, mut focus, mut mouse_since) = (false, false, true, true);
                let mut presses_this_hold = 0;
                for (i, e) in events.iter().enumerate() {
                    let n = i + 1;
                    match e {
                        0 => (ring, mouse_since) = (false, true),
                        1 => (ring, mouse_since) = (true, false),
                        3 => (down, presses_this_hold) = (false, 0),
                        4 => focus = false,
                        5 => focus = true,
                        _ => {
                            let repeat = down; // Windows marks every key-down after the first of a hold
                            down = true;
                            let act = flyout_key_action(ring, repeat, focus);
                            if act == FlyoutKey::Click {
                                presses_this_hold += 1;
                                let wrong = if repeat {
                                    "a repeat pressed the control"
                                } else if mouse_since {
                                    "pressed with the ring hidden by the mouse"
                                } else if !focus {
                                    "pressed with nothing focused"
                                } else if presses_this_hold > 1 {
                                    "pressed twice in one hold"
                                } else {
                                    ""
                                };
                                if !wrong.is_empty() {
                                    return Some(format!("event {n}: {wrong}"));
                                }
                            } else if !repeat && focus && ring {
                                return Some(format!("event {n}: a fresh press with the ring showing did nothing"));
                            }
                            if act == FlyoutKey::Ring {
                                if ring || repeat || !focus {
                                    return Some(format!("event {n}: showed the ring when it had no reason to"));
                                }
                                (ring, mouse_since) = (true, false);
                            } else if !repeat && focus && !ring {
                                return Some(format!("event {n}: a fresh press with the ring hidden didn't show it"));
                            }
                        }
                    }
                }
                None
            },
        );
    }

    /// lines, row height, rows, and the wheel's deltas.
    type Wheel = (i32, i32, i32, Vec<i32>);

    fn any_wheel(g: &mut Gen, deltas: impl Fn(&mut Gen) -> Vec<i32>) -> Wheel {
        let lines = g.pick(&[-1, 0, 1, 2, 3, 3, 5, 20, 100]);
        (lines, g.int(20, 154) as i32, g.int(1, 5) as i32, deltas(g))
    }

    // The wheel moved two rows per event whatever the delta, so a touchpad's many small deltas raced to the end.
    // It scrolls in proportion to the delta – a notch is at most the list less a row – and what is less than a
    // pixel is kept for the next delta (54e813c).
    #[test]
    fn prop_ui_wheel_scrolls_in_proportion() {
        for_all(
            "any run of wheel deltas scrolls their total in proportion, within a pixel, and no event more than its share",
            0,
            |g| {
                any_wheel(g, |x| {
                    x.list(0, 40, |y| {
                        if y.one_in(3) {
                            y.pick(&[120, -120, 240, -240, 360])
                        } else {
                            y.int(-130, 130) as i32
                        }
                    })
                })
            },
            |(lines, row_h, rows, deltas)| {
                let (step, page) = (wheel_step(*lines, *row_h, *rows), (rows - 1).max(1) * row_h);
                if step < 0 || step > page {
                    return Some(format!("a notch scrolls {step} px; the list less a row is {page}"));
                }
                if (step == 0) != (*lines == 0) {
                    return Some(format!("a notch scrolls {step} px at {lines} lines"));
                }
                let (mut carry, mut px, mut sum) = (0, 0i64, 0i64);
                for &d in deltas {
                    let moved = wheel_pixels(&mut carry, d, step);
                    px += i64::from(moved);
                    sum += i64::from(d);
                    if carry.abs() >= 120 {
                        return Some(format!("kept {carry} of 120 after {d}"));
                    }
                    if d.abs() <= 120 && moved.abs() > step {
                        return Some(format!("a delta of {d} scrolled {moved} px, more than a notch's {step}"));
                    }
                    if i64::from(moved.abs()) * 120 > i64::from(d.abs()) * i64::from(step) + 119 {
                        return Some(format!("a delta of {d} scrolled {moved} px"));
                    }
                    if px * 120 + i64::from(carry) != sum * i64::from(step) {
                        return Some(format!(
                            "after {d}: scrolled {px} px and kept {carry} of 120, for a total delta of {sum}"
                        ));
                    }
                }
                None
            },
        );
    }

    // The original bug as a rule: a notch a touchpad sends in pieces ends where the wheel's one event does (54e813c).
    #[test]
    fn prop_ui_touchpad_ends_where_a_notch_does() {
        for_all(
            "whole notches sent in any number of small pieces scroll exactly as far as the notches themselves",
            0,
            |g| {
                any_wheel(g, |x| {
                    // n notches one way, cut into pieces at made-up places.
                    let sign = if x.bool() { 1 } else { -1 };
                    let mut left = 120 * x.int(1, 4);
                    let mut parts = Vec::new();
                    while left > 0 {
                        let p = left.min(if x.one_in(4) { 1 } else { x.int(1, 60) });
                        parts.push(sign * p as i32);
                        left -= p;
                    }
                    x.shuffle(parts)
                })
            },
            |(lines, row_h, rows, deltas)| {
                let step = wheel_step(*lines, *row_h, *rows);
                let (mut carry, mut none) = (0, 0);
                let px: i32 = deltas.iter().map(|&d| wheel_pixels(&mut carry, d, step)).sum();
                let notches = deltas.iter().sum::<i32>() / 120;
                let whole: i32 = (0..notches.abs())
                    .map(|_| wheel_pixels(&mut none, 120 * notches.signum(), step))
                    .sum();
                if px != whole {
                    return Some(format!("{} pieces scrolled {px} px, the {notches} notches {whole}", deltas.len()));
                }
                if px != notches * step {
                    return Some(format!("scrolled {px} px for {notches} notches of {step}"));
                }
                (carry != 0).then(|| format!("kept {carry} of 120 after whole notches"))
            },
        );
    }

    // Leaving a resolution, brightness or add-program view scrolled the games list home and lost the focus. Each
    // open view remembers the control that opened it and where the list below was scrolled, and going back – one
    // level or several at once – restores exactly those (54e813c).
    #[test]
    fn prop_ui_flyout_back_restores_the_row() {
        // An op: (depth to go back to, or -1 to open a view; the opening control's number; the scroll offset).
        for_all(
            "going back from any view, any number of levels, lands on the control that opened it with the list scrolled where it was",
            0,
            |g| {
                g.list(1, 30, |x| {
                    let depth = if x.one_in(3) { x.int(0, 4) } else { -1 };
                    (depth as i32, x.int(0, 999), x.int(0, 4000) as f64 / 2.0)
                })
            },
            |ops| {
                let mut trail = FlyoutTrail::default();
                let mut model: Vec<(String, f64)> = Vec::new();
                for &(depth, row, scroll) in ops {
                    if depth < 0 {
                        trail.push(&format!("row:{row}"), scroll);
                        model.push((format!("row:{row}"), scroll));
                    } else {
                        let (went, at) = (trail.pop(depth), depth as usize);
                        if went.is_some() != (model.len() > at) {
                            return Some(format!("back to depth {depth} from {}: {}", model.len(), went.is_some()));
                        }
                        if let Some((from, scrolled)) = went {
                            if from != model[at].0 {
                                return Some(format!("back to depth {depth}: on {from}, opened from {}", model[at].0));
                            }
                            if scrolled != model[at].1 {
                                return Some(format!("back to depth {depth}: scrolled to {scrolled}, was at {}", model[at].1));
                            }
                            model.truncate(at);
                        }
                    }
                    if trail.count() != model.len() {
                        return Some(format!("{} views open, {} expected", trail.count(), model.len()));
                    }
                }
                None
            },
        );
    }

    // The pencil opened resolutions.txt in the brightness levels. Each view opens the file behind what it shows:
    // brightness.txt only on a game's page with its SDR brightness card open (54e813c).
    #[test]
    fn prop_ui_flyout_pencil_opens_its_views_file() {
        let app = files();
        for_all(
            "the pencil opens the file behind the view: games.txt, resolutions.txt, or brightness.txt for the open brightness card only",
            0,
            |g| (g.pick(&["games", "add", "game", "res", "stretch"]), g.bool()),
            |&(view, bright_open)| {
                let file = file_name(flyout_file(&app, view, bright_open));
                let want = match (view, bright_open) {
                    ("games" | "add", _) => "games.txt",
                    ("game", true) => "brightness.txt",
                    _ => "resolutions.txt",
                };
                if file != want {
                    return Some(format!("{file}, not {want}"));
                }
                (view != "game" && flyout_file(&app, view, !bright_open) != flyout_file(&app, view, bright_open))
                    .then(|| "the brightness card changes the file of a view that has none".to_string())
            },
        );
    }
}
