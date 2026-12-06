//! The three tabs and which one the flyout opens on, and the Live tab: the status line and the stack of five layers
//! (HDR, SDR brightness, competitive area, stretch, NVIDIA scaling) worked out from a snapshot of the app's state.

use super::sizes::{mode_text, size_text};
use crate::contract::{Mode, Snapshot};

/// The flyout's three pages: what is switched now, the games, everything global.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Live,
    Games,
    Settings,
}

pub const TABS: [Tab; 3] = [Tab::Live, Tab::Games, Tab::Settings];

/// The tab after (dir 1) or before (dir -1) this one, round and round: Ctrl+Tab, Ctrl+Shift+Tab, the arrows on a tab.
pub fn next_tab(t: Tab, dir: i32) -> Tab {
    TABS[(t as i32 + dir.signum()).rem_euclid(3) as usize]
}

/// The tab the flyout opens on: Live while a game runs or something is held (paused, the countdown back to SDR, a
/// recorder keeping HDR off) – what is switched right now is what matters then. Otherwise the tab last used while
/// the app has been running, so going back to the games or the settings is one click.
pub fn opening_tab(game_running: bool, held: bool, last: Tab) -> Tab {
    if game_running || held {
        Tab::Live
    } else {
        last
    }
}

/// The same, from what the engine says now.
pub fn opens_on(snap: &Snapshot, last: Tab) -> Tab {
    let live = &snap.live;
    let held = live.paused || live.grace_left_ms.is_some() || live.recorder.is_some();
    opening_tab(live.game.is_some(), held, last)
}

/// What the Live tab is made from: the app's state at one moment (`live_state`).
#[derive(Clone, Debug, PartialEq)]
pub struct LiveState {
    pub paused: bool,
    pub hdr_supported: bool,  // some display can do HDR
    pub hdr_ours: bool,       // this app has HDR on (it owns a display)
    pub hdr_elsewhere: bool,  // HDR is on, but not by this app
    pub game: Option<String>, // the running game's name as shown
    pub game_hdr: bool,       // what that game has set
    pub game_brightness: bool,
    pub game_area: bool,
    pub game_stretch: bool,
    pub screen: Option<String>,   // the monitor's name, when known
    pub delay: i32,               // the wait after a game closes, in seconds
    pub grace_left: i32,          // seconds left of that wait while it counts down, else -1
    pub back_to: Option<String>,  // what comes back after it: "SDR", or the desktop's resolution
    pub brightness: i32,          // the SDR brightness this app set (slider 0…100), or -1
    pub brightness_left: bool,    // the user moved the slider during the game: left as they set it
    pub area: Option<Mode>,       // the competitive area this app set
    pub stretch: Option<Mode>,    // the game's own resolution stretched over it
    pub stretch_lost: bool,       // the game has set its own mode since, so it isn't stretched now
    pub area_detail: String,      // "92.5 % · 24.6″": how much of the panel the area covers, or ""
    pub scaling_taken: bool,      // this app set NVIDIA's No scaling for the area, to put back after
    pub scaling_stray: bool,      // a No scaling it set is still to be put back
    pub recording_on: bool,       // "SDR while recording" is on
    pub recorder: Option<String>, // the recording app running while it is on, as shown
}

impl Default for LiveState {
    fn default() -> LiveState {
        LiveState {
            paused: false,
            hdr_supported: true,
            hdr_ours: false,
            hdr_elsewhere: false,
            game: None,
            game_hdr: false,
            game_brightness: false,
            game_area: false,
            game_stretch: false,
            screen: None,
            delay: 3,
            grace_left: -1,
            back_to: None,
            brightness: -1,
            brightness_left: false,
            area: None,
            stretch: None,
            stretch_lost: false,
            area_detail: String::new(),
            scaling_taken: false,
            scaling_stray: false,
            recording_on: false,
            recorder: None,
        }
    }
}

