//! The made-up state of the C# render harness (`--render-flyout --state …`), as a snapshot: one 1440p display, ten
//! games and six states of the app. The checks here hold the model to what the C# flyout shows for it, and the
//! drawing's pictures are made from it later.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use crate::contract::{fits, ActiveMode, AppInfo, Command, Display, Game, Host, Live, Mode, Settings, Snapshot, Update, UpdateStep};

const DISPLAY: &str = r"\\.\DISPLAY1";
const SCREEN: &str = "LG 27GR95QE";

fn mode(width: i32, height: i32, hz: i32) -> Mode {
    Mode { width, height, hz }
}

/// The programs with a window that the harness offers to add.
pub fn sample_programs() -> Vec<String> {
    ["discord", "obs64", "spotify"].map(String::from).to_vec()
}

/// The harness's state: running – Counter-Strike 2 with HDR, SDR brightness 40, a competitive area and No scaling;
/// stretch – VALORANT stretched over its area; grace – it closed, back to SDR in 2 s; recording – OBS keeps HDR
/// off; paused; anything else: idle.
pub fn sample(state: &str) -> Snapshot {
    let desktop = mode(2560, 1440, 240);
    // (exe, label, HDR, SDR brightness, area, stretch), in the order of the lists: with HDR, then never.
    let games = [
        ("cs2", "Steam: Counter-Strike 2", true, Some(40), Some(mode(2368, 1332, 0)), None),
        ("cyberpunk2077", "Steam: Cyberpunk 2077", true, Some(60), None, None),
        ("eldenring", "Steam: ELDEN RING", true, None, None, None),
        (
            "valorant",
            "Riot: VALORANT",
            true,
            None,
            Some(mode(2368, 1332, 0)),
            Some(mode(1776, 1332, 0)),
        ),
        // Not among the display's modes: a setup hint.
        ("r5apex", "EA: Apex Legends", true, None, Some(mode(2304, 1296, 240)), None),
        ("bg3", "GOG: Baldur's Gate 3", true, None, None, None),
        ("forzahorizon5", "Xbox: Forza Horizon 5", true, Some(30), None, None),
        ("helldivers2", "Steam: HELLDIVERS 2", true, None, None, None),
        ("hades2", "Steam: Hades II", false, None, None, None),
        ("stardewvalley", "added by hand", false, None, Some(mode(1920, 1080, 0)), None),
    ];
    let playing = match state {
        "running" | "recording" | "paused" => Some("cs2"),
        "stretch" => Some("valorant"),
        _ => None,
    };
    let stretched = state == "stretch";
    let ours = matches!(state, "running" | "stretch" | "grace");
    // What the app switched for the game: its area, or its own resolution stretched over the area.
    let active = (ours || state == "recording").then(|| ActiveMode {
        display: DISPLAY.to_string(),
        mode: if stretched { mode(1776, 1332, 240) } else { mode(2368, 1332, 240) },
        area: stretched.then(|| mode(2368, 1332, 240)),
        back: desktop,
        scaling_taken: !stretched,
        stretch_lost: false,
    });
    Snapshot {
        app: AppInfo {
            version: crate::VERSION.to_string(),
            hotkey_text: crate::tray::HOTKEY_TEXT.to_string(),
            hotkey_registered: true,
            data_dir: r"C:\Sample\HdrSwitch".to_string(),
            games_file: r"C:\Sample\HdrSwitch\games.txt".to_string(),
            resolutions_file: r"C:\Sample\HdrSwitch\resolutions.txt".to_string(),
            brightness_file: r"C:\Sample\HdrSwitch\brightness.txt".to_string(),
            switch_log_file: r"C:\Sample\HdrSwitch\switch.log".to_string(),
        },
        settings: Settings {
            delay_secs: 3,
            sdr_while_recording: state == "recording",
            start_with_windows: true,
        },
        live: Live {
            paused: state == "paused",
            hdr_supported: true,
            hdr_on: ours,
            hdr_ours: ours,
            game: playing.map(String::from),
            screen: active.is_some().then(|| SCREEN.to_string()),
            grace_left_ms: (state == "grace").then_some(2000),
            brightness: (state == "running").then_some(40),
            brightness_left: false,
            active,
            scaling_stray: false,
            recorder: (state == "recording").then(|| "OBS Studio".to_string()),
            steam_starting: false,
        },
        games: games
            .into_iter()
            .map(|(exe, label, hdr, brightness, area, stretch)| Game {
                exe: exe.to_string(),
                // The name shown is the launcher's, after its colon; a game added by hand has only its exe's.
                name: label
                    .split_once(": ")
                    .map_or_else(|| format!("{exe}.exe"), |(_, name)| name.to_string()),
                label: label.to_string(),
                hdr,
                running: playing == Some(exe),
                brightness,
                area,
                stretch,
                problem: None,
                display: DISPLAY.to_string(),
            })
            .collect(),
        displays: vec![Display {
            gdi: DISPLAY.to_string(),
            name: SCREEN.to_string(),
            primary: true,
            panel: Some(mode(2560, 1440, 240)),
            current: Some(desktop),
            inches: 26.5,
            // 2072 × 1296 only at 239 Hz (the same rate, as Windows rounds it for that size), and two sizes at
            // lower rates only.
            modes: [
                (2368, 1332, 240),
                (2072, 1296, 239),
                (1920, 1080, 240),
                (1920, 1080, 60),
                (1920, 1440, 240),
                (1776, 1332, 240),
                (1600, 900, 240),
                (1280, 960, 240),
                (1280, 720, 60),
                (1280, 720, 120),
                (1024, 768, 60),
            ]
            .map(|(w, h, hz)| mode(w, h, hz))
            .to_vec(),
            nvidia: true,
        }],
        scanning: false,
        update: Some(Update {
            version: "1.9.0".to_string(),
            step: UpdateStep::Ready,
            note: None,
        }),
        notice: None,
        windows_sdr_level: Some(20),
    }
}

