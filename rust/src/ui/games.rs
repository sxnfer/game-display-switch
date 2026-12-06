//! The Games tab's decisions: the library (its order, the search, the line under each game, the footer) and a
//! game's page: its five layer cards, the SDR brightness slider, the setup hint, and which display, rate and sizes
//! the page and its lists are about.

use super::sizes::{aspect_text, mode_text, rate_near, size_rows, size_text, SizeRow};
use crate::contract::{Display, Game, Mode, Snapshot};

/// One game as the Games tab shows it: what it is and what it changes.
#[derive(Clone, Debug, PartialEq)]
pub struct GameInfo {
    pub exe: String,              // the list's key: "cs2" (shown as cs2.exe)
    pub name: String,             // as shown: "Counter-Strike 2"
    pub launcher: Option<String>, // "Steam", "Riot", "Added by hand"
    pub hdr: bool,                // HDR on while it runs (games.txt); off: never
    pub running: bool,
    pub brightness: i32,       // its SDR brightness, 0…100, or -1: Windows' own
    pub area: Option<Mode>,    // its competitive area
    pub stretch: Option<Mode>, // its own resolution stretched over the area (one that fits)
    pub nvidia: bool,          // an NVIDIA driver runs the display (NVIDIA scaling can be set)
    pub area_detail: String,   // "92.5 % · 24.5″": how much of the panel the area covers, or ""
}

impl Default for GameInfo {
    fn default() -> GameInfo {
        GameInfo {
            exe: String::new(),
            name: String::new(),
            launcher: None,
            hdr: false,
            running: false,
            brightness: -1,
            area: None,
            stretch: None,
            nvidia: true,
            area_detail: String::new(),
        }
    }
}

// ---- the library ----

// Why: .NET's OrdinalIgnoreCase, which the C# library sorts and searches with, upper-cases each character by
// itself (ß stays ß, never SS) and compares UTF-16 units as numbers.
fn fold(s: &str) -> Vec<u16> {
    let upper = |c: char| {
        let mut up = c.to_uppercase();
        match (up.next(), up.next()) {
            (Some(one), None) => one,
            _ => c,
        }
    };
    s.chars().map(upper).collect::<String>().encode_utf16().collect()
}

/// Every game the app knows – with HDR, never, or with only a resolution – by the name shown.
pub fn library(snap: &Snapshot) -> Vec<&Game> {
    let mut games: Vec<&Game> = snap.games.iter().collect();
    games.sort_by_cached_key(|g| fold(&g.name)); // stable, as .NET's OrderBy
    games
}

/// The search: every word typed is in the game's name or its exe name, ignoring case ("counter 2", "cs2.exe").
/// Nothing typed: every game.
pub fn game_matches(query: &str, name: &str, exe: &str) -> bool {
    let (name, exe) = (fold(name), fold(&format!("{exe}.exe")));
    let has = |hay: &[u16], word: &[u16]| hay.windows(word.len()).any(|w| w == word);
    query
        .split(' ')
        .filter(|w| !w.is_empty())
        .map(fold)
        .all(|w| has(&name, &w) || has(&exe, &w))
}

/// Something is typed in the search box (.NET's Trim: spaces alone are nothing).
pub fn searching(search: &str) -> bool {
    !search.trim().is_empty()
}

/// The games the library lists: those the search finds, or all of them. all: `library`.
pub fn library_shown<'a>(all: &[&'a Game], search: &str) -> Vec<&'a Game> {
    let find = if searching(search) { search } else { "" };
    all.iter().copied().filter(|g| game_matches(find, &g.name, &g.exe)).collect()
}

/// What the list says when it has no rows.
pub fn library_empty(search: &str, scanning: bool) -> String {
    if searching(search) {
        format!("No games match “{}”", search.trim())
    } else if scanning {
        "Looking…".to_string()
    } else {
        "No games".to_string()
    }
}

/// The library's footer for this search: `games_summary` of what `library` and `library_shown` give.
pub fn library_footer(all: &[&Game], shown: usize, search: &str) -> String {
    let with_hdr = all.iter().filter(|g| g.hdr).count();
    games_summary(with_hdr, all.len(), shown, searching(search))
}

/// The library's footer: "32 with HDR · 38 games"; while searching, "3 of 38 games".
pub fn games_summary(with_hdr: usize, total: usize, shown: usize, searching: bool) -> String {
    let games = if total == 1 { "game" } else { "games" };
    if searching {
        format!("{shown} of {total} {games}")
    } else {
        format!("{with_hdr} with HDR · {total} {games}")
    }
}

/// "Steam" from "Steam: Counter-Strike 2", "Added by hand", or None: the label names no launcher.
pub fn label_launcher(label: &str) -> Option<String> {
    if label == "added by hand" {
        return Some("Added by hand".to_string());
    }
    let launcher = &label[..label.find(": ")?];
    // Why UTF-16 units: the C# app counts the colon's place in a .NET string.
    (1..10).contains(&launcher.encode_utf16().count()).then(|| launcher.to_string())
}