/// The app's state now, for the Live tab. since_ms: how long ago the flyout got this snapshot, which is how far
/// the countdown has run on since.
pub fn live_state(snap: &Snapshot, since_ms: i32) -> LiveState {
    let live = &snap.live;
    let mut s = LiveState {
        paused: live.paused,
        delay: snap.settings.delay_secs,
        recording_on: snap.settings.sdr_while_recording,
        hdr_supported: live.hdr_supported,
        hdr_ours: live.hdr_ours,
        hdr_elsewhere: live.hdr_on && !live.hdr_ours,
        // Why clamped: the C# app turns Windows' raw level into 0…100 on the way here (`Hdr.PercentOf`).
        brightness: live.brightness.map_or(-1, |b| b.clamp(0, 100)),
        brightness_left: live.brightness_left,
        scaling_stray: live.scaling_stray,
        recorder: live.recorder.clone(),
        screen: live.screen.clone(),
        ..LiveState::default()
    };
    if let Some(exe) = &live.game {
        let game = snap.games.iter().find(|g| &g.exe == exe);
        // A game the library doesn't hold has no name to show but its exe's, as `DisplayName` says it.
        s.game = Some(game.map_or_else(|| format!("{exe}.exe"), |g| g.name.clone()));
        s.game_hdr = game.is_some_and(|g| g.hdr);
        s.game_area = game.is_some_and(|g| g.area.is_some());
        s.game_stretch = game.is_some_and(|g| g.stretch.is_some());
        s.game_brightness = game.is_some_and(|g| g.brightness.is_some());
    }
    if let Some(left) = live.grace_left_ms {
        let left = (i64::from(left) - i64::from(since_ms)) as f64 / 1000.0;
        s.grace_left = left.ceil().max(1.0) as i32;
    }
    let active = live.active.as_ref();
    s.back_to = if s.hdr_ours {
        Some("SDR".to_string())
    } else {
        active.map(|a| mode_text(a.back))
    };
    if let Some(a) = active {
        let area = a.area.unwrap_or(a.mode);
        s.area = Some(area);
        s.stretch = a.area.map(|_| a.mode);
        s.stretch_lost = a.stretch_lost;
        s.scaling_taken = a.scaling_taken;
        // The panel's own size is what the area is a share of; a display that can't be read: the saved mode.
        let display = snap.displays.iter().find(|d| d.gdi == a.display);
        let full = display.and_then(|d| d.panel).unwrap_or(a.back);
        s.area_detail = size_text(area, Some(full), display.map_or(0.0, |d| d.inches));
    }
    s
}

/// One row of the Live tab's layer stack.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveLayer {
    pub key: &'static str, // hdr, bright, area, stretch, scaling
    pub title: &'static str,
    pub desc: String,
    pub value: String,
    pub active: bool, // in effect now: a lit icon and value (HDR: the amber ON marker)
}

/// A layer with nothing to show: no game, nothing in effect.
pub const NO_VALUE: &str = "—";