// ---- the sample as a host: `--flyout-sample` and the flyout's checks ----
//
// The flyout's commands change the sample in memory, as the engine would change its state, and the next snapshot
// shows that. No engine, no files written, no registry: only what the flyout sees.

thread_local! {
    /// The sample the host serves, and when it was made: the countdown runs on from there.
    static HELD: RefCell<(Snapshot, Instant)> = RefCell::new((Snapshot::default(), Instant::now()));
    static EXIT: Cell<bool> = const { Cell::new(false) };
}

/// Serves this snapshot from now on.
pub fn hold(snap: Snapshot) {
    HELD.set((snap, Instant::now()));
}

/// A `Host` over the held sample.
pub fn host() -> Host {
    Host {
        snapshot: held,
        send: apply_held,
        programs: sample_programs,
    }
}

/// Exit was sent: the sample run ends.
pub fn exit_asked() -> bool {
    EXIT.get()
}

fn held() -> Snapshot {
    HELD.with_borrow(|(snap, since)| {
        let mut snap = snap.clone();
        let gone = i32::try_from(since.elapsed().as_millis()).unwrap_or(i32::MAX);
        if let Some(left) = &mut snap.live.grace_left_ms {
            *left = left.saturating_sub(gone).max(0);
        }
        snap
    })
}

fn apply_held(cmd: Command) {
    if HELD.with_borrow_mut(|(snap, _)| apply(snap, &cmd)) {
        EXIT.set(true);
    }
}

/// The sample's files in this folder (`HDRSWITCH_DATA` in a test run), so what opens them finds them there.
pub fn in_dir(snap: &mut Snapshot, dir: &str) {
    let file = |name: &str| std::path::Path::new(dir).join(name).to_string_lossy().into_owned();
    let app = &mut snap.app;
    app.data_dir = dir.to_string();
    app.games_file = file("games.txt");
    app.resolutions_file = file("resolutions.txt");
    app.brightness_file = file("brightness.txt");
    app.switch_log_file = file("display.log");
}

/// What the engine would do with a command, done to the sample. True: Exit.
pub fn apply(snap: &mut Snapshot, cmd: &Command) -> bool {
    match cmd {
        Command::SetPaused(on) => snap.live.paused = *on,
        Command::SetSdrWhileRecording(on) => snap.settings.sdr_while_recording = *on,
        Command::SetDelay(secs) => snap.settings.delay_secs = *secs,
        Command::SetStartWithWindows(on) => snap.settings.start_with_windows = *on,
        Command::ScanForGames => snap.scanning = true,
        Command::InstallUpdate => {
            if let Some(u) = &mut snap.update {
                u.step = UpdateStep::Downloading;
            }
        }
        Command::Exit => return true,
        Command::SetGameHdr { exe, on } => game(snap, exe).hdr = *on,
        Command::SetBrightness { exe, level } => game(snap, exe).brightness = *level,
        Command::SetArea { exe, mode } => {
            let g = game(snap, exe);
            g.area = *mode;
            // A stretch only lives inside its area (`StretchOf`).
            g.stretch = g.stretch.filter(|s| mode.is_some_and(|a| fits(*s, a)));
        }
        Command::SetStretch { exe, mode } => {
            let g = game(snap, exe);
            g.stretch = mode.filter(|s| g.area.is_some_and(|a| fits(*s, a)));
        }
    }
    false
}

/// The library's game, or a program added by hand under its exe's name, as `DisplayName` gives it.
fn game<'a>(snap: &'a mut Snapshot, exe: &str) -> &'a mut Game {
    let i = match snap.games.iter().position(|g| g.exe == exe) {
        Some(i) => i,
        None => {
            let display = snap.displays.iter().find(|d| d.primary).map_or(String::new(), |d| d.gdi.clone());
            snap.games.push(Game {
                exe: exe.to_string(),
                name: format!("{exe}.exe"),
                label: "added by hand".to_string(),
                display,
                ..Game::default()
            });
            snap.games.len() - 1
        }
    };
    &mut snap.games[i]
}

#[cfg(test)]
pub mod tests {
    use super::super::games::tests::cards;
    use super::super::games::*;
    use super::super::live::tests::layers;
    use super::super::live::*;
    use super::super::panel::flyout_file;
    use super::super::sizes::tests::rows;
    use super::super::sizes::{area_label, area_preview, mode_text};
    use super::*;
    use crate::prop::{for_all, Gen, LOWER, WORD};

    const CENTRED: &str = "Centred, 92.5 % · 24.5″";