/// The line under a game in the library, what it changes: "HDR · SDR 40 · 2368 × 1332", "HDR · 2368 × 1332 ·
/// stretched 4:3", "Stays in SDR", "HDR". The SDR brightness only counts with HDR on, so a game that stays in SDR
/// doesn't list it.
pub fn game_recipe(g: &GameInfo) -> String {
    let mut parts = vec![if g.hdr { "HDR" } else { "Stays in SDR" }.to_string()];
    if g.hdr && g.brightness >= 0 {
        parts.push(format!("SDR {}", g.brightness));
    }
    if let Some(area) = g.area {
        parts.push(mode_text(area));
        if let Some(stretch) = g.stretch {
            parts.push(format!("stretched {}", aspect_text(stretch)));
        }
    }
    parts.join(" · ")
}

// ---- a game's page ----

/// The display a game's resolution goes on: its sizes, rates and panel are what the page and its lists show.
fn display_of<'a>(snap: &'a Snapshot, game: &Game) -> Option<&'a Display> {
    snap.displays.iter().find(|d| d.gdi == game.display)
}

/// The display the resolutions are for: the panel's own size (at the desktop's rate), and its diagonal. A display
/// that isn't there: no size, 0 inches.
pub fn screen_now(snap: &Snapshot, game: &Game) -> (Option<Mode>, f64) {
    let Some(d) = display_of(snap, game) else {
        return (None, 0.0);
    };
    let hz = d.current.map_or(0, |c| c.hz);
    (d.panel.map(|p| Mode { hz, ..p }).or(d.current), d.inches)
}

/// The refresh rate a game's resolutions are listed at: its own, else the display's now.
pub fn hz_for(snap: &Snapshot, game: &Game) -> i32 {
    match game.area {
        Some(area) if area.hz > 0 => area.hz,
        _ => display_of(snap, game).and_then(|d| d.current).map_or(60, |c| c.hz),
    }
}

/// The display offers this size at this rate, or one Hz off it (else it has to be created first).
pub fn offered(snap: &Snapshot, game: &Game, m: Mode, hz: i32) -> bool {
    let modes = display_of(snap, game).map_or(&[][..], |d| &d.modes);
    let rates: Vec<i32> = modes
        .iter()
        .filter(|x| (x.width, x.height) == (m.width, m.height))
        .map(|x| x.hz)
        .collect();
    rate_near(hz, &rates) > 0
}

/// One game as its page shows it, from the engine's lists and the display its resolution goes on.
pub fn game_info(snap: &Snapshot, game: &Game) -> GameInfo {
    let (full, inches) = screen_now(snap, game);
    GameInfo {
        exe: game.exe.clone(),
        name: game.name.clone(),
        launcher: label_launcher(&game.label),
        hdr: game.hdr,
        running: game.running,
        brightness: game.brightness.unwrap_or(-1),
        area: game.area,
        stretch: game.area.and(game.stretch),
        nvidia: display_of(snap, game).is_some_and(|d| d.nvidia),
        area_detail: match (game.area, full) {
            (Some(area), Some(_)) => size_text(area, full, inches),
            _ => String::new(),
        },
    }
}

/// The page's hint for this game: `setup_hint` with what its display offers, at the rate it is switched at.
pub fn page_hint(snap: &Snapshot, game: &Game) -> Option<String> {
    let (g, hz) = (game_info(snap, game), hz_for(snap, game));
    let there = |m: Option<Mode>| m.is_none_or(|m| offered(snap, game, m, hz));
    setup_hint(
        &g,
        snap.notice.as_deref(),
        there(g.area),
        there(g.stretch),
        hz,
        game.problem.as_deref(),
    )
}

/// The rows of a list opened from a game's page, under its first row (Off, or Not stretched): every size the
/// display offers at the game's rate, or (stretch) the sizes that fit inside its area, to stretch over it.
pub fn size_list(snap: &Snapshot, game: &Game, stretch: bool) -> Vec<SizeRow> {
    let (full, _) = screen_now(snap, game);
    let area = game.area.filter(|_| stretch);
    let modes = display_of(snap, game).map_or(&[][..], |d| &d.modes);
    if stretch == area.is_none() || (!stretch && full.is_none()) {
        return Vec::new(); // a stretch list without an area, or an area list without a panel
    }
    size_rows(modes, hz_for(snap, game), full, area)
}

/// One card of a game's page: a layer, in Live's order.
#[derive(Clone, Debug, PartialEq)]
pub struct GameCard {
    pub key: &'static str, // hdr, bright, area, stretch, scaling
    pub title: &'static str,
    pub desc: String,
    pub value: String,
    pub on: bool,      // set for this game: a lit icon (HDR: amber)
    pub enabled: bool, // it can be changed now (stretch needs an area; scaling is only information)
}