/// The layer stack, top to bottom in the order they apply: HDR, SDR brightness, competitive area, stretch, NVIDIA
/// scaling. A layer in effect shows its value; one that isn't shows "Off" (or Windows' own) while a game runs, and
/// a dash when there is no game for it to apply to.
pub fn live_layers(s: &LiveState) -> [LiveLayer; 5] {
    let game = s.game.is_some();
    let unset = |with_game: &str| if game { with_game } else { NO_VALUE }.to_string();
    let layer = |key, title, active, value: String, desc: &str| LiveLayer {
        key,
        title,
        desc: desc.to_string(),
        value,
        active,
    };
    let area_text = s.area.map(mode_text);

    let hdr_value = if s.hdr_ours {
        "ON".to_string()
    } else if s.hdr_elsewhere {
        "On".to_string()
    } else {
        unset("Off")
    };
    let held = format!("Held off: {} is running", s.recorder.as_deref().unwrap_or_default());
    let hdr_desc = if s.hdr_ours {
        "Turned on by Display Switch"
    } else if s.hdr_elsewhere {
        "Turned on outside Display Switch"
    } else if s.paused {
        "Paused"
    } else if !s.hdr_supported {
        "No HDR display"
    } else if game && s.game_hdr && s.recorder.is_some() {
        &held
    } else if game && !s.game_hdr {
        "Not on for this game"
    } else if game {
        "Not switched"
    } else {
        "On while a game from the list runs"
    };

    let bright = s.brightness >= 0;
    let bright_value = if bright {
        format!("{} of 100", s.brightness)
    } else {
        unset("Windows'")
    };
    let bright_desc = if bright {
        "Desktop and SDR menus"
    } else if s.paused {
        "Paused"
    } else if s.brightness_left {
        "Your level, left as you set it"
    } else if game && s.game_brightness {
        "Only while HDR is on"
    } else if game {
        "Windows' own level"
    } else {
        "Set per game, while HDR is on"
    };

    let centred = if s.area_detail.is_empty() {
        "Centred".to_string()
    } else {
        format!("Centred, {}", s.area_detail)
    };
    let area_desc = if s.area.is_some() {
        &centred
    } else if s.paused {
        "Paused"
    } else if game && s.game_area {
        "Not switched"
    } else if game {
        "Not set for this game"
    } else {
        "Set per game: a smaller, centred picture"
    };

    let over = format!("Stretched over {}", area_text.as_deref().unwrap_or("the area"));
    let stretch_desc = if s.stretch.is_some() && s.stretch_lost {
        "The game set its own mode since"
    } else if s.stretch.is_some() {
        &over
    } else if s.paused {
        "Paused"
    } else if game && s.game_stretch {
        "Not switched"
    } else if game {
        "Not set for this game"
    } else {
        "Set per game, over its area"
    };

    let scaling = s.scaling_taken || s.scaling_stray;
    let scaling_value = if scaling {
        "No scaling"
    } else if game || s.area.is_some() {
        "Unchanged"
    } else {
        NO_VALUE
    };
    let scaling_desc = if s.scaling_taken {
        "Set automatically, put back after"
    } else if s.scaling_stray {
        "Still to be put back"
    } else if s.stretch.is_some() {
        "Not needed for a stretch"
    } else if s.paused {
        "Paused"
    } else if s.area.is_some() {
        "Left alone: it already centres"
    } else {
        "Set with a competitive area"
    };

    [
        layer("hdr", "HDR", s.hdr_ours, hdr_value, hdr_desc),
        layer("bright", "SDR brightness", bright, bright_value, bright_desc),
        layer(
            "area",
            "Competitive area",
            s.area.is_some(),
            area_text.clone().unwrap_or_else(|| unset("Off")),
            area_desc,
        ),
        layer(
            "stretch",
            "Stretch",
            s.stretch.is_some(),
            s.stretch.map(mode_text).unwrap_or_else(|| unset("Off")),
            stretch_desc,
        ),
        layer("scaling", "NVIDIA scaling", scaling, scaling_value.to_string(), scaling_desc),
    ]
}

/// The Live tab's title and the line under it. Title: the running game, or Paused, Switching back (the wait after
/// it closed), No HDR display or Waiting for a game. The line: the monitor when known, then when things go back.
/// hotkey: the pause shortcut as written, "Ctrl+Alt+H".
pub fn live_status(s: &LiveState, hotkey: &str) -> (String, String) {
    if s.paused {
        return ("Paused".to_string(), format!("Nothing switches · {hotkey} resumes"));
    }
    let counting = s.grace_left >= 0;
    let title = match &s.game {
        Some(game) => game,
        None if counting => "Switching back",
        None if !s.hdr_supported => "No HDR display",
        None => "Waiting for a game",
    };
    let (game, to) = (s.game.is_some(), s.back_to.as_deref().unwrap_or("SDR"));
    let what = if counting {
        format!("back to {to} in {}s", s.grace_left.max(1))
    } else if game && (s.hdr_ours || s.area.is_some()) {
        format!("back to {to} {} s after it closes", s.delay)
    } else if game && s.recorder.is_some() && s.game_hdr {
        "HDR held off while recording".to_string()
    } else if game {
        "Nothing switched".to_string()
    } else if !s.hdr_supported {
        "Check Windows display settings".to_string()
    } else if s.hdr_elsewhere {
        "HDR is on, turned on outside Display Switch".to_string()
    } else {
        "HDR off".to_string()
    };
    let sub = match &s.screen {
        Some(screen) if game || counting => format!("{screen} · {what}"),
        _ => what,
    };
    (title.to_string(), sub)
}