    /// A layer of Live: its title, line, value and whether it is lit.
    type Layer = (&'static str, String, String, bool);

    /// Live as the flyout shows it for a snapshot: the title, the line under it, and the five layers.
    fn live(snap: &Snapshot) -> (String, String, Vec<Layer>) {
        let s = live_state(snap, 0);
        let (title, line) = live_status(&s, &snap.app.hotkey_text);
        let rows = live_layers(&s).into_iter().map(|l| (l.title, l.desc, l.value, l.active)).collect();
        (title, line, rows)
    }

    fn check_live(state: &str, title: &str, line: &str, want: [(&str, &str, bool); 5]) {
        let (got_title, got_line, got) = live(&sample(state));
        assert_eq!((title, line), (got_title.as_str(), got_line.as_str()), "{state}: the status");
        let titles = ["HDR", "SDR brightness", "Competitive area", "Stretch", "NVIDIA scaling"];
        for (i, (desc, value, active)) in want.into_iter().enumerate() {
            let (t, d, v, a) = &got[i];
            assert_eq!(
                (titles[i], desc, value, active),
                (*t, d.as_str(), v.as_str(), *a),
                "{state}: layer {i}"
            );
        }
    }

    // ---- the six states on Live ----

    #[test]
    fn sample_running_on_live() {
        check_live(
            "running",
            "Counter-Strike 2",
            "LG 27GR95QE · back to SDR 3 s after it closes",
            [
                ("Turned on by Display Switch", "ON", true),
                ("Desktop and SDR menus", "40 of 100", true),
                (CENTRED, "2368 × 1332", true),
                ("Not set for this game", "Off", false),
                ("Set automatically, put back after", "No scaling", true),
            ],
        );
    }

    #[test]
    fn sample_stretch_on_live() {
        check_live(
            "stretch",
            "VALORANT",
            "LG 27GR95QE · back to SDR 3 s after it closes",
            [
                ("Turned on by Display Switch", "ON", true),
                ("Windows' own level", "Windows'", false),
                (CENTRED, "2368 × 1332", true),
                ("Stretched over 2368 × 1332", "1776 × 1332", true),
                ("Not needed for a stretch", "Unchanged", false),
            ],
        );
    }

    #[test]
    fn sample_grace_on_live() {
        check_live(
            "grace",
            "Switching back",
            "LG 27GR95QE · back to SDR in 2s",
            [
                ("Turned on by Display Switch", "ON", true),
                ("Set per game, while HDR is on", "—", false),
                (CENTRED, "2368 × 1332", true),
                ("Set per game, over its area", "—", false),
                ("Set automatically, put back after", "No scaling", true),
            ],
        );
        // The countdown runs on between snapshots, and never shows less than a second.
        let line = |since_ms| live_status(&live_state(&sample("grace"), since_ms), "Ctrl+Alt+H").1;
        assert_eq!("LG 27GR95QE · back to SDR in 2s", line(999));
        assert_eq!("LG 27GR95QE · back to SDR in 1s", line(1000));
        assert_eq!("LG 27GR95QE · back to SDR in 1s", line(5000));
    }

    #[test]
    fn sample_recording_on_live() {
        check_live(
            "recording",
            "Counter-Strike 2",
            "LG 27GR95QE · back to 2560 × 1440 3 s after it closes",
            [
                ("Held off: OBS Studio is running", "Off", false),
                ("Only while HDR is on", "Windows'", false),
                (CENTRED, "2368 × 1332", true),
                ("Not set for this game", "Off", false),
                ("Set automatically, put back after", "No scaling", true),
            ],
        );
    }

    #[test]
    fn sample_paused_on_live() {
        check_live(
            "paused",
            "Paused",
            "Nothing switches · Ctrl+Alt+H resumes",
            [
                ("Paused", "Off", false),
                ("Paused", "Windows'", false),
                ("Paused", "Off", false),
                ("Paused", "Off", false),
                ("Paused", "Unchanged", false),
            ],
        );
    }

    #[test]
    fn sample_idle_on_live() {
        check_live(
            "idle",
            "Waiting for a game",
            "HDR off",
            [
                ("On while a game from the list runs", "—", false),
                ("Set per game, while HDR is on", "—", false),
                ("Set per game: a smaller, centred picture", "—", false),
                ("Set per game, over its area", "—", false),
                ("Set with a competitive area", "—", false),
            ],
        );
        assert_eq!(live(&sample("idle")), live(&sample("no such state")), "an unknown state is idle");
    }

    #[test]
    fn sample_opens_on_live_only_while_something_runs() {
        for (state, tab) in [
            ("running", Tab::Live),
            ("stretch", Tab::Live),
            ("grace", Tab::Live),
            ("recording", Tab::Live),
            ("idle", Tab::Settings),
        ] {
            assert_eq!(tab, opens_on(&sample(state), Tab::Settings), "{state}");
        }
    }

    // ---- the library ----

    fn exes(games: &[&Game]) -> Vec<String> {
        games.iter().map(|g| g.exe.clone()).collect()
    }

    #[test]
    fn sample_library() {
        let snap = sample("running");
        let all = library(&snap);
        let lines: Vec<(String, String)> = all.iter().map(|g| (g.exe.clone(), game_recipe(&game_info(&snap, g)))).collect();
        let want = [
            ("r5apex", "HDR · 2304 × 1296"),
            ("bg3", "HDR"),
            ("cs2", "HDR · SDR 40 · 2368 × 1332"),
            ("cyberpunk2077", "HDR · SDR 60"),
            ("eldenring", "HDR"),
            ("forzahorizon5", "HDR · SDR 30"),
            ("hades2", "Stays in SDR"),
            ("helldivers2", "HDR"),
            ("stardewvalley", "Stays in SDR · 1920 × 1080"),
            ("valorant", "HDR · 2368 × 1332 · stretched 4:3"),
        ];
        assert_eq!(want.map(|(exe, line)| (exe.to_string(), line.to_string())).to_vec(), lines);
        assert_eq!("8 with HDR · 10 games", library_footer(&all, all.len(), ""));
        assert_eq!(vec!["cs2"], exes(&all.iter().copied().filter(|g| g.running).collect::<Vec<_>>()));
        assert_eq!(vec!["discord", "obs64", "spotify"], sample_programs());
    }

    #[test]
    fn sample_library_search() {
        let snap = sample("idle");
        let all = library(&snap);
        for (search, found, footer) in [
            ("counter 2", vec!["cs2"], "1 of 10 games"),
            ("cs2.exe", vec!["cs2"], "1 of 10 games"),
            ("zzz", vec![], "0 of 10 games"),
            ("ELDEN", vec!["eldenring"], "1 of 10 games"),
            ("e 2", vec!["cs2", "cyberpunk2077", "hades2", "helldivers2"], "4 of 10 games"),
        ] {
            let shown = library_shown(&all, search);
            assert_eq!(found, exes(&shown), "{search}");
            assert_eq!(footer, library_footer(&all, shown.len(), search), "{search}");
        }
        assert_eq!("No games match “zzz”", library_empty("zzz", false));
    }

    // ---- the games' pages ----

    /// A page: the five cards (title, line, value, lit, can be changed), the picture's label, both size lists and
    /// the setup hint.
    struct Page {
        cards: Vec<(&'static str, String, String, bool, bool)>,
        label: String,
        launcher: Option<String>,
        area_rows: String,
        stretch_rows: String,
        hint: Option<String>,
    }

    fn page_of(snap: &Snapshot, exe: &str) -> Page {
        let game = snap.games.iter().find(|g| g.exe == exe).expect("a game of the sample");
        let info = game_info(snap, game);
        let (full, inches) = screen_now(snap, game);
        Page {
            cards: game_cards(&info)
                .into_iter()
                .map(|c| (c.title, c.desc, c.value, c.on, c.enabled))
                .collect(),
            label: area_label(info.area, full, inches),
            launcher: info.launcher,
            area_rows: rows(&size_list(snap, game, false)),
            stretch_rows: rows(&size_list(snap, game, true)),
            hint: page_hint(snap, game),
        }
    }

    fn check_cards(exe: &str, page: &Page, want: [(&str, &str, bool, bool); 5]) {
        let titles = ["HDR", "SDR brightness", "Competitive area", "Stretch", "NVIDIA scaling"];
        for (i, (desc, value, on, enabled)) in want.into_iter().enumerate() {
            let (t, d, v, o, e) = &page.cards[i];
            assert_eq!(
                (titles[i], desc, value, on, enabled),
                (*t, d.as_str(), v.as_str(), *o, *e),
                "{exe}: card {i}"
            );
        }
    }

    const AREA_ROWS: &str = "2368x1332@240 | 1920x1080@240 | 1600x900@240 | 1920x1440@240 | 2072x1296@239 | 1776x1332@240 | 1280x960@240 | 1280x720 (only at 60, 120 Hz) | 1024x768 (only at 60 Hz)";

    #[test]
    fn sample_page_cs2() {
        let page = page_of(&sample("running"), "cs2");
        check_cards(
            "cs2",
            &page,
            [
                ("On while it runs", "On", true, true),
                ("Desktop and SDR menus, while it runs", "40", true, true),
                (CENTRED, "2368 × 1332", true, true),
                ("A lower resolution over the area", "Off", false, true),
                ("Set to No scaling while it runs", "No scaling", true, false),
            ],
        );
        assert_eq!("2368 × 1332 · 24.5″", page.label);
        assert_eq!(Some("Steam"), page.launcher.as_deref());
        assert_eq!(AREA_ROWS, page.area_rows);
        assert_eq!(
            "2072x1296@239 | 1776x1332@240 | 1920x1080@240 | 1600x900@240 | 1280x960@240 | 1280x720 (only at 60, 120 Hz) | 1024x768 (only at 60 Hz)",
            page.stretch_rows
        );
        assert_eq!(None, page.hint);
    }

    #[test]
    fn sample_page_valorant() {
        let page = page_of(&sample("stretch"), "valorant");
        check_cards(
            "valorant",
            &page,
            [
                ("On while it runs", "On", true, true),
                ("Windows' own until you change it", "Windows'", false, true),
                (CENTRED, "2368 × 1332", true, true),
                ("Borderless games only", "1776 × 1332 · 4:3", true, true),
                ("Not needed: the stretch fills the area", "Not needed", false, false),
            ],
        );
        assert_eq!("2368 × 1332 · 24.5″", page.label);
        assert_eq!(Some("Riot"), page.launcher.as_deref());
        assert_eq!(AREA_ROWS, page.area_rows);
        assert_eq!(
            "2072x1296@239 | 1776x1332@240 | 1920x1080@240 | 1600x900@240 | 1280x960@240 | 1280x720 (only at 60, 120 Hz) | 1024x768 (only at 60 Hz)",
            page.stretch_rows
        );
        assert_eq!(None, page.hint);
    }

    #[test]
    fn sample_page_r5apex() {
        let snap = sample("idle");
        let page = page_of(&snap, "r5apex");
        check_cards(
            "r5apex",
            &page,
            [
                ("On while it runs", "On", true, true),
                ("Windows' own until you change it", "Windows'", false, true),
                ("Centred, 90.0 % · 23.9″", "2304 × 1296", true, true),
                ("A lower resolution over the area", "Off", false, true),
                ("Set to No scaling while it runs", "No scaling", true, false),
            ],
        );
        assert_eq!("2304 × 1296 · 23.9″", page.label);
        assert_eq!(Some("EA"), page.launcher.as_deref());
        assert_eq!(AREA_ROWS, page.area_rows);
        assert_eq!(
            "2072x1296@239 | 1920x1080@240 | 1600x900@240 | 1280x960@240 | 1280x720 (only at 60, 120 Hz) | 1024x768 (only at 60 Hz)",
            page.stretch_rows
        );
        // The display has no 2304 × 1296: it has to be created first.
        let game = &snap.games[4];
        assert!(!offered(&snap, game, mode(2304, 1296, 0), 240));
        assert!(!page.area_rows.contains("2304"));
        assert_eq!(
            Some("Create 2304 × 1296 at 240 Hz in NVIDIA Control Panel (Change resolution › Customize) before it can switch."),
            page.hint.as_deref()
        );
    }

    #[test]
    fn sample_page_stardewvalley() {
        let page = page_of(&sample("idle"), "stardewvalley");
        check_cards(
            "stardewvalley",
            &page,
            [
                ("Stays in SDR, never switched", "Never", false, true),
                ("Windows' own until you change it", "Windows'", false, true),
                ("Centred, 75.0 % · 19.9″", "1920 × 1080", true, true),
                ("A lower resolution over the area", "Off", false, true),
                ("Set to No scaling while it runs", "No scaling", true, false),
            ],
        );
        assert_eq!("1920 × 1080 · 19.9″", page.label);
        assert_eq!(Some("Added by hand"), page.launcher.as_deref());
        assert_eq!(AREA_ROWS, page.area_rows);
        assert_eq!(
            "1600x900@240 | 1280x960@240 | 1280x720 (only at 60, 120 Hz) | 1024x768 (only at 60 Hz)",
            page.stretch_rows
        );
        assert_eq!(None, page.hint);
    }

    #[test]
    fn sample_page_hades2() {
        let page = page_of(&sample("idle"), "hades2");
        check_cards(
            "hades2",
            &page,
            [
                ("Stays in SDR, never switched", "Never", false, true),
                ("Windows' own until you change it", "Windows'", false, true),
                ("A smaller, centred picture", "Off", false, true),
                ("Needs a competitive area", "Off", false, false),
                ("Not needed without an area", "Not needed", false, false),
            ],
        );
        assert_eq!("", page.label);
        assert_eq!(Some("Steam"), page.launcher.as_deref());
        assert_eq!(AREA_ROWS, page.area_rows);
        assert_eq!("", page.stretch_rows, "no area: nothing to stretch over");
        assert_eq!(None, page.hint);
    }

    // ---- what Windows can hand over on a bad day ----

    fn cs2(snap: &Snapshot) -> &Game {
        &snap.games[0]
    }

    #[test]
    fn no_displays_at_all() {
        let mut snap = sample("running");
        snap.displays.clear();
        let page = page_of(&snap, "cs2");
        assert_eq!(
            "hdr=On* bright=40* area=2368 × 1332* stretch=Off scaling=Not available!",
            cards(&game_info(&snap, cs2(&snap)))
        );
        assert_eq!("Centred", page.cards[2].1, "no panel to be a share of");
        assert_eq!("2368 × 1332", page.label);
        assert_eq!(("", ""), (page.area_rows.as_str(), page.stretch_rows.as_str()));
        assert_eq!((None, 0.0), screen_now(&snap, cs2(&snap)));
        assert_eq!(60, hz_for(&snap, cs2(&snap)), "no desktop rate to take: 60");
        assert_eq!(
            Some("The display has no 2368 × 1332 at 60 Hz. Create it as a custom resolution in the graphics driver first."),
            page.hint.as_deref()
        );
        // Live still has the mode to go back to, to say the area's share of.
        let (title, _, rows) = live(&snap);
        assert_eq!("Counter-Strike 2", title);
        assert_eq!("Centred, 92.5 %", rows[2].1);
        assert_eq!(
            "hdr=ON* bright=40 of 100* area=2368 × 1332* stretch=Off scaling=No scaling*",
            layers(&live_state(&snap, 0))
        );
    }

    #[test]
    fn a_game_on_a_display_that_is_gone() {
        let mut snap = sample("idle");
        snap.games[0].display = r"\\.\DISPLAY7".to_string();
        snap.games[3].display = String::new();
        for exe in ["cs2", "valorant"] {
            let page = page_of(&snap, exe);
            assert_eq!(
                ("Centred", "Not available"),
                (page.cards[2].1.as_str(), page.cards[4].2.as_str()),
                "{exe}"
            );
            assert_eq!(("", ""), (page.area_rows.as_str(), page.stretch_rows.as_str()), "{exe}");
            assert!(
                page.hint.is_some_and(|h| h.starts_with("The display has no 2368 × 1332 at 60 Hz.")),
                "{exe}"
            );
        }
        assert_eq!(
            None,
            page_of(&snap, "r5apex").hint.filter(|h| !h.starts_with("Create 2304")),
            "the others keep theirs"
        );
        assert_eq!(10, library(&snap).len());
    }

    #[test]
    fn an_area_or_a_panel_of_no_size() {
        let mut snap = sample("running");
        snap.games[0].area = Some(mode(0, 0, 0));
        snap.games[3].area = Some(mode(2368, 0, 0));
        snap.games[3].stretch = Some(mode(0, 1332, 0));
        let page = page_of(&snap, "cs2");
        assert_eq!(
            ("Centred, 0.0 % · 0.0″", "0 × 0"),
            (page.cards[2].1.as_str(), page.cards[2].2.as_str())
        );
        assert_eq!("0 × 0 · 0.0″", page.label);
        assert_eq!("HDR · SDR 40 · 0 × 0", game_recipe(&game_info(&snap, cs2(&snap))));
        assert_eq!("", page.stretch_rows, "nothing fits inside nothing");
        let page = page_of(&snap, "valorant");
        assert_eq!("0 × 1332 · 0:1", page.cards[3].2, "a shape of no width, as the C# app names it");
        assert_eq!("HDR · 2368 × 0 · stretched 0:1", game_recipe(&game_info(&snap, &snap.games[3])));
        for g in &snap.games {
            let (full, _) = screen_now(&snap, g);
            area_preview(full, g.area, g.stretch); // draws nothing sensible, and must not divide by nothing
        }

        // The panel itself of no size: nothing to be a share of.
        snap.displays[0].panel = Some(mode(0, 0, 0));
        snap.displays[0].current = None;
        let page = page_of(&snap, "r5apex");
        assert_eq!(("Centred", "2304 × 1296"), (page.cards[2].1.as_str(), page.label.as_str()));
        if let Some(a) = snap.live.active.as_mut() {
            a.mode = mode(0, 0, 0);
            a.back = mode(0, 0, 0);
        }
        let (_, line, rows) = live(&snap);
        assert_eq!("LG 27GR95QE · back to SDR 3 s after it closes", line);
        assert_eq!(("Centred", "0 × 0"), (rows[2].1.as_str(), rows[2].2.as_str()));
    }

    #[test]
    fn a_display_with_no_modes() {
        let mut snap = sample("idle");
        snap.displays[0].modes.clear();
        for exe in ["cs2", "valorant", "hades2"] {
            let page = page_of(&snap, exe);
            assert_eq!(("", ""), (page.area_rows.as_str(), page.stretch_rows.as_str()), "{exe}");
        }
        assert_eq!(
            Some("Create 2368 × 1332 at 240 Hz in NVIDIA Control Panel (Change resolution › Customize) before it can switch."),
            page_of(&snap, "cs2").hint.as_deref(),
            "nothing is offered, so the area has to be created"
        );
        assert_eq!(None, page_of(&snap, "hades2").hint, "a game without an area needs nothing");
    }

    #[test]
    fn a_panel_of_unknown_inches() {
        let mut snap = sample("running");
        for inches in [0.0, -1.0, f64::NAN] {
            snap.displays[0].inches = inches;
            let page = page_of(&snap, "cs2");
            assert_eq!("Centred, 92.5 %", page.cards[2].1, "{inches}");
            assert_eq!("2368 × 1332 · 92.5 %", page.label, "{inches}");
            assert_eq!("Centred, 92.5 %", live(&snap).2[2].1, "{inches}");
        }
    }

    #[test]
    fn a_brightness_outside_the_slider() {
        let mut snap = sample("running");
        for (level, shown) in [(250, "100 of 100"), (101, "100 of 100"), (-5, "0 of 100"), (i32::MIN, "0 of 100")] {
            snap.live.brightness = Some(level);
            assert_eq!(shown, live(&snap).2[1].2, "Live at {level}");
        }
        // A game's own level is shown as the file has it; the slider and the keys stay on the track.
        snap.games[0].brightness = Some(250);
        let info = game_info(&snap, cs2(&snap));
        assert_eq!(
            "hdr=On* bright=250* area=2368 × 1332* stretch=Off scaling=No scaling*!",
            cards(&info)
        );
        assert_eq!(
            (1.0, 480, 100),
            (slider_fraction(250, 20), brightness_nits(250), step_brightness(250, 20, 1))
        );
        assert_eq!(100, step_brightness(i32::MAX, 20, i32::MAX));
        // Below nothing is Windows' own, as -1 is.
        snap.games[0].brightness = Some(-5);
        let info = game_info(&snap, cs2(&snap));
        assert_eq!(
            "hdr=On* bright=Windows' area=2368 × 1332* stretch=Off scaling=No scaling*!",
            cards(&info)
        );
        assert_eq!("HDR · 2368 × 1332", game_recipe(&info));
        assert_eq!((0.2, 21), (slider_fraction(-5, 20), step_brightness(-5, 20, 1)));
        assert_eq!(0, step_brightness(i32::MIN, i32::MIN, i32::MIN));
    }

    #[test]
    fn a_search_of_nothing_or_only_spaces() {
        let mut snap = sample("idle");
        let all = library(&snap);
        for search in ["", " ", "     ", "\t", "\u{a0} "] {
            assert!(!searching(search), "{search:?}");
            let shown = library_shown(&all, search);
            assert_eq!(exes(&all), exes(&shown), "{search:?}: every game");
            assert_eq!("8 with HDR · 10 games", library_footer(&all, shown.len(), search), "{search:?}");
            assert_eq!("No games", library_empty(search, false), "{search:?}");
            assert_eq!("Looking…", library_empty(search, true), "{search:?}");
        }
        assert_eq!(
            vec!["cs2"],
            exes(&library_shown(&all, "  counter   2  ")),
            "spaces around the words"
        );
        assert_eq!(
            "No games match “zzz”",
            library_empty("  zzz ", true),
            "… are not part of what was typed"
        );
        snap.games.clear();
        let none = library(&snap);
        assert_eq!("0 with HDR · 0 games", library_footer(&none, 0, ""));
        assert_eq!("0 of 0 games", library_footer(&none, library_shown(&none, "x").len(), "x"));
    }

    // ---- any snapshot at all ----

    /// A number that is usually sensible and now and then anything an i32 holds.
    fn number(g: &mut Gen, lo: i64, hi: i64) -> i32 {
        if g.one_in(6) {
            g.pick(&[i32::MIN, -1, 0, 1, i32::MAX])
        } else {
            g.int(lo, hi) as i32
        }
    }

    fn any_mode(g: &mut Gen) -> Mode {
        mode(number(g, 0, 7680), number(g, 0, 4320), number(g, 0, 500))
    }

    fn maybe<T>(g: &mut Gen, make: impl Fn(&mut Gen) -> T) -> Option<T> {
        if g.bool() {
            Some(make(g))
        } else {
            None
        }
    }

    pub fn any_snapshot(g: &mut Gen) -> Snapshot {
        const GDIS: [&str; 4] = [r"\\.\DISPLAY1", r"\\.\DISPLAY2", r"\\.\DISPLAY3", ""];
        let gdi = |g: &mut Gen| g.pick(&GDIS).to_string();
        let games = g.list(0, 6, |g| Game {
            exe: g.text(LOWER, 0, 8),
            name: g.text(WORD, 0, 12),
            label: g
                .pick(&["", "added by hand", "Steam: A Game", ": ", "A Very Long Launcher: x", "ß: é"])
                .to_string(),
            hdr: g.bool(),
            running: g.bool(),
            brightness: maybe(g, |g| number(g, 0, 100)),
            area: maybe(g, any_mode),
            stretch: maybe(g, any_mode),
            problem: maybe(g, |g| g.text(WORD, 0, 20)),
            display: gdi(g),
        });
        let displays = g.list(0, 3, |g| Display {
            gdi: gdi(g),
            name: g.text(WORD, 0, 12),
            primary: g.bool(),
            panel: maybe(g, any_mode),
            current: maybe(g, any_mode),
            inches: g.pick(&[0.0, 26.5, -3.0, 1e300, f64::NAN, f64::INFINITY]),
            modes: g.list(0, 12, any_mode),
            nvidia: g.bool(),
        });
        // The game Live is about: one of the library's, or one it doesn't hold.
        let playing = maybe(g, |g| g.text(LOWER, 0, 8)).map(|other| match games.first() {
            Some(first) if g.bool() => first.exe.clone(),
            _ => other,
        });
        Snapshot {
            app: sample("idle").app,
            settings: Settings {
                delay_secs: number(g, 0, 60),
                sdr_while_recording: g.bool(),
                start_with_windows: g.bool(),
            },
            live: Live {
                paused: g.one_in(4),
                hdr_supported: !g.one_in(4),
                hdr_on: g.bool(),
                hdr_ours: g.bool(),
                game: playing,
                screen: maybe(g, |g| g.text(WORD, 0, 12)),
                grace_left_ms: maybe(g, |g| number(g, 0, 30_000)),
                brightness: maybe(g, |g| number(g, 0, 100)),
                brightness_left: g.bool(),
                active: maybe(g, |g| ActiveMode {
                    display: gdi(g),
                    mode: any_mode(g),
                    area: maybe(g, any_mode),
                    back: any_mode(g),
                    scaling_taken: g.bool(),
                    stretch_lost: g.bool(),
                }),
                scaling_stray: g.bool(),
                recorder: maybe(g, |g| g.text(WORD, 0, 12)),
                steam_starting: g.bool(),
            },
            games,
            displays,
            scanning: g.bool(),
            update: None,
            notice: maybe(g, |g| g.text(WORD, 0, 20)),
            windows_sdr_level: maybe(g, |g| number(g, 0, 100)),
        }
    }

    #[test]
    fn prop_ui_any_snapshot_can_be_shown() {
        for_all(
            "every function of the model gives an answer for any snapshot, however broken, and Live always has five layers and a title",
            0,
            |g| (any_snapshot(g), g.text(" abc2.", 0, 6), number(g, 0, 5000)),
            |(snap, search, since_ms)| {
                let s = live_state(snap, *since_ms);
                let (title, _) = live_status(&s, &snap.app.hotkey_text);
                if title.is_empty() && s.game.as_deref() != Some("") {
                    return Some("Live has no title".to_string());
                }
                if let Some(l) = live_layers(&s).iter().find(|l| l.value.is_empty() || l.desc.is_empty()) {
                    return Some(format!("the {} layer says nothing", l.key));
                }
                if !(-1..=100).contains(&s.brightness) || (s.grace_left < 1 && s.grace_left != -1) {
                    return Some(format!("brightness {}, {} s left", s.brightness, s.grace_left));
                }
                opens_on(snap, Tab::Games);

                let all = library(snap);
                let shown = library_shown(&all, search);
                if all.len() != snap.games.len() || shown.len() > all.len() {
                    return Some(format!("{} games, {} listed, {} found", snap.games.len(), all.len(), shown.len()));
                }
                if library_footer(&all, shown.len(), search).is_empty() || library_empty(search, snap.scanning).is_empty() {
                    return Some("the library says nothing".to_string());
                }
                for game in &snap.games {
                    let info = game_info(snap, game);
                    let (full, inches) = screen_now(snap, game);
                    let (hz, level) = (hz_for(snap, game), info.brightness);
                    if game_recipe(&info).is_empty() || game_cards(&info).iter().any(|c| c.value.is_empty() || c.desc.is_empty()) {
                        return Some(format!("{}'s page says nothing", game.exe));
                    }
                    if info.stretch.is_some() && info.area.is_none() {
                        return Some(format!("{} is stretched over no area", game.exe));
                    }
                    if size_list(snap, game, true)
                        .iter()
                        .chain(&size_list(snap, game, false))
                        .any(|r| mode_text(r.mode).is_empty())
                    {
                        return Some("a size row without a size".to_string());
                    }
                    // May be empty, as in C#: an empty notice is "about" a game without a name.
                    page_hint(snap, game);
                    area_label(info.area, full, inches);
                    area_preview(full, info.area, info.stretch);
                    offered(snap, game, info.area.unwrap_or_default(), hz);
                    let windows = snap.windows_sdr_level.unwrap_or(-1);
                    let (at, stepped) = (
                        slider_fraction(level, windows),
                        step_brightness(level, windows, since_ms.wrapping_sub(2500)),
                    );
                    if !(0.0..=1.0).contains(&at) || !(0..=100).contains(&stepped) || !(80..=480).contains(&brightness_nits(level)) {
                        return Some(format!("the slider at {at}, stepped to {stepped}"));
                    }
                    brightness_text(level);
                }
                for view in ["games", "add", "game", "res", "stretch", ""] {
                    if flyout_file(&snap.app, view, since_ms % 2 == 0).is_empty() {
                        return Some(format!("no file for {view}"));
                    }
                }
                None
            },
        );
    }
}

#[cfg(test)]
mod host_checks {
    use super::*;

    fn game<'a>(snap: &'a Snapshot, exe: &str) -> &'a Game {
        snap.games.iter().find(|g| g.exe == exe).unwrap()
    }