/// A game's page, top to bottom in the order the layers apply (Live's): HDR (on or never), SDR brightness (its own
/// level or Windows'), competitive area, stretch (only over an area) and NVIDIA scaling, which the app sets by
/// itself and the page only explains.
pub fn game_cards(g: &GameInfo) -> [GameCard; 5] {
    let card = |key, title, on, enabled, value: String, desc: &str| GameCard {
        key,
        title,
        desc: desc.to_string(),
        value,
        on,
        enabled,
    };
    let off = || "Off".to_string();
    let stretch = g.area.and(g.stretch);
    let scaling = g.nvidia && g.area.is_some() && stretch.is_none();
    let centred = if g.area_detail.is_empty() {
        "Centred".to_string()
    } else {
        format!("Centred, {}", g.area_detail)
    };
    [
        card(
            "hdr",
            "HDR",
            g.hdr,
            true,
            if g.hdr { "On" } else { "Never" }.to_string(),
            if g.hdr {
                "On while it runs"
            } else {
                "Stays in SDR, never switched"
            },
        ),
        card(
            "bright",
            "SDR brightness",
            g.brightness >= 0,
            true,
            brightness_text(g.brightness),
            brightness_desc(g.brightness, g.hdr),
        ),
        card(
            "area",
            "Competitive area",
            g.area.is_some(),
            true,
            g.area.map_or_else(off, mode_text),
            if g.area.is_some() { &centred } else { "A smaller, centred picture" },
        ),
        card(
            "stretch",
            "Stretch",
            stretch.is_some(),
            g.area.is_some(),
            stretch.map_or_else(off, |s| format!("{} · {}", mode_text(s), aspect_text(s))),
            if g.area.is_none() {
                "Needs a competitive area"
            } else if stretch.is_some() {
                "Borderless games only"
            } else {
                "A lower resolution over the area"
            },
        ),
        card(
            "scaling",
            "NVIDIA scaling",
            scaling,
            false,
            if !g.nvidia {
                "Not available"
            } else if scaling {
                "No scaling"
            } else {
                "Not needed"
            }
            .to_string(),
            if !g.nvidia {
                "No NVIDIA graphics on this display"
            } else if scaling {
                "Set to No scaling while it runs"
            } else if g.area.is_some() {
                "Not needed: the stretch fills the area"
            } else {
                "Not needed without an area"
            },
        ),
    ]
}

/// What the SDR brightness card says under its title, for a level (-1: Windows' own) and whether the game has HDR.
pub fn brightness_desc(level: i32, hdr: bool) -> &'static str {
    if level < 0 {
        "Windows' own until you change it"
    } else if hdr {
        "Desktop and SDR menus, while it runs"
    } else {
        "Only if HDR is on while it runs"
    }
}

/// The SDR brightness card's value: "Windows'" for Windows' own level (-1), else the level.
pub fn brightness_text(level: i32) -> String {
    if level < 0 {
        "Windows'".to_string()
    } else {
        level.to_string()
    }
}

/// How bright SDR white is at a slider level, as Windows' own slider maps it: 80 nits at 0, 480 at 100.
pub fn brightness_nits(level: i32) -> i32 {
    80 + 4 * level.clamp(0, 100)
}

/// Windows' level, where it can't be read: the middle of the slider.
pub const UNKNOWN_WINDOWS_LEVEL: i32 = 50;

/// The level the slider starts from: the game's own, or – for Windows' own (-1) – the level Windows has now
/// (windows_now, -1 when it can't be read: the middle).
fn slider_at(level: i32, windows_now: i32) -> i32 {
    if level >= 0 {
        level
    } else if windows_now >= 0 {
        windows_now
    } else {
        UNKNOWN_WINDOWS_LEVEL
    }
}

/// Where the slider's thumb sits, 0 → 1.
pub fn slider_fraction(level: i32, windows_now: i32) -> f64 {
    f64::from(slider_at(level, windows_now).clamp(0, 100)) / 100.0
}

/// The level at a point of the slider's track (x from its left end, w its length): 0…100, rounded.
pub fn slider_level(x: f64, w: f64) -> i32 {
    if w <= 0.0 {
        return 0;
    }
    // Why ties to even: .NET's Math.Round.
    ((x / w).clamp(0.0, 1.0) * 100.0).round_ties_even() as i32
}

/// The level after a key on the slider: delta 1 or -1 (arrows), 10 (Page Up / Down), 100 (Home / End). From
/// Windows' own it starts where the thumb shows it, at Windows' level now. Never below 0: Windows' own is the check
/// box under the slider.
pub fn step_brightness(level: i32, windows_now: i32, delta: i32) -> i32 {
    slider_at(level, windows_now).saturating_add(delta).clamp(0, 100)
}