#[cfg(test)]
pub mod tests {
    use super::super::sizes::tests::{any_mode, at};
    use super::*;
    use crate::prop::{for_all, for_all_holds, Gen};

    const HOTKEY: &str = "Ctrl+Alt+H";

    /// "hdr=ON*" …: each layer's value, a star when it is in effect.
    pub fn layers(s: &LiveState) -> String {
        let parts: Vec<String> = live_layers(s)
            .iter()
            .map(|l| format!("{}={}{}", l.key, l.value, if l.active { "*" } else { "" }))
            .collect();
        parts.join(" ")
    }

    fn desc(s: &LiveState, key: &str) -> String {
        live_layers(s)
            .into_iter()
            .find(|l| l.key == key)
            .map(|l| l.desc)
            .unwrap_or_default()
    }

    pub fn status(s: &LiveState) -> String {
        let (title, sub) = live_status(s, HOTKEY);
        format!("{title} | {sub}")
    }

    fn game(name: &str) -> Option<String> {
        Some(name.to_string())
    }

    // ---- the tabs ----

    #[test]
    fn flyout_tabs_cycle() {
        assert_eq!(Tab::Games, next_tab(Tab::Live, 1), "Ctrl+Tab on Live: Games");
        assert_eq!(Tab::Settings, next_tab(Tab::Games, 1), "Ctrl+Tab on Games: Settings");
        assert_eq!(Tab::Live, next_tab(Tab::Settings, 1), "Ctrl+Tab on Settings: round to Live");
        assert_eq!(Tab::Settings, next_tab(Tab::Live, -1), "Ctrl+Shift+Tab on Live: round to Settings");
        assert_eq!(Tab::Live, next_tab(Tab::Games, -1), "Left on Games: Live");
        let mut t = Tab::Games;
        for _ in 0..3 {
            t = next_tab(t, 1);
        }
        assert_eq!(Tab::Games, t, "three steps: back where it started");
    }

    #[test]
    fn flyout_opens_on_live_when_something_runs() {
        assert_eq!(
            Tab::Live,
            opening_tab(true, false, Tab::Settings),
            "a game runs: Live, whatever was used last"
        );
        assert_eq!(
            Tab::Live,
            opening_tab(false, true, Tab::Games),
            "paused, counting down or held for a recorder: Live"
        );
        assert_eq!(
            Tab::Games,
            opening_tab(false, false, Tab::Games),
            "nothing going on: the tab used last"
        );
        assert_eq!(Tab::Settings, opening_tab(false, false, Tab::Settings), "… Settings too");
        assert_eq!(Tab::Live, opening_tab(false, false, Tab::Live), "first time: Live");
    }

    // ---- Live: the layer stack and the status line ----

    #[test]
    fn live_idle() {
        let mut s = LiveState::default();
        assert_eq!(
            "hdr=— bright=— area=— stretch=— scaling=—",
            layers(&s),
            "no game: every layer dimmed, a dash"
        );
        assert_eq!("Waiting for a game | HDR off", status(&s), "the status");
        assert_eq!(
            "HDR,SDR brightness,Competitive area,Stretch,NVIDIA scaling",
            live_layers(&s).map(|l| l.title).join(","),
            "the order of the stack"
        );
        s.hdr_elsewhere = true;
        assert_eq!(
            Some("hdr=On"),
            layers(&s).split(' ').next(),
            "HDR turned on in Windows: On, but not lit"
        );
        assert_eq!(
            "Waiting for a game | HDR is on, turned on outside Display Switch",
            status(&s),
            "… and said so"
        );
        let none = LiveState {
            hdr_supported: false,
            ..LiveState::default()
        };
        assert_eq!("No HDR display | Check Windows display settings", status(&none), "no HDR display");
    }