    #[test]
    fn the_sample_host_does_to_the_sample_what_the_engine_would_do_to_its_state() {
        let mut s = sample("idle");
        assert!(!apply(&mut s, &Command::SetPaused(true)) && s.live.paused);
        apply(&mut s, &Command::SetDelay(30));
        apply(&mut s, &Command::SetSdrWhileRecording(true));
        apply(&mut s, &Command::SetStartWithWindows(false));
        let settings = &s.settings;
        assert_eq!(
            (30, true, false),
            (settings.delay_secs, settings.sdr_while_recording, settings.start_with_windows)
        );
        apply(&mut s, &Command::ScanForGames);
        apply(&mut s, &Command::InstallUpdate);
        assert!(s.scanning && s.update.as_ref().unwrap().step == UpdateStep::Downloading);

        let add = |exe: &str| Command::SetGameHdr {
            exe: exe.to_string(),
            on: true,
        };
        apply(&mut s, &add("discord"));
        let added = game(&s, "discord");
        assert_eq!(
            ("discord.exe", "added by hand", true),
            (added.name.as_str(), added.label.as_str(), added.hdr)
        );

        // A stretch lives only inside its area: switching the area off takes it along.
        let off = |exe: &str| Command::SetArea {
            exe: exe.to_string(),
            mode: None,
        };
        assert!(game(&s, "valorant").stretch.is_some());
        apply(&mut s, &off("valorant"));
        assert_eq!((None, None), (game(&s, "valorant").area, game(&s, "valorant").stretch));
        let wide = Command::SetStretch {
            exe: "cs2".to_string(),
            mode: Some(mode(2560, 1440, 0)),
        };
        apply(&mut s, &wide);
        assert_eq!(None, game(&s, "cs2").stretch, "wider than the area: no stretch");
        apply(
            &mut s,
            &Command::SetBrightness {
                exe: "cs2".to_string(),
                level: None,
            },
        );
        assert_eq!(None, game(&s, "cs2").brightness);
        assert!(apply(&mut s, &Command::Exit), "Exit ends the run");
    }

    #[test]
    fn the_held_sample_counts_its_countdown_down_and_its_files_are_in_the_data_folder() {
        hold(sample("grace"));
        std::thread::sleep(std::time::Duration::from_millis(30));
        let left = (host().snapshot)().live.grace_left_ms.unwrap();
        assert!((1000..1975).contains(&left), "2000 ms less the time since: {left}");
        (host().send)(Command::SetPaused(true));
        assert!(
            (host().snapshot)().live.paused && !exit_asked(),
            "a command changes what the next snapshot says"
        );

        let mut s = sample("idle");
        in_dir(&mut s, "D");
        let file = |name: &str| std::path::Path::new("D").join(name).to_string_lossy().into_owned();
        assert_eq!(
            (file("games.txt"), file("brightness.txt"), file("display.log"), "D"),
            (
                s.app.games_file,
                s.app.brightness_file,
                s.app.switch_log_file,
                s.app.data_dir.as_str()
            )
        );
    }
}