/// The setup hint a game's page shows: the latest notification when it is about this game (name), else what has
/// to be created first – the area or the stretched resolution, when the display doesn't offer it at the rate (hz)
/// it is switched at. Before both, problem: the latest notice about this game's own switch (a missing resolution,
/// a fallback, a refusal), which stays until the game is next switched. None: nothing to set up.
pub fn setup_hint(
    g: &GameInfo,
    notice: Option<&str>,
    area_exists: bool,
    stretch_exists: bool,
    hz: i32,
    problem: Option<&str>,
) -> Option<String> {
    if let Some(problem) = problem.filter(|p| !p.is_empty()) {
        return Some(problem.to_string());
    }
    if let Some(notice) = notice.filter(|n| n.contains(&g.name)) {
        return Some(notice.to_string());
    }
    let missing = match (g.area, g.stretch) {
        (Some(area), _) if !area_exists => area,
        (Some(_), Some(stretch)) if !stretch_exists => stretch,
        _ => return None,
    };
    let size = mode_text(missing);
    Some(if g.nvidia {
        format!("Create {size} at {hz} Hz in NVIDIA Control Panel (Change resolution › Customize) before it can switch.")
    } else {
        format!("The display has no {size} at {hz} Hz. Create it as a custom resolution in the graphics driver first.")
    })
}

#[cfg(test)]
pub mod tests {
    use super::super::live::{live_layers, LiveState};
    use super::super::sizes::tests::{any_mode, m};
    use super::*;
    use crate::prop::{for_all, for_all_holds, Gen, DIGITS, LOWER};

    fn game(hdr: bool, bright: i32, area: Option<Mode>, stretch: Option<Mode>) -> GameInfo {
        GameInfo {
            exe: "valorant".to_string(),
            name: "VALORANT".to_string(),
            hdr,
            brightness: bright,
            area,
            stretch,
            ..GameInfo::default()
        }
    }

    fn plain(hdr: bool) -> GameInfo {
        game(hdr, -1, None, None)
    }

    // ---- the library ----

    #[test]
    fn games_recipe() {
        let (area, stretch) = (Some(m(2368, 1332)), Some(m(1776, 1332)));
        assert_eq!("HDR", game_recipe(&plain(true)), "HDR alone");
        assert_eq!("Stays in SDR", game_recipe(&plain(false)), "never");
        assert_eq!(
            "HDR · SDR 40",
            game_recipe(&game(true, 40, None, None)),
            "HDR and its SDR brightness"
        );
        assert_eq!(
            "HDR · SDR 0",
            game_recipe(&game(true, 0, None, None)),
            "level 0 is a level, not Windows'"
        );
        assert_eq!(
            "HDR · SDR 40 · 2368 × 1332",
            game_recipe(&game(true, 40, area, None)),
            "HDR, brightness and an area"
        );
        assert_eq!(
            "HDR · 2368 × 1332 · stretched 4:3",
            game_recipe(&game(true, -1, area, stretch)),
            "an area with a 4:3 stretch"
        );
        assert_eq!(
            "HDR · SDR 60 · 2368 × 1332 · stretched 16:10",
            game_recipe(&game(true, 60, area, Some(m(1680, 1050)))),
            "everything at once"
        );
        assert_eq!(
            "Stays in SDR · 1920 × 1080",
            game_recipe(&game(false, -1, Some(m(1920, 1080)), None)),
            "never, with an area"
        );
        assert_eq!(
            "Stays in SDR",
            game_recipe(&game(false, 40, None, None)),
            "never: its brightness doesn't count"
        );
        assert_eq!(
            "HDR",
            game_recipe(&game(true, -1, None, stretch)),
            "a stretch without an area: nothing to stretch over"
        );
    }

    #[test]
    fn games_search() {
        let cs = |query| game_matches(query, "Counter-Strike 2", "cs2");
        assert!(cs(""), "nothing typed: every game");
        assert!(cs("   "), "spaces only: every game");
        assert!(cs("counter"), "by name, any case");
        assert!(cs("STRIKE"), "upper case");
        assert!(cs("cs2"), "by exe name");
        assert!(cs("cs2.exe"), "with .exe");
        assert!(cs("counter 2"), "every word, in any place");
        assert!(cs("strike cs2"), "a word of the name and one of the exe");
        assert!(!cs("counter 3"), "a word that isn't there: no");
        assert!(!cs("valorant"), "another game: no");
        assert!(
            game_matches("r5a", "Apex Legends", "r5apex"),
            "the exe of a game whose name differs"
        );
        let names = ["Apex Legends", "Counter-Strike 2", "Stardew Valley", "Hades II"];
        let hit: Vec<&str> = names.into_iter().filter(|n| game_matches("st", n, "")).collect();
        assert_eq!(
            "Counter-Strike 2,Stardew Valley",
            hit.join(","),
            "the list filtered as the box is typed into"
        );
        assert!(
            game_matches("STRASSE", "Straße", "") == game_matches("strasse", "STRAßE", ""),
            "ß is no SS either way, as in .NET"
        );
        assert!(game_matches("ÉTÉ", "L'été", "") && !game_matches("STRASSE", "Straße", ""));
    }