    #[test]
    fn live_hdr_game_with_brightness() {
        let mut s = LiveState {
            game: game("Cyberpunk 2077"),
            game_hdr: true,
            game_brightness: true,
            hdr_ours: true,
            brightness: 40,
            back_to: game("SDR"),
            screen: game("LG 27GR95QE"),
            ..LiveState::default()
        };
        assert_eq!(
            "hdr=ON* bright=40 of 100* area=Off stretch=Off scaling=Unchanged",
            layers(&s),
            "HDR and the game's SDR brightness"
        );
        assert_eq!("Turned on by Display Switch", desc(&s, "hdr"), "who turned HDR on");
        assert_eq!("Not set for this game", desc(&s, "area"), "no competitive area for it");
        assert_eq!(
            "Cyberpunk 2077 | LG 27GR95QE · back to SDR 3 s after it closes",
            status(&s),
            "the game, its screen and the wait"
        );
        s.delay = 30;
        assert_eq!(
            "Cyberpunk 2077 | LG 27GR95QE · back to SDR 30 s after it closes",
            status(&s),
            "the wait chosen in Settings"
        );
        s.brightness = -1;
        s.brightness_left = true;
        assert_eq!(
            Some("bright=Windows'"),
            layers(&s).split(' ').nth(1),
            "the slider moved by hand: Windows' own"
        );
        assert_eq!("Your level, left as you set it", desc(&s, "bright"), "… and why");
    }

    #[test]
    fn live_competitive_and_stretch() {
        let mut s = LiveState {
            game: game("VALORANT"),
            game_hdr: true,
            game_area: true,
            game_stretch: true,
            hdr_ours: true,
            back_to: game("SDR"),
            area: Some(at(2368, 1332, 240)),
            stretch: Some(at(1776, 1332, 240)),
            area_detail: "92.5 % · 24.5″".to_string(),
            ..LiveState::default()
        };
        assert_eq!(
            "hdr=ON* bright=Windows' area=2368 × 1332* stretch=1776 × 1332* scaling=Unchanged",
            layers(&s),
            "area and stretch in effect, scaling left alone"
        );
        assert_eq!("Centred, 92.5 % · 24.5″", desc(&s, "area"), "how much of the panel");
        assert_eq!("Stretched over 2368 × 1332", desc(&s, "stretch"), "stretched over the area");
        assert_eq!("Not needed for a stretch", desc(&s, "scaling"), "why scaling is unchanged");
        s.stretch_lost = true;
        assert_eq!(
            "The game set its own mode since",
            desc(&s, "stretch"),
            "the game's own mode took over"
        );
        let area = LiveState {
            game: game("cs2.exe"),
            game_area: true,
            area: Some(at(2368, 1332, 240)),
            back_to: game("2560 × 1440"),
            ..LiveState::default()
        };
        assert_eq!(
            "hdr=Off bright=Windows' area=2368 × 1332* stretch=Off scaling=Unchanged",
            layers(&area),
            "an area alone, no HDR for the game"
        );
        assert_eq!(
            "cs2.exe | back to 2560 × 1440 3 s after it closes",
            status(&area),
            "the desktop's resolution comes back"
        );
        assert_eq!("Left alone: it already centres", desc(&area, "scaling"));
    }

    #[test]
    fn live_scaling_taken() {
        let s = LiveState {
            game: game("Counter-Strike 2"),
            game_area: true,
            area: Some(at(2368, 1332, 240)),
            scaling_taken: true,
            back_to: game("2560 × 1440"),
            ..LiveState::default()
        };
        let scaling = &live_layers(&s)[4];
        assert!(scaling.active && scaling.value == "No scaling", "No scaling, set by this app");
        assert_eq!("Set automatically, put back after", desc(&s, "scaling"), "… and put back");
        let stray = LiveState {
            scaling_stray: true,
            ..LiveState::default()
        };
        let scaling = &live_layers(&stray)[4];
        assert!(scaling.active && scaling.value == "No scaling", "still to put back, no game");
        assert_eq!("Still to be put back", desc(&stray, "scaling"), "… said so");
    }