    #[test]
    fn games_summary_and_launcher() {
        assert_eq!("32 with HDR · 38 games", games_summary(32, 38, 38, false), "the footer");
        assert_eq!("3 of 38 games", games_summary(32, 38, 3, true), "while searching");
        assert_eq!("1 with HDR · 1 game", games_summary(1, 1, 1, false), "one game");
        let launcher = |label| label_launcher(label);
        assert_eq!(
            Some("Steam"),
            launcher("Steam: Counter-Strike 2").as_deref(),
            "the launcher from the label"
        );
        assert_eq!(Some("Added by hand"), launcher("added by hand").as_deref(), "added by hand");
        assert_eq!(None, launcher("cs2"), "a label without a launcher");
        assert_eq!(None, launcher(""), "no label");
        assert_eq!(None, launcher(": The Game"), "a colon first: no launcher");
        assert_eq!(
            None,
            launcher("A long name: The Game"),
            "ten letters or more before the colon: part of the name"
        );
        assert_eq!(Some("Ubisoft C"), launcher("Ubisoft C: Anno").as_deref(), "nine: a launcher");
        assert_eq!(
            Some("Épic Gämé"),
            launcher("Épic Gämé: X").as_deref(),
            "counted in characters, not bytes"
        );
    }

    // ---- a game's page ----

    /// value, * set for this game, ! can't be changed (stretch without an area; scaling is only information)
    pub fn cards(g: &GameInfo) -> String {
        let parts: Vec<String> = game_cards(g)
            .iter()
            .map(|c| {
                format!(
                    "{}={}{}{}",
                    c.key,
                    c.value,
                    if c.on { "*" } else { "" },
                    if c.enabled { "" } else { "!" }
                )
            })
            .collect();
        parts.join(" ")
    }

    fn card(g: &GameInfo, key: &str) -> GameCard {
        game_cards(g).into_iter().find(|c| c.key == key).expect("a card of that name")
    }

    #[test]
    fn game_page_cards() {
        let on = plain(true);
        assert_eq!(
            "hdr=Never bright=Windows' area=Off stretch=Off! scaling=Not needed!",
            cards(&plain(false)),
            "nothing set"
        );
        assert_eq!(
            "HDR,SDR brightness,Competitive area,Stretch,NVIDIA scaling",
            game_cards(&on).map(|c| c.title).join(","),
            "Live's order"
        );
        assert_eq!(
            "Needs a competitive area",
            card(&on, "stretch").desc,
            "stretch gated by the area: why"
        );
        let mut area = game(true, 40, Some(m(2368, 1332)), None);
        area.area_detail = "92.5 % · 24.5″".to_string();
        assert_eq!(
            "hdr=On* bright=40* area=2368 × 1332* stretch=Off scaling=No scaling*!",
            cards(&area),
            "an area: stretch can be set, NVIDIA set to No scaling"
        );
        assert_eq!("Centred, 92.5 % · 24.5″", card(&area, "area").desc, "how much of the panel");
        assert_eq!(
            "Set to No scaling while it runs",
            card(&area, "scaling").desc,
            "what NVIDIA scaling does"
        );
        let stretched = game(true, -1, Some(m(2368, 1332)), Some(m(1776, 1332)));
        assert_eq!(
            "hdr=On* bright=Windows' area=2368 × 1332* stretch=1776 × 1332 · 4:3* scaling=Not needed!",
            cards(&stretched),
            "a stretch: scaling not needed"
        );
        assert_eq!(
            "Not needed: the stretch fills the area",
            card(&stretched, "scaling").desc,
            "… and why"
        );
        let mut amd = game(true, -1, Some(m(2368, 1332)), None);
        amd.nvidia = false;
        assert_eq!("Not available", card(&amd, "scaling").value, "no NVIDIA: not available");
        assert!(
            card(&on, "hdr").enabled && card(&on, "bright").enabled && card(&on, "area").enabled,
            "HDR, brightness and area can always be changed"
        );
        assert!(
            !card(&game(false, -1, Some(m(2368, 1332)), None), "scaling").enabled,
            "scaling never is a control"
        );
        assert_eq!(
            "Only if HDR is on while it runs",
            card(&game(false, 40, None, None), "bright").desc,
            "a level for a game without HDR: when it counts"
        );
    }

    #[test]
    fn game_page_setup_hint() {
        let hint = |g: &GameInfo, notice, area, stretch, hz| setup_hint(g, notice, area, stretch, hz, None);
        let mut g = game(true, -1, Some(m(2304, 1296)), None);
        assert_eq!(None, hint(&g, None, true, true, 240), "the display has the area: nothing to set up");
        assert_eq!(
            Some("Create 2304 × 1296 at 240 Hz in NVIDIA Control Panel (Change resolution › Customize) before it can switch."),
            hint(&g, None, false, true, 240).as_deref(),
            "the area is missing: create it"
        );
        let s = game(true, -1, Some(m(2368, 1332)), Some(m(1776, 1332)));
        assert!(
            hint(&s, None, true, false, 240).is_some_and(|h| h.starts_with("Create 1776 × 1332 at 240 Hz")),
            "the stretched resolution is missing: create that"
        );
        g.nvidia = false;
        assert_eq!(
            Some("The display has no 2304 × 1296 at 144 Hz. Create it as a custom resolution in the graphics driver first."),
            hint(&g, None, false, true, 144).as_deref(),
            "no NVIDIA: the driver's own tool"
        );
        let n = "VALORANT set its own display mode, so 1776 × 1332 is no longer stretched.";
        assert_eq!(
            Some(n),
            hint(&s, Some(n), true, true, 240).as_deref(),
            "the latest notification about this game"
        );
        assert_eq!(
            None,
            hint(&s, Some("Counter-Strike 2 started."), true, true, 240),
            "one about another game: not here"
        );
        assert_eq!(None, hint(&plain(true), None, false, false, 240), "no area: nothing to check");

        // The game's own latest problem (FallbackTests.cs checks the same four with the notices they come from).
        let problem = "1776 × 1332 isn't offered at 240 Hz, so VALORANT runs at 2368 × 1332.";
        assert_eq!(
            Some(problem),
            setup_hint(&s, None, true, false, 240, Some(problem)).as_deref(),
            "the game's own latest problem"
        );
        assert_eq!(
            Some(problem),
            setup_hint(&s, Some("VALORANT started."), true, true, 240, Some(problem)).as_deref(),
            "before a general notice"
        );
        assert_eq!(
            None,
            setup_hint(&s, None, true, true, 240, Some("")),
            "none and nothing missing: no bar"
        );
    }

    // ---- the SDR brightness slider ----

    #[test]
    fn game_page_brightness_slider() {
        let near_to = |want: f64, got: f64, what: &str| assert!((want - got).abs() <= 1e-9, "{what}: {got}");
        near_to(0.4, slider_fraction(40, 20), "a level: its place on the slider");
        near_to(0.2, slider_fraction(-1, 20), "Windows' own: where Windows has it now");
        near_to(0.5, slider_fraction(-1, -1), "Windows' level unknown: the middle");
        near_to(0.0, slider_fraction(0, 20), "0 at the left");
        near_to(1.0, slider_fraction(100, 20), "100 at the right");
        assert_eq!(40, slider_level(80.0, 200.0), "the mouse 40 % along the track: 40");
        assert_eq!(0, slider_level(-30.0, 200.0), "left of the track: 0");
        assert_eq!(100, slider_level(250.0, 200.0), "right of it: 100");
        assert_eq!(50, slider_level(99.5, 199.0), "rounded");
        assert_eq!(0, slider_level(5.0, 0.0), "no track: 0");
        for l in (0..=100).step_by(10) {
            assert_eq!(
                l,
                slider_level(slider_fraction(l, -1) * 236.0, 236.0),
                "level {l} → place → the same level"
            );
        }
        assert_eq!(41, step_brightness(40, 20, 1), "Right: one up");
        assert_eq!(30, step_brightness(40, 20, -10), "Page Down: ten down");
        assert_eq!(21, step_brightness(-1, 20, 1), "from Windows' own: from where Windows has it");
        assert_eq!(19, step_brightness(-1, 20, -1), "… down as well");
        assert_eq!(0, step_brightness(3, 20, -10), "never below 0 (Windows' own is the check box)");
        assert_eq!(100, step_brightness(95, 20, 100), "End: 100");
        assert_eq!(0, step_brightness(60, 20, -100), "Home: 0");
        assert_eq!(
            20,
            step_brightness(-1, 20, 0),
            "Windows' level unticked: the game gets the level Windows has now"
        );
        assert_eq!(UNKNOWN_WINDOWS_LEVEL, step_brightness(-1, -1, 0), "… or the middle, unknown");
        assert_eq!("Windows'", brightness_text(-1), "the card's value: Windows'");
        assert_eq!("40", brightness_text(40), "… or the level");
        assert_eq!(240, brightness_nits(40), "40: 240 nits");
        assert_eq!(80, brightness_nits(0), "0: 80 nits");
        assert_eq!(480, brightness_nits(100), "100: 480 nits");
        assert_eq!(
            (80, 480),
            (brightness_nits(-7), brightness_nits(4000)),
            "a level off the slider: its nearest end"
        );
        assert_eq!(
            (100, 0, 0),
            (
                step_brightness(i32::MAX, 20, i32::MAX),
                step_brightness(0, 20, i32::MIN),
                slider_level(f64::NAN, 200.0)
            ),
            "numbers off any slider: an end of it, no panic"
        );
    }

    // ---- the property checks ----

    const NAME_LETTERS: &str = "abcdeilnorstuACDEILNORST0123456789 -:'.";