    #[test]
    fn live_grace_countdown() {
        let mut s = LiveState {
            hdr_ours: true,
            grace_left: 2,
            back_to: game("SDR"),
            screen: game("LG 27GR95QE"),
            area: Some(at(2368, 1332, 240)),
            scaling_taken: true,
            ..LiveState::default()
        };
        assert_eq!("Switching back | LG 27GR95QE · back to SDR in 2s", status(&s), "the countdown");
        assert_eq!(
            "hdr=ON* bright=— area=2368 × 1332* stretch=— scaling=No scaling*",
            layers(&s),
            "what is still switched, until it goes back"
        );
        s.grace_left = 0;
        assert_eq!("Switching back | LG 27GR95QE · back to SDR in 1s", status(&s), "never says 0s");
        let mode = LiveState {
            grace_left: 10,
            back_to: game("2560 × 1440"),
            area: Some(at(2368, 1332, 240)),
            ..LiveState::default()
        };
        assert_eq!(
            "Switching back | back to 2560 × 1440 in 10s",
            status(&mode),
            "a resolution alone: the desktop's comes back"
        );
    }

    #[test]
    fn live_paused() {
        let s = LiveState {
            paused: true,
            game: game("Counter-Strike 2"),
            game_hdr: true,
            game_area: true,
            game_brightness: true,
            ..LiveState::default()
        };
        assert_eq!(
            "Paused | Nothing switches · Ctrl+Alt+H resumes",
            status(&s),
            "paused, a game running"
        );
        assert_eq!(
            "hdr=Off bright=Windows' area=Off stretch=Off scaling=Unchanged",
            layers(&s),
            "everything went back"
        );
        assert_eq!("Paused", desc(&s, "hdr"), "the reason on each layer");
        let idle = LiveState {
            paused: true,
            ..LiveState::default()
        };
        assert_eq!("Paused | Nothing switches · Ctrl+Alt+H resumes", status(&idle), "paused, no game");
    }

    #[test]
    fn live_recording_hold() {
        let mut s = LiveState {
            game: game("Counter-Strike 2"),
            game_hdr: true,
            game_area: true,
            area: Some(at(2368, 1332, 240)),
            scaling_taken: true,
            recording_on: true,
            recorder: game("OBS Studio"),
            back_to: game("2560 × 1440"),
            ..LiveState::default()
        };
        assert_eq!(
            "hdr=Off bright=Windows' area=2368 × 1332* stretch=Off scaling=No scaling*",
            layers(&s),
            "HDR held off, the area still on"
        );
        assert_eq!("Held off: OBS Studio is running", desc(&s, "hdr"), "who holds HDR off");
        assert_eq!(
            "Counter-Strike 2 | back to 2560 × 1440 3 s after it closes",
            status(&s),
            "the status"
        );
        s.area = None;
        s.scaling_taken = false;
        assert_eq!(
            "Counter-Strike 2 | HDR held off while recording",
            status(&s),
            "nothing switched at all: why"
        );
    }

    // ---- the property checks ----

    // The flyout became three tabs. Ctrl+Tab goes round them and Ctrl+Shift+Tab back the same way, and it opens on
    // Live whenever a game runs or something is held, else on the tab used last (19a5282).
    #[test]
    fn prop_ui_flyout_tabs_go_round() {
        let n = TABS.len() as i64;
        for_all(
            "Ctrl+Tab then Ctrl+Shift+Tab is back on the same tab, and as many steps as there are tabs goes once round",
            0,
            |g| {
                let start = TABS[g.int(0, n - 1) as usize];
                (start, if g.bool() { 1 } else { -1 }, g.int(1, 40), g.int(1, 9) as i32)
            },
            |&(start, dir, rounds, far)| {
                if next_tab(next_tab(start, dir), -dir) != start {
                    return Some("there and back is another tab".to_string());
                }
                if next_tab(start, dir) == start {
                    return Some("a step stays where it is".to_string());
                }
                if next_tab(start, dir * far) != next_tab(start, dir) {
                    return Some(format!("a step of {} is not one step", dir * far));
                }
                let mut t = start;
                let mut seen = std::collections::HashSet::new();
                for _ in 0..rounds * n {
                    t = next_tab(t, dir);
                    seen.insert(t);
                }
                if t != start {
                    return Some(format!("{} steps end on {t:?}", rounds * n));
                }
                (seen.len() != TABS.len()).then(|| "a round misses a tab".to_string())
            },
        );

        for_all_holds(
            "the flyout opens on Live when a game runs or something is held, and only then leaves the tab used last",
            0,
            |g| (g.int(0, 1) == 1, g.int(0, 1) == 1, TABS[g.int(0, n - 1) as usize]),
            |&(running, held, last)| opening_tab(running, held, last) == if running || held { Tab::Live } else { last },
        );
        assert_eq!(Tab::Live, next_tab(Tab::Settings, i32::MAX), "any step, however far, is one step");
        assert_eq!(Tab::Settings, next_tab(Tab::Live, i32::MIN));
        assert_eq!(Tab::Games, next_tab(Tab::Games, 0), "no direction: it stays");
    }