    fn any_library(g: &mut Gen) -> Vec<(String, String)> {
        let exe_letters = format!("{LOWER}{DIGITS}-_");
        g.list(1, 12, |x| {
            let name = if x.one_in(3) {
                x.pick(&["Counter-Strike 2", "Apex Legends", "Stardew Valley", "Hades II", "VALORANT"])
                    .to_string()
            } else {
                x.text(NAME_LETTERS, 1, 18)
            };
            (name, x.text(&exe_letters, 1, 10))
        })
    }

    fn flip_case(g: &mut Gen, s: &str) -> String {
        s.chars()
            .map(|ch| {
                if g.bool() {
                    ch.to_ascii_uppercase()
                } else {
                    ch.to_ascii_lowercase()
                }
            })
            .collect()
    }

    /// A piece of the text, up to `longest` characters, from a made-up place in it.
    fn piece(g: &mut Gen, text: &str, longest: i64) -> String {
        let chars: Vec<char> = text.chars().collect();
        let at = g.int(0, chars.len() as i64 - 1) as usize;
        let len = g.int(1, longest.min((chars.len() - at) as i64)) as usize;
        chars[at..at + len].iter().collect()
    }

    // The Games tab became a searchable library. The search shows exactly the games whose name or exe has every
    // word typed, in any case, and all of them while nothing is typed (c20e740).
    #[test]
    fn prop_ui_library_search_finds_by_name_or_exe() {
        for_all(
            "the search keeps exactly the games whose name or exe name has every word typed, whatever the case",
            0,
            |g| {
                let games = any_library(g);
                let words = g.list(0, 3, |x| {
                    if x.one_in(3) {
                        return x.text("acest2 .", 1, 3);
                    }
                    let (name, exe) = x.pick(&games);
                    let text = if x.bool() { name } else { exe + ".exe" };
                    let part = piece(x, &text, 5);
                    flip_case(x, &part)
                });
                // The C# check's null query (one case in twelve) is nothing typed: the empty string here.
                let query = if g.one_in(12) {
                    String::new()
                } else {
                    words.join(g.pick(&[" ", "  "])) + g.pick(&["", " "])
                };
                (games, query)
            },
            |(games, query)| {
                let words: Vec<String> = query.split(' ').filter(|w| !w.is_empty()).map(str::to_uppercase).collect();
                for (name, exe) in games {
                    let (upper, file) = (name.to_uppercase(), format!("{exe}.exe").to_uppercase());
                    let want = words.iter().all(|w| upper.contains(w) || file.contains(w));
                    if game_matches(query, name, exe) != want {
                        return Some(format!("{name} ({exe}) is {}", if want { "left out" } else { "shown" }));
                    }
                }
                (words.is_empty() && games.iter().any(|(name, exe)| !game_matches(query, name, exe)))
                    .then(|| "nothing typed, and a game is left out".to_string())
            },
        );

        for_all_holds(
            "any part of a game's name or of its exe name, typed in any case, finds that game",
            0,
            |g| {
                let games = any_library(g);
                let (name, exe) = games[0].clone();
                let text = if g.bool() {
                    name
                } else if g.bool() {
                    exe
                } else {
                    exe + ".exe"
                };
                let part = piece(g, &text, i64::MAX);
                (games, flip_case(g, &part))
            },
            |(games, query)| game_matches(query, &games[0].0, &games[0].1),
        );
    }

    pub fn any_game(g: &mut Gen) -> GameInfo {
        GameInfo {
            exe: "cs2".to_string(),
            name: "Counter-Strike 2".to_string(),
            hdr: g.bool(),
            brightness: if g.bool() { -1 } else { g.int(0, 100) as i32 },
            area: if g.bool() { Some(any_mode(g)) } else { None },
            stretch: if g.bool() { Some(any_mode(g)) } else { None },
            nvidia: !g.one_in(4),
            area_detail: if g.bool() { "92.5 % · 24.5″" } else { "" }.to_string(),
            ..GameInfo::default()
        }
    }

    // The line under a game in the library lists what that game changes and nothing else: its SDR brightness only
    // with HDR on, a stretch only over an area (c20e740).
    #[test]
    fn prop_ui_library_line_lists_what_the_game_changes() {
        for_all(
            "the line under a game names exactly the layers that game changes",
            0,
            any_game,
            |g| {
                let mut want = vec![if g.hdr { "HDR" } else { "Stays in SDR" }.to_string()];
                if g.hdr && g.brightness >= 0 {
                    want.push(format!("SDR {}", g.brightness));
                }
                want.extend(g.area.map(mode_text));
                if let (Some(_), Some(stretch)) = (g.area, g.stretch) {
                    want.push(format!("stretched {}", aspect_text(stretch)));
                }
                let line = game_recipe(g);
                (line.split(" · ").ne(want.iter().map(String::as_str))).then(|| format!("\"{line}\", not \"{}\"", want.join(" · ")))
            },
        );
    }