    fn any_live(g: &mut Gen) -> LiveState {
        let pick_name = |g: &mut Gen, names: &[&str]| g.pick(names).to_string();
        LiveState {
            paused: g.one_in(4),
            hdr_supported: !g.one_in(6),
            hdr_ours: g.bool(),
            hdr_elsewhere: g.one_in(4),
            game: if g.one_in(3) {
                None
            } else {
                Some(pick_name(g, &["Counter-Strike 2", "VALORANT", "cs2.exe", "Cyberpunk 2077"]))
            },
            game_hdr: g.bool(),
            game_brightness: g.bool(),
            game_area: g.bool(),
            game_stretch: g.bool(),
            screen: if g.bool() {
                Some(pick_name(g, &["LG 27GR95QE", "DELL U2723QE"]))
            } else {
                None
            },
            delay: g.pick(&[0, 3, 10, 30]),
            grace_left: if g.bool() { -1 } else { g.int(0, 30) as i32 },
            back_to: g.pick(&[None, Some("SDR"), Some("2560 × 1440")]).map(str::to_string),
            brightness: if g.bool() { -1 } else { g.int(0, 100) as i32 },
            brightness_left: g.one_in(4),
            area: if g.bool() { Some(any_mode(g)) } else { None },
            stretch: if g.one_in(3) { Some(any_mode(g)) } else { None },
            stretch_lost: g.one_in(4),
            area_detail: if g.bool() { "92.5 % · 24.5″" } else { "" }.to_string(),
            scaling_taken: g.one_in(3),
            scaling_stray: g.one_in(5),
            recording_on: g.bool(),
            recorder: if g.one_in(3) {
                Some(pick_name(g, &["OBS Studio", "Streamlabs"]))
            } else {
                None
            },
        }
    }

    // Live shows what is switched now as five layers. They always come in the order they apply, and a layer is lit
    // only when the app has it in effect: what a game merely has set, a pause or a recorder's hold never lights
    // one – so in the countdown after a game an SDR brightness already put back isn't shown (19a5282, b63299f).
    #[test]
    fn prop_ui_live_layers_lit_only_in_effect() {
        for_all(
            "Live's five layers come in the same order in every state, lit exactly when the app has them in effect, with that value",
            0,
            any_live,
            |s| {
                let layers = live_layers(s);
                if layers.each_ref().map(|l| l.key) != ["hdr", "bright", "area", "stretch", "scaling"] {
                    return Some(format!("the layers: {:?}", layers.each_ref().map(|l| l.key)));
                }
                if layers.each_ref().map(|l| l.title) != ["HDR", "SDR brightness", "Competitive area", "Stretch", "NVIDIA scaling"] {
                    return Some(format!("the titles: {:?}", layers.each_ref().map(|l| l.title)));
                }
                let game = s.game.is_some();
                let unset = |with_game: &str| if game { with_game } else { NO_VALUE }.to_string();
                let in_effect = [
                    s.hdr_ours,
                    s.brightness >= 0,
                    s.area.is_some(),
                    s.stretch.is_some(),
                    s.scaling_taken || s.scaling_stray,
                ];
                let lit = [
                    "ON".to_string(),
                    format!("{} of 100", s.brightness),
                    s.area.map(mode_text).unwrap_or_default(),
                    s.stretch.map(mode_text).unwrap_or_default(),
                    "No scaling".to_string(),
                ];
                let unlit = [
                    if s.hdr_elsewhere { "On".to_string() } else { unset("Off") },
                    unset("Windows'"),
                    unset("Off"),
                    unset("Off"),
                    if game || s.area.is_some() { "Unchanged" } else { NO_VALUE }.to_string(),
                ];
                for (i, l) in layers.iter().enumerate() {
                    if l.active != in_effect[i] {
                        return Some(format!(
                            "{} is {} and {}",
                            l.key,
                            if l.active { "lit" } else { "not lit" },
                            if in_effect[i] { "in effect" } else { "not in effect" }
                        ));
                    }
                    let want = if in_effect[i] { &lit[i] } else { &unlit[i] };
                    if &l.value != want {
                        return Some(format!("{} says {}, not {want}", l.key, l.value));
                    }
                    if l.desc.is_empty() {
                        return Some(format!("{} explains nothing", l.key));
                    }
                }
                // Why a layer isn't lit: paused says so; a recorder holding HDR off is named.
                if s.paused {
                    for i in 0..4 {
                        if !in_effect[i] && !(i == 0 && s.hdr_elsewhere) && layers[i].desc != "Paused" {
                            return Some(format!("{} while paused: {}", layers[i].key, layers[i].desc));
                        }
                    }
                }
                let held = !s.hdr_ours && !s.hdr_elsewhere && !s.paused && s.hdr_supported && game && s.game_hdr;
                if let Some(recorder) = s.recorder.as_ref().filter(|_| held) {
                    if layers[0].desc != format!("Held off: {recorder} is running") {
                        return Some(format!("HDR held off for a recorder: {}", layers[0].desc));
                    }
                }
                // NVIDIA scaling under a stretch that needs none.
                (s.stretch.is_some() && !s.scaling_taken && !s.scaling_stray && layers[4].desc != "Not needed for a stretch")
                    .then(|| format!("scaling under a stretch: {}", layers[4].desc))
            },
        );
    }

    // The status line: the countdown back to SDR is said only while the wait runs, never as "0s", and never while
    // paused (19a5282; the wait and the pause are 04aeb90's).
    #[test]
    fn prop_ui_live_status_counts_down_only_while_waiting() {
        /// The line ends " in <digits>s".
        fn ends_in_a_countdown(sub: &str) -> bool {
            let Some(rest) = sub.strip_suffix('s') else { return false };
            let digits = rest.len() - rest.trim_end_matches(|c: char| c.is_ascii_digit()).len();
            digits > 0 && rest[..rest.len() - digits].ends_with(" in ")
        }
        for_all(
            "Live's status says the countdown exactly while the wait runs and the app isn't paused, with at least 1s left",
            0,
            any_live,
            |s| {
                let (title, sub) = live_status(s, HOTKEY);
                if title.is_empty() || sub.is_empty() {
                    return Some("an empty status".to_string());
                }
                let counting = !s.paused && s.grace_left >= 0;
                let countdown = format!("back to {} in {}s", s.back_to.as_deref().unwrap_or("SDR"), s.grace_left.max(1));
                let says = sub.ends_with(&countdown);
                if counting != says {
                    return Some(format!(
                        "\"{title} | {sub}\" {}",
                        if says { "counts down" } else { "doesn't count down" }
                    ));
                }
                if !counting && ends_in_a_countdown(&sub) {
                    return Some(format!("\"{sub}\" counts down"));
                }
                if sub.ends_with(" in 0s") {
                    return Some(format!("\"{sub}\" says 0s"));
                }
                if s.paused {
                    return (title != "Paused").then(|| format!("paused, and the title is {title}"));
                }
                let want = s.game.as_deref().unwrap_or(if counting {
                    "Switching back"
                } else if !s.hdr_supported {
                    "No HDR display"
                } else {
                    "Waiting for a game"
                });
                if title != want {
                    return Some(format!("the title is {title}"));
                }
                let screen = s.screen.as_ref()?;
                ((s.game.is_some() || counting) != sub.starts_with(&format!("{screen} · ")))
                    .then(|| format!("the monitor's name in \"{sub}\""))
            },
        );
    }
}