    // A game's page holds the same five layers as Live, in Live's order; a stretch can only be set over an area,
    // and NVIDIA scaling is only ever information: on exactly when an area without a stretch needs it (c20e740).
    #[test]
    fn prop_ui_game_page_cards_follow_the_game() {
        for_all(
            "a game's page has Live's five layers in Live's order, each on exactly when the game has it set, the stretch gated by the area",
            0,
            any_game,
            |g| {
                let cards = game_cards(g);
                let live = live_layers(&LiveState::default());
                if cards.each_ref().map(|c| (c.key, c.title)) != live.each_ref().map(|l| (l.key, l.title)) {
                    return Some(format!("the cards: {:?}", cards.each_ref().map(|c| c.key)));
                }
                let stretch = g.area.and(g.stretch);
                let on = [
                    g.hdr,
                    g.brightness >= 0,
                    g.area.is_some(),
                    stretch.is_some(),
                    g.nvidia && g.area.is_some() && stretch.is_none(),
                ];
                let enabled = [true, true, true, g.area.is_some(), false];
                for (i, c) in cards.iter().enumerate() {
                    if c.on != on[i] {
                        return Some(format!("{} is {}", c.key, if c.on { "on" } else { "off" }));
                    }
                    if c.enabled != enabled[i] {
                        return Some(format!("{} {} be changed", c.key, if c.enabled { "can" } else { "can't" }));
                    }
                    if c.value.is_empty() || c.desc.is_empty() {
                        return Some(format!("{} says nothing", c.key));
                    }
                }
                if cards[2].on && Some(&cards[2].value) != g.area.map(mode_text).as_ref() {
                    return Some(format!("the area card says {}", cards[2].value));
                }
                if cards[3].on && !stretch.is_some_and(|s| cards[3].value.starts_with(&mode_text(s))) {
                    return Some(format!("the stretch card says {}", cards[3].value));
                }
                (!cards[3].on && cards[3].value != "Off").then(|| format!("no stretch in effect, and its card says {}", cards[3].value))
            },
        );
    }

    // The SDR brightness slider of a game's page: a level and its place on the track are the same thing both ways
    // for every level and every track, further right is never a lower level, and no place, key or level gives
    // anything outside 0…100 (c20e740, aa73003).
    #[test]
    fn prop_ui_brightness_slider_round_trips() {
        for_all(
            "every level's place on the slider, on a track of any length, reads back as that level",
            0,
            |g| (g.int(0, 100) as i32, g.int(-1, 100) as i32, g.int(1, 4000) as f64 / 2.0),
            |&(level, windows, w)| {
                let f = slider_fraction(level, windows);
                if !(0.0..=1.0).contains(&f) {
                    return Some(format!("its place is {f}"));
                }
                let back = slider_level(f * w, w);
                (back != level).then(|| format!("reads back as {back}"))
            },
        );

        for_all(
            "anywhere on or off the slider's track is a level from 0 to 100, and further right is never a lower one",
            0,
            |g| {
                let (a, b) = (g.double(-3000.0, 6000.0), g.double(-3000.0, 6000.0));
                let w = if g.one_in(8) { g.pick(&[0.0, -5.0]) } else { g.double(0.5, 3000.0) };
                (a, b, w)
            },
            |&(a, b, w)| {
                let (x1, x2) = (a.min(b), a.max(b));
                let (l1, l2) = (slider_level(x1, w), slider_level(x2, w));
                if !(0..=100).contains(&l1) || !(0..=100).contains(&l2) {
                    return Some(format!("levels {l1} and {l2}"));
                }
                if l1 > l2 {
                    return Some(format!("level {l1} at {x1} and {l2} further right at {x2}"));
                }
                if w > 0.0 && x1 <= 0.0 && l1 != 0 {
                    return Some(format!("left of the track: {l1}"));
                }
                (w > 0.0 && x2 >= w && l2 != 100).then(|| format!("right of the track: {l2}"))
            },
        );

        for_all(
            "a key on the slider and the thumb's place stay within 0…100 from any level, and a key moves it by its step",
            0,
            |g| {
                let any = g.int(-50, 300);
                let level = g.pick(&[-1, -1, any]);
                let any = g.int(-50, 300);
                let windows = g.pick(&[-1, any]);
                let any = g.int(-500, 500);
                let key = g.pick(&[1, -1, 10, -10, 100, -100, 0, any]);
                (level as i32, windows as i32, key as i32)
            },
            |&(level, windows, key)| {
                let (to, f) = (step_brightness(level, windows, key), slider_fraction(level, windows));
                if !(0..=100).contains(&to) {
                    return Some(format!("a key gives {to}"));
                }
                if !(0.0..=1.0).contains(&f) {
                    return Some(format!("the thumb at {f}"));
                }
                let from = if level >= 0 {
                    level
                } else if windows >= 0 {
                    windows
                } else {
                    UNKNOWN_WINDOWS_LEVEL
                };
                if to != (from + key).clamp(0, 100) {
                    return Some(format!("a key gives {to} from {from}"));
                }
                let nits = brightness_nits(level);
                (!(80..=480).contains(&nits)).then(|| format!("{nits} nits"))
            },
        );
    }
}
