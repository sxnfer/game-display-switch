//! The switch itself: a game from the list starts and HDR goes on; the last one closes and, after the wait, HDR
//! goes back to SDR. Only HDR this app turned on is turned off, also after the app was killed mid-game (hdr.state),
//! and nothing switches while the app is paused. A Steam game gets its HDR earlier still, the moment Play is pressed
//! (steam.rs says when that is), and keeps it for up to a minute while its process is yet to appear. With "SDR
//! while recording" on, a recording app that runs (recording.rs) holds HDR off: HDR this app turned on goes back at
//! once, nothing switches it on meanwhile, and a game that still runs gets it back when the recorder closes. A game
//! with a competitive resolution (resolutions.txt) gets its display mode the same way, kept while it runs and put
//! back after the wait (engine/modes.rs, with the rules in resolution.rs), and NVIDIA's scaling set to No scaling
//! meanwhile (nvidia.rs). A game with its own SDR brightness (brightness.txt) gets that level while it runs with HDR
//! on, and the level from before comes back when it closes (engine/bright.rs, with the rules in brightness.rs).
//! Updates are looked for, downloaded and swapped in as the C# app does it (engine/update.rs, with the steps in
//! updater.rs).
//!
//! Everything the app knows is in one `Engine`, which lives on the UI thread and is reached through `with`. Timers,
//! the hotkey, a game's exit and a saved list all arrive as messages at the tray icon's window (tray.rs) and are
//! handed on from there, one at a time. What other parts need from it are three plain functions, `snapshot`, `send`
//! and `programs` (contract.rs), and `put_back` for a process that is ending on an error. The flyout is told of a
//! change (`ui::sync`) once the piece of work that made it is done.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::PoisonError;
use std::thread::JoinHandle;
use std::time::Instant;

use crate::contract::{self, AppInfo, Command, Host, Live, Mode, Settings, Snapshot};
use crate::discover::{self, Found, Roots};
use crate::games::{self, ignore_case, Games};
use crate::hdr::{self, Display, Off, Tries, HDR_TRIES};
use crate::resolution::{Held, How, Take};
use crate::switchlog::{kv, then};
use crate::{brightness, recording, resolution, scan, steam, tray, ui, updater, App, VERSION};

mod bright;
mod modes;
mod update;

// The timers, which tick at the tray icon's window.
/// The look at the process list: four times a second while no game runs, else once.
pub const SCAN: usize = 1;
/// The wait before SDR comes back.
pub const GRACE: usize = 2;
/// A list was saved: read again once the saving has stopped for this long.
pub const RELOAD: usize = 3;
const RELOAD_MS: u32 = 300;
/// Play was pressed in Steam, but no game appeared: what was switched for it settles after this long.
pub const STEAM: usize = 4;
const STEAM_WAIT_MS: u32 = 60_000;
/// A process of the game Steam was starting counts as that start for this long after Play.
const STEAM_START_MS: i64 = 90_000;
/// Newly installed games are looked for this long after a start (on a first run: at once).
pub const LATER: usize = 5;
const LATER_MS: u32 = 30_000;
/// The display changed under a mode of ours, or something else asks to look at it again in a moment (`check_soon`).
pub const MODE_CHECK: usize = 6;
/// A stretch that didn't show right after it was set: looked at once more.
pub const STRETCH_VERIFY: usize = 7;
const STRETCH_VERIFY_MS: u32 = 500;
/// The look for an update: a minute after the start, then once a day (engine/update.rs).
pub const UPDATE_CHECK: usize = 8;
/// "Restarting" has had its moment: the update is swapped in.
pub const RESTART: usize = 9;
/// "Update failed" has had its moment: the button opens up again, with the reason beside it.
pub const FAILED_BACK: usize = 10;
/// What the start used is given back to Windows once it has settled.
pub const TRIM: usize = 11;
const TRIM_MS: u32 = 5000;

const HOTKEY_TEXT: &str = tray::HOTKEY_TEXT;
const NO_LONGER_NEEDED: &str = "nothing needs HDR on it any more";

/// The wait before SDR comes back, as it is used: whatever the registry holds, the timer can run it.
pub fn valid_delay(seconds: i32) -> i32 {
    seconds.clamp(1, 600)
}

/// The display a game's competitive resolution goes on, and why: the screen it was on last time if that is
/// connected, else the main display.
pub fn target_display(remembered: Option<&str>, primary: &str, connected: &[String]) -> (String, String) {
    match remembered.filter(|screen| !screen.is_empty()) {
        None => (primary.to_string(), "primary(no-remembered-screen)".to_string()),
        Some(screen) if connected.iter().any(|c| c == screen) => {
            let why = if screen == primary {
                "games-screen(remembered,primary)"
            } else {
                "games-screen(remembered)"
            };
            (screen.to_string(), why.to_string())
        }
        Some(screen) => (primary.to_string(), format!("primary(remembered={screen},not-connected)")),
    }
}

/// The notices about a game's own switch: each reason is said once per start of the game, and the latest one is
/// kept for the game's page in the flyout until the next switch for that game. Names ignore case.
#[derive(Default)]
pub struct Notices {
    told: HashSet<Vec<u16>>,
    latest: HashMap<Vec<u16>, String>,
}

impl Notices {
    /// Keeps the text as the game's latest. True if this reason hasn't been said since the game was started: notify.
    pub fn tell(&mut self, game: &str, reason: &str, text: &str) -> bool {
        self.latest.insert(ignore_case(game), text.to_string());
        self.told.insert(ignore_case(&format!("{game}/{reason}")))
    }

    /// The game was started: every reason is said again if it comes up again. Its latest notice stays.
    pub fn launch(&mut self, game: &str) {
        let prefix = ignore_case(&format!("{game}/"));
        self.told.retain(|key| !key.starts_with(&prefix));
    }

    /// A new switch for the game begins: what was wrong last time is only kept if it comes up again.
    pub fn clear(&mut self, game: &str) {
        self.latest.remove(&ignore_case(game));
    }

    /// The game's profile changed: as if nothing had been said.
    pub fn forget(&mut self, game: &str) {
        self.launch(game);
        self.clear(game);
    }

    /// The latest notice about the game.
    pub fn latest(&self, game: &str) -> Option<&str> {
        self.latest.get(&ignore_case(game)).map(String::as_str)
    }
}

/// A game that runs, and the watch on its exit. None: Windows won't let the app wait for it (a game that runs as
/// administrator or behind anti-cheat), so its exit is noticed by the once-a-second look at the process list.
struct Running {
    pid: u32,
    name: String,
    watch: Option<scan::Watch>,
}

pub struct Engine {
    app: &'static App,
    list: Games,
    /// `list.games` again, for the look at every running program four times a second.
    listed: HashSet<String>,
    procs: scan::Procs,
    /// In the order they were found.
    running: Vec<Running>,
    /// Process id → when the list was last looked at without it (-1: there since the first look).
    absent_at: HashMap<u32, i64>,
    last_scan_at: i64,
    last_chores: i64,
    scan_ms: u32,
    /// `now_ms` counts from here.
    since: Instant,
    /// The displays whose HDR this app turned on, and has to turn off again.
    owned: Vec<Display>,
    tries: Tries,
    /// Game → the screen (\\.\DISPLAY2) it was on last time.
    screens: HashMap<String, String>,
    notices: Notices,
    /// The latest setup hint.
    notice: Option<String>,
    /// Games that were told "restart the game" in this run.
    hinted: HashSet<String>,
    /// For this run: nothing switches until it is resumed (Ctrl+Alt+H or the flyout).
    pub paused: bool,
    /// Seconds before SDR comes back.
    delay: i32,
    /// The wait before SDR is running, since then.
    grace: Option<Instant>,
    hotkey: bool,
    /// The game Steam is starting and its label, while the STEAM timer runs.
    steam: Option<(String, String)>,
    /// The game Steam last started, and when: its process showing up isn't another start.
    prelaunched: Option<(String, i64)>,
    /// The state changed: the flyout is told once this piece of work is done (see `with`).
    sync_due: bool,
    /// The game scan under way, and whether its result is announced even when it found nothing new.
    scanning: Option<(JoinHandle<Vec<Found>>, bool)>,
    /// "SDR while recording" is on.
    sdr_while_recording: bool,
    /// The recording apps, the built-in ones and recorders.txt: exe → the name shown ("" for none).
    recorders: HashMap<String, String>,
    /// The recording app that runs, while "SDR while recording" is on: it holds HDR off.
    recorder: Option<String>,

    // ---- the competitive resolution (engine/modes.rs) ----
    /// Game → its competitive resolution (hz 0: the desktop's current rate), from resolutions.txt.
    profiles: BTreeMap<String, Mode>,
    /// Game → its own resolution, stretched over its competitive one.
    stretches: BTreeMap<String, Mode>,
    /// The notes from resolutions.txt, used if games.txt has none.
    profile_labels: HashMap<String, String>,
    /// The competitive mode this app set, while it is set.
    res: Option<Held>,
    /// A mode of ours that couldn't be put back (Windows refused): still ours if a game wants it again.
    leftover: Option<Held>,
    /// A scaling setting still to put back (left by a killed run, or deferred), and the display it belongs to (its
    /// id, or a GDI name from an older resolution.state).
    stray_scaling: i32,
    stray_display: Option<String>,
    /// How the last take of NVIDIA's No scaling went.
    last_take: Take,
    /// Games already told "restart if it doesn't fit".
    res_hinted: HashSet<String>,
    /// Game → how often its mode followed it to another screen since it started.
    moves: Tries,
    /// Game → the display its resolution was last tried on.
    mode_tried: HashMap<String, String>,
    /// Running game with a resolution → the screen its window is on, this look (None: no window yet).
    window_of: Vec<(String, Option<String>)>,
    /// The game whose window is on another screen than its mode, and that screen, for `follow_scans` looks in a row.
    follow: Option<(String, String)>,
    follow_scans: i32,
    /// What the pending MODE_CHECK was started for, and since when (a stream of changes can't put it off for ever).
    check_how: How,
    check_since: i64,
    mode_check: bool,
    stretch_verify: bool,
    /// When Windows last reported a display change, and when the last decision about our mode was made.
    last_change: i64,
    last_check: i64,
    /// What ChangeDisplaySettingsEx answered last, and how the last stretch went: for the log only.
    last_cds: i32,
    last_stretch: Option<String>,

    // ---- SDR brightness (engine/bright.rs) ----
    /// Game → its own SDR level, a slider position 0…100, from brightness.txt.
    brightness: BTreeMap<String, i32>,
    /// The display whose level this app changed: its id, which a reboot keeps.
    bright_key: Option<String>,
    /// Its level before (raw, see hdr::sdr_white), or -1: nothing changed; and the level this app set.
    bright_back: i32,
    bright_set: i32,
    /// The display whose level the user moved during the game: left alone until no game wants a level.
    bright_left: Option<String>,

    // ---- updates (engine/update.rs) ----
    updates: update::Updates,
}

thread_local! {
    /// The UI thread's engine. No other thread has one.
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}

/// Starts the engine: on the UI thread, once the tray icon's window is there.
pub fn start(app: &'static App) {
    let engine = Engine::start(app);
    ENGINE.set(Some(engine));
}

/// Does one piece of work with the engine. None if there is none on this thread, or if it is in the middle of
/// another piece (Windows called back into the app from a call the engine is making): nothing is done then.
pub fn with<R>(work: impl FnOnce(&mut Engine) -> R) -> Option<R> {
    let (result, sync) = ENGINE.with(|engine| {
        let mut engine = engine.try_borrow_mut().ok()?;
        let engine = engine.as_mut()?;
        let result = work(engine);
        Some((result, std::mem::take(&mut engine.sync_due)))
    })?;
    // Only now, with the engine free again: the flyout asks for a snapshot from in here.
    if sync {
        ui::sync();
    }
    Some(result)
}

// ---- what the flyout gets (contract.rs) ----

pub fn host() -> Host {
    Host { snapshot, send, programs }
}

fn snapshot() -> Snapshot {
    with(|engine| engine.snapshot()).unwrap_or_default()
}

fn send(command: Command) {
    if command == Command::Exit {
        crate::exit(); // not from inside the engine: exit asks for it itself
    } else {
        with(|engine| engine.send(command));
    }
}

fn programs() -> Vec<String> {
    let mut procs = scan::Procs::new();
    procs.snapshot();
    scan::windowed_names(&procs.list, &scan::windowed_pids())
}

/// For the end-to-end tests, and only in a test run: a command as the flyout sends it (1: pause or resume, 2: the
/// wait in seconds, 3: scan for games, 4: SDR while recording on or off, 5: the SDR brightness of the first game on
/// the HDR list, below 0 for Windows' own, 6: look for an update now, at the address update.url names, 7: install
/// the update found; anything else: none), and then everything the flyout would be given, written to snapshot.txt
/// in the data folder.
pub fn test_command(app: &App, what: usize, value: isize) {
    let host = host();
    match what {
        1 => (host.send)(Command::SetPaused(value != 0)),
        2 => (host.send)(Command::SetDelay(value as i32)),
        3 => (host.send)(Command::ScanForGames),
        4 => (host.send)(Command::SetSdrWhileRecording(value != 0)),
        5 => {
            if let Some(exe) = with(|e| e.list.games.first().cloned()).flatten() {
                let level = (value >= 0).then_some(value as i32);
                (host.send)(Command::SetBrightness { exe, level });
            }
        }
        6 => {
            with(Engine::check_for_update);
        }
        7 => (host.send)(Command::InstallUpdate),
        _ => {}
    }
    let text = format!("{:#?}\r\nprograms: {:?}\r\n", (host.snapshot)(), (host.programs)());
    app.guard.save_text(&app.data.dir.join("snapshot.txt"), &text);
}

// ---- putting HDR back, with or without the engine ----

/// One of the app's displays back to SDR. True if it is no longer the app's: switched, or nothing left to switch.
/// False: Windows refused and HDR is still on, so it stays the app's. from_scan: a retry by the scan, which has a
/// budget.
fn to_sdr(app: &App, tries: &mut Tries, display: &Display, why: &str, from_scan: bool) -> bool {
    let key = format!("off|{}", display.key());
    if from_scan && !tries.may(&key) {
        return false;
    }
    if !from_scan {
        tries.clear(&key); // something new sends it back: the scan's budget starts again
    }
    let ok = hdr::set(&app.data, display, false);
    let still_on = !ok && hdr::all(&app.data).iter().any(|d| d.same(display) && d.on);
    let failures = if ok || !still_on { 0 } else { tries.fail(&key) };
    let outcome = hdr::after_off(ok, still_on, failures);
    let gone = matches!(outcome, Off::Done | Off::Gone);
    if gone {
        tries.clear(&key);
    }
    let outcome = match outcome {
        Off::Done => "off".to_string(),
        Off::Gone => "refused, but the display is gone or its HDR is off already: nothing left to switch, let go of".to_string(),
        Off::Retry => "FAILED (Windows refused, HDR is still on): still this app's, tried again by the scan in a second".to_string(),
        Off::Rest => format!(
            "FAILED (Windows refused {HDR_TRIES} times, HDR is still on): still this app's; the scan stops trying, the next game closing, pause or exit tries again"
        ),
    };
    let attempt = (!ok).then(|| format!("{failures}/{HDR_TRIES}"));
    app.log.write(
        "hdr-off",
        &[
            kv("display", &display.gdi),
            kv("why", why),
            kv("by", if from_scan { "scan-retry" } else { "event" }),
            kv("try", attempt.as_ref()),
            then(&outcome),
        ],
    );
    gone
}

/// Which displays the app switched to HDR, kept where a later run finds it (hdr.state) and where another thread of
/// this run does (App::owned). Written after HDR went on and after it went off, so a crash in between errs towards
/// not owning: HDR the app can't be sure it switched is never switched off.
fn save_owned(app: &App, owned: &[Display]) {
    *app.owned.lock().unwrap_or_else(PoisonError::into_inner) = owned.to_vec();
    let file = app.data.dir.join("hdr.state");
    if owned.is_empty() {
        app.guard.delete(&file);
    } else {
        let ids: Vec<String> = owned.iter().map(Display::id).collect();
        app.guard.save_text(&file, &hdr::format_hdr_state(ids.iter().map(String::as_str)));
    }
}

/// Everything the app switched goes back, without the engine: the process is ending on an error, or the engine is in
/// the middle of something. The mode first (switching HDR off resets it anyway), then the SDR brightness, then HDR.
/// From any thread.
pub fn put_back(app: &App) {
    modes::put_back(app);
    bright::put_back(app);
    let mut owned = app.owned.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if owned.is_empty() {
        return;
    }
    let mut tries = Tries::new(HDR_TRIES);
    owned.retain(|display| !to_sdr(app, &mut tries, display, NO_LONGER_NEEDED, false));
    save_owned(app, &owned);
}

impl Engine {
    /// Everything the C# app's constructor does for the switch, in its order.
    fn start(app: &'static App) -> Engine {
        let mut engine = Engine {
            app,
            list: Games::default(),
            listed: HashSet::new(),
            procs: scan::Procs::new(),
            running: Vec::new(),
            absent_at: HashMap::new(),
            last_scan_at: -1,
            last_chores: -1,
            scan_ms: scan::SCAN_MS,
            since: Instant::now(),
            owned: Vec::new(),
            tries: Tries::new(HDR_TRIES),
            screens: app.data.read_screens(),
            notices: Notices::default(),
            notice: None,
            hinted: HashSet::new(),
            paused: false,
            delay: valid_delay(app.data.read_int("SdrDelay").unwrap_or(3)),
            grace: None,
            hotkey: false,
            steam: None,
            prelaunched: None,
            sync_due: false,
            scanning: None,
            sdr_while_recording: app.data.read_int("SdrWhileRecording").is_some_and(|on| on != 0), // off until changed
            recorders: recording::parse(&[]),
            recorder: None,
            profiles: BTreeMap::new(),
            stretches: BTreeMap::new(),
            profile_labels: HashMap::new(),
            res: None,
            leftover: None,
            stray_scaling: -1,
            stray_display: None,
            last_take: Take::None,
            res_hinted: HashSet::new(),
            moves: Tries::new(resolution::MOVES),
            mode_tried: HashMap::new(),
            window_of: Vec::new(),
            follow: None,
            follow_scans: 0,
            check_how: How::DisplayChange,
            check_since: -1,
            mode_check: false,
            stretch_verify: false,
            last_change: -1,
            last_check: -1,
            last_cds: 0,
            last_stretch: None,
            brightness: BTreeMap::new(),
            bright_key: None,
            bright_back: -1,
            bright_set: -1,
            bright_left: None,
            updates: update::Updates::default(),
        };
        let first_run = !app.data.dir.join("games.txt").exists();
        engine.load_list();
        engine.load_profiles();
        engine.load_recorders();
        engine.load_brightness();
        // A reader of the log takes this line as "the app is up".
        let target = hdr::primary_gdi(&app.data);
        app.log.write(
            "start",
            &[
                kv("version", VERSION),
                kv("games", engine.listed.len()),
                kv("profiles", engine.profiles.len()),
                kv("target", &target),
                kv(
                    "why",
                    "primary(a game's resolution goes on the screen the game was on last time, else here)",
                ),
                engine.modes_of(&target),
                kv("hdr", &engine.hdr_text()),
            ],
        );
        #[cfg(windows)]
        if let Err(e) = crate::games::watch(&app.data.dir, || tray::post(tray::FILES_CHANGED, 0)) {
            app.guard
                .error(&format!("Couldn't watch {}", app.data.dir.display()), &e.to_string());
        }
        #[cfg(windows)]
        steam::watch(app);
        engine.hotkey = tray::register_hotkey();
        engine.recover_resolution(); // a previous run was killed while a game had its resolution
        engine.recover_hdr(); // … or its HDR
        engine.recover_brightness(); // … or its SDR brightness
        engine.rescan(); // games that were already running
        if !engine.profiled_running() {
            let outcome = "no profiled game is running: putting back what a previous run left";
            engine.log(
                "startup-revert",
                &[kv("ours", &engine.ours()), kv("strayScaling", engine.stray_scaling), then(outcome)],
            );
            engine.revert_resolution();
            engine.restore_stray_scaling();
        }
        engine.start_grace(); // HDR taken back from that run, with no game left that wants it: SDR after the usual wait
        engine.set_scan_rate();
        tray::set_timer(SCAN, engine.scan_ms);
        engine.update_tray();
        // Newly installed games: looked for at once on a first run, otherwise once, 30 s after the start.
        if first_run {
            engine.scan_in_background(true);
        } else {
            tray::set_timer(LATER, LATER_MS);
        }
        tray::set_timer(TRIM, TRIM_MS);
        // Updates: the first look a minute after the start, then once a day. A build without a version never looks.
        if updater::enabled(updater::current()) {
            tray::set_timer(UPDATE_CHECK, update::FIRST_CHECK_MS);
        }
        engine
    }

    fn now_ms(&self) -> i64 {
        self.since.elapsed().as_millis() as i64
    }

    fn log(&self, what: &str, pieces: &[String]) {
        self.app.log.write(what, pieces);
    }

    // ---- what comes in ----

    pub fn on_timer(&mut self, id: usize) {
        match id {
            SCAN => self.scan_tick(),
            GRACE => {
                self.stop_grace();
                self.log("grace-fire", &[kv("afterSeconds", self.delay)]);
                self.settle();
            }
            STEAM => {
                let Some((game, _)) = self.steam.take() else { return };
                tray::kill_timer(STEAM);
                let outcome = "the game Steam was starting didn't appear within 60 s of Play: settling";
                self.log(
                    "steam-timeout",
                    &[kv("steamGame", &game), kv("running", self.running.len()), then(outcome)],
                );
                self.settle();
            }
            RELOAD => {
                tray::kill_timer(RELOAD);
                self.load_list();
                self.load_profiles();
                self.load_recorders();
                self.load_brightness();
                self.forget_removed();
                self.rescan();
                self.reapply_profiles();
            }
            MODE_CHECK => self.mode_check_due(), // also Resume, unlock, after HDR, a retry: see check_soon
            STRETCH_VERIFY => self.verify_stretch(),
            LATER => {
                tray::kill_timer(LATER);
                self.scan_in_background(false);
            }
            TRIM => {
                tray::kill_timer(TRIM);
                discover::trim();
            }
            UPDATE_CHECK => self.update_timer(),
            RESTART => self.restart(),
            FAILED_BACK => self.update_failed_shown(),
            _ => {}
        }
    }

    /// Word from another thread or from Windows (the codes are tray.rs's).
    pub fn posted(&mut self, code: usize, value: isize) {
        match code {
            tray::EXITED => self.exited(value as u32),
            tray::FILES_CHANGED => tray::set_timer(RELOAD, RELOAD_MS), // again from the start with every change
            tray::STEAM_STARTED => self.steam_started(value as i32),
            tray::SCANNED => self.scanned(),
            tray::UPDATE_CHECKED => self.update_checked(),
            tray::UPDATE_VERIFYING => self.update_verifying(),
            tray::UPDATE_DOWNLOADED => self.update_downloaded(),
            tray::DISPLAY_CHANGED => {
                self.last_change = self.now_ms();
                self.on_display_changed(true);
            }
            // Why: the events .NET's SystemEvents.PowerModeChanged tells the C# app of, under its names for them.
            tray::POWER => {
                let event = match value {
                    4 | 5 => "Suspend",
                    6..=8 => "Resume",
                    9..=11 => "StatusChange",
                    _ => return,
                };
                self.on_power(event);
            }
            // Why: Windows' WTS_ numbers 1 to 9, under .NET's SessionSwitchReason names.
            tray::SESSION => {
                const EVENTS: [&str; 9] = [
                    "ConsoleConnect",
                    "ConsoleDisconnect",
                    "RemoteConnect",
                    "RemoteDisconnect",
                    "SessionLogon",
                    "SessionLogoff",
                    "SessionLock",
                    "SessionUnlock",
                    "SessionRemoteControl",
                ];
                let Some(event) = usize::try_from(value - 1).ok().and_then(|at| EVENTS.get(at)) else {
                    return;
                };
                self.on_session(event, matches!(value, 1 | 8)); // 1, 8: the display is in use again
            }
            _ => {}
        }
    }

    /// A command from the flyout: done completely before this returns.
    fn send(&mut self, command: Command) {
        match command {
            Command::SetPaused(on) => self.set_paused(on),
            Command::SetDelay(seconds) => self.set_delay(seconds),
            Command::SetGameHdr { exe, on } => self.set_game_hdr(&exe, on),
            Command::Exit => {} // never comes here: see the free `send`
            Command::ScanForGames => self.scan_in_background(true),
            Command::SetSdrWhileRecording(on) => self.set_sdr_while_recording(on),
            Command::SetArea { exe, mode } => self.set_profile(&exe, mode),
            Command::SetStretch { exe, mode } => self.set_stretch(&exe, mode),
            Command::SetBrightness { exe, level } => self.set_brightness(&exe, level),
            Command::SetStartWithWindows(on) => self.set_start_with_windows(on),
            Command::InstallUpdate => self.install_update(),
        }
    }

    // ---- game tracking ----

    fn hdr_running(&self) -> bool {
        self.running.iter().any(|r| self.listed.contains(&r.name))
    }

    /// Steam's Play was pressed, and the game is yet to appear (the STEAM timer runs).
    fn steam_starting(&self) -> bool {
        self.steam.is_some()
    }

    /// Follows a running game: HDR now, back once it closes.
    fn track(&mut self, pid: u32, name: &str) {
        let watch = scan::watch_exit(pid);
        let watched = watch.is_some();
        self.running.push(Running {
            pid,
            name: name.to_string(),
            watch,
        });
        // How long it has been running: its start time, or, for a game Windows won't let the app open, the time
        // since the last look at the process list that didn't have it.
        let real = scan::age_seconds(pid);
        let absent = self.absent_at.get(&pid).copied().unwrap_or(-1);
        let age = scan::age_ms(real, self.now_ms(), absent);
        let (listed, profiled) = (self.listed.contains(name), self.profiles.contains_key(name));
        self.log(
            "scan-detected",
            &[
                kv("pid", pid),
                kv("exe", name),
                kv("ageMs", &scan::age_text(age)),
                kv("ageFrom", scan::age_source(real, absent)),
                kv("scanEveryMs", self.scan_ms),
                kv("hdrListed", listed),
                kv("profiled", profiled),
                kv("exitWatched", watched),
                kv("running", self.running.len()),
                kv("steamPending", self.steam.is_some()),
                kv("graceRunning", self.grace.is_some()),
            ],
        );

        self.stop_grace();
        self.end_steam_window(name);
        let late = scan::late(age, self.note_launch(name, false)); // not late if Steam's Play switched before the game started
                                                                   // HDR first, the mode after it: switching HDR makes Windows reapply the saved display mode, which would throw
                                                                   // away a competitive mode set just before. A mode change leaves HDR alone.
        let hdr = listed && self.switch_on(Some(name));
        if hdr && late && self.hinted.insert(name.to_string()) {
            let game = self.display_name(name);
            self.hint(&format!(
                "HDR came on after {game} started. If HDR is greyed out in the game, restart it."
            ));
        }
        let mode = profiled && self.apply_resolution(name);
        if mode && late && self.res_hinted.insert(name.to_string()) {
            let hint = self.res_hint(name);
            self.hint(&hint);
        }
        if (hdr || mode) && late {
            let outcome = format!(
                "the switch came after the game had started (more than {} ms, or for an unknown time): 'restart the game' is said once per game",
                scan::LATE_MS
            );
            self.log(
                "late",
                &[
                    kv("exe", name),
                    kv("ageMs", &scan::age_text(age)),
                    kv("hdrSwitched", hdr),
                    kv("modeSwitched", mode),
                    then(&outcome),
                ],
            );
        }
        if hdr && self.res.is_some() {
            self.check_soon(How::HdrVerify, 1500); // some drivers reset the mode a moment after an HDR switch
        }
        self.log(
            "tracked",
            &[
                kv("pid", pid),
                kv("exe", name),
                kv("hdrSwitched", hdr),
                kv("modeSwitched", mode),
                kv("ours", &self.ours()),
                kv("hdr", &self.hdr_text()),
            ],
        );
        self.start_grace(); // e.g. HDR was about to go off when a game that only has a resolution started
        self.update_tray();
    }

    /// A game's process appeared, or Steam is starting it: a new start gets every notice again. True if this process
    /// is the one Steam's Play already switched for.
    fn note_launch(&mut self, name: &str, from_steam: bool) -> bool {
        let now = self.now_ms();
        let steam_started_it = !from_steam
            && (self.prelaunched.as_ref()).is_some_and(|(game, at)| ignore_case(game) == ignore_case(name) && now - at < STEAM_START_MS);
        // track has added this one already
        let others = self.running.iter().filter(|r| r.name == name).count() as i32 - i32::from(!from_steam);
        let fresh = scan::new_launch(steam_started_it, others);
        if fresh {
            self.notices.launch(name);
            self.tries.clear_prefix(&format!("on|{name}|")); // HDR on its screen and following it there get their tries again
            self.moves.clear(name);
        }
        self.log(
            "launch",
            &[
                kv("game", name),
                kv("from", if from_steam { "steam" } else { "process" }),
                kv("steamStartedIt", steam_started_it),
                kv("othersRunning", others),
                then(if fresh {
                    "a new start: its notices are shown again if they come up"
                } else {
                    "not a new start: notices already shown stay quiet"
                }),
            ],
        );
        if from_steam {
            self.prelaunched = Some((name.to_string(), now));
        } else if steam_started_it {
            self.prelaunched = None;
        }
        steam_started_it
    }

    /// Steam says Play was pressed: for a game from the list, the switch happens before the game even starts.
    fn steam_started(&mut self, app_id: i32) {
        let Some(label) = steam::label(&self.app.data, app_id, &self.app.guard) else {
            let outcome = "no match (Steam has no installed app with this id)";
            self.log("steam-running", &[kv("appId", app_id), then(outcome)]);
            return;
        };
        // Why ==: the C# app compares the labels as they are, case and all.
        let mut both = self.list.games.iter().chain(self.profiles.keys());
        let Some(name) = both.find(|game| self.label_of(game) == label).cloned() else {
            let outcome = "no match (no game on the lists has this label: it is caught by the process scan, if it is listed)";
            self.log("steam-running", &[kv("appId", app_id), kv("label", &label), then(outcome)]);
            return;
        };
        let (listed, profiled) = (self.listed.contains(&name), self.profiles.contains_key(&name));
        self.log(
            "steam-running",
            &[
                kv("appId", app_id),
                kv("label", &label),
                kv("exe", &name),
                kv("hdrListed", listed),
                kv("profiled", profiled),
                then("switching before the game starts"),
            ],
        );
        self.stop_grace();
        self.note_launch(&name, true);
        let hdr = listed && self.switch_on(Some(&name)); // HDR first: see track
        let mode = profiled && self.apply_resolution(&name);
        if hdr && self.res.is_some() {
            self.check_soon(How::HdrVerify, 1500);
        }
        tray::set_timer(STEAM, STEAM_WAIT_MS); // from the start; back to normal if the game doesn't show up within a minute
        self.log(
            "steam-prelaunch",
            &[
                kv("exe", &name),
                kv("hdrSwitched", hdr),
                kv("modeSwitched", mode),
                kv("ours", &self.ours()),
                then("waiting up to 60 s for the game's process"),
            ],
        );
        self.steam = Some((name, label)); // only this game ends the wait (see end_steam_window)
        self.update_tray();
    }

    /// A game was found running: Steam's wait ends if it is the game Steam is starting. Any other game leaves it
    /// running, so what was switched for Steam's game goes back if that one never shows up.
    fn end_steam_window(&mut self, name: &str) {
        let Some((game, label)) = &self.steam else { return };
        let ends = steam::ends_steam_window(Some(game), Some(label), name, Some(self.label_of(name)));
        let outcome = if ends {
            "ended (the game Steam was starting is running)"
        } else {
            "kept (another game than the one Steam is starting: still waiting for that one, up to 60 s after Play)"
        };
        self.log("steam-window", &[kv("steamGame", game), kv("found", name), then(outcome)]);
        if ends {
            self.stop_steam();
        }
    }

    fn stop_steam(&mut self) {
        tray::kill_timer(STEAM);
        self.steam = None;
    }

    /// Starts the grace period if something this app switched is no longer needed by a running game, and Steam
    /// isn't about to start one.
    fn start_grace(&mut self) {
        let hdr_running = self.hdr_running();
        let needs_settling =
            self.steam.is_none() && ((!self.owned.is_empty() && !hdr_running) || (self.res.is_some() && !self.profiled_running()));
        if !needs_settling || self.grace.is_some() {
            if !self.owned.is_empty() || self.res.is_some() {
                // Something is switched, and stays: say why.
                self.log(
                    "grace-skip",
                    &[
                        kv("ours", &self.ours()),
                        kv("hdrOwned", self.owned.len()),
                        kv("hdrRunning", hdr_running),
                        kv("profiledRunning", self.profiled_running()),
                        then(if needs_settling {
                            "already counting down"
                        } else if self.steam.is_some() {
                            "Steam is starting a game"
                        } else {
                            "still needed by a running game"
                        }),
                    ],
                );
            }
            return;
        }
        tray::set_timer(GRACE, self.delay as u32 * 1000);
        self.grace = Some(Instant::now());
        let what = if !self.owned.is_empty() && !hdr_running {
            "SDR".to_string()
        } else {
            self.res
                .as_ref()
                .and_then(|r| r.back)
                .map_or("Resolution".to_string(), resolution::text)
        };
        self.log(
            "grace-start",
            &[
                kv("seconds", self.delay),
                kv("for", &what),
                kv("ours", &self.ours()),
                kv("hdrOwned", self.owned.len()),
                kv("running", self.running.len()),
            ],
        );
    }

    fn stop_grace(&mut self) {
        tray::kill_timer(GRACE);
        self.grace = None;
    }

    fn exited(&mut self, pid: u32) {
        let Some(at) = self.running.iter().position(|r| r.pid == pid) else {
            return;
        };
        let gone = self.running.remove(at);
        self.log(
            "game-exit",
            &[
                kv("pid", pid),
                kv("exe", &gone.name),
                kv("running", self.running.len()),
                kv("hdrRunning", self.hdr_running()),
                kv("profiledRunning", self.profiled_running()),
                kv("ours", &self.ours()),
            ],
        );
        if let Some(watch) = gone.watch {
            watch.stop();
        }
        self.start_grace();
        self.update_tray();
    }

    /// After the grace period: whatever no running game needs any more goes back, the saved mode and SDR.
    fn settle(&mut self) {
        let (hdr_running, profiled) = (self.hdr_running(), self.profiled_running());
        let hdr_back = !hdr_running && !self.owned.is_empty();
        self.log(
            "settle",
            &[
                kv("hdrBack", hdr_back),
                kv("modeBack", self.res.is_some() && !profiled),
                kv("ours", &self.ours()),
                kv("running", self.running.len()),
                kv("hdrRunning", hdr_running),
                kv("profiledRunning", profiled),
                kv("strayScaling", self.stray_scaling),
            ],
        );
        if !profiled {
            // the mode first: switching HDR off resets the mode anyway
            self.revert_resolution();
            self.restore_stray_scaling();
        }
        if hdr_back {
            let ours = self.in_our_mode();
            self.restore_brightness();
            self.all_to_sdr(false);
            if ours {
                self.keep_mode(); // a game with only a resolution may still be running
            }
        }
        if self.running.is_empty() {
            self.notice = None;
        }
        self.update_tray();
    }

    // ---- the scan ----

    /// The timer's tick: the process list every time, the rest once a second.
    fn scan_tick(&mut self) {
        self.rescan();
        let now = self.now_ms();
        if scan::chores_due(now, self.last_chores) {
            self.last_chores = now;
            self.follow_game_screens();
            self.retry_sdr();
            self.scan_mode();
            self.finish_update(); // a checked update waiting for the game to close
        }
        self.set_scan_rate();
    }

    fn set_scan_rate(&mut self) {
        let lists = self.listed.len() + self.profiles.len();
        let ms = scan::scan_interval(lists as i32, self.running.len() as i32, self.paused);
        if ms == self.scan_ms {
            return;
        }
        self.log(
            "scan-rate",
            &[
                kv("everyMs", ms),
                kv("was", self.scan_ms),
                kv("gamesOnLists", lists),
                kv("running", self.running.len()),
                kv("paused", self.paused),
                then(if ms == scan::FAST_SCAN_MS {
                    "no game runs: looking for one four times a second"
                } else {
                    "once a second (a game runs, the app is paused, or the lists are empty)"
                }),
            ],
        );
        self.scan_ms = ms;
        tray::set_timer(SCAN, ms);
    }

    /// Spots games as soon as their process starts, while they are still loading and long before their window
    /// shows, so HDR is on by the time the game asks Windows about it. The list holds only names and ids, and
    /// what it is read into is kept between looks, so a look is cheap.
    // The C# app guards this against a look further up the stack; `with` already keeps a second piece of work out.
    fn rescan(&mut self) {
        let unwaitable = self.running.iter().any(|r| r.watch.is_none());
        if self.listed.is_empty() && self.profiles.is_empty() && !unwaitable && !self.sdr_while_recording {
            self.absent_at.clear(); // not looking: whatever is found when it starts again was there for an unknown time
            self.last_scan_at = -1;
            return;
        }
        let (now, last) = (self.now_ms(), self.last_scan_at);
        self.procs.snapshot();
        let list = std::mem::take(&mut self.procs.list); // handed back below: `track` needs the whole engine
        let recorder = list.iter().map(|p| &*p.1).find(|name| self.recorders.contains_key(*name));
        self.set_recorder(recorder.filter(|_| self.sdr_while_recording)); // first, so a game found in this look sees it
        for (pid, name) in &list {
            self.absent_at.entry(*pid).or_insert(last); // new since the last look (-1: this is the first)
            if self.followed(name) && !self.running.iter().any(|r| r.pid == *pid) {
                self.track(*pid, name);
            }
        }
        if self.absent_at.len() != list.len() {
            // Some ended: forgotten, so a process id used again counts as new.
            let alive: HashSet<u32> = list.iter().map(|p| p.0).collect();
            self.absent_at.retain(|pid, _| alive.contains(pid));
        }
        self.last_scan_at = now;
        if unwaitable {
            let unwatched = self.running.iter().filter(|r| r.watch.is_none());
            let ended: Vec<u32> = unwatched.map(|r| r.pid).filter(|pid| !list.iter().any(|p| p.0 == *pid)).collect();
            for pid in ended {
                self.exited(pid);
            }
        }
        self.procs.list = list;
    }

    /// Stops following running games that were taken off both lists.
    fn forget_removed(&mut self) {
        let removed: Vec<u32> = self.running.iter().filter(|r| !self.followed(&r.name)).map(|r| r.pid).collect();
        for pid in removed {
            self.exited(pid);
        }
    }

    // ---- HDR ----

    /// The HDR-capable display a game goes on: the one it was on last time, or the main one.
    fn hdr_display_for(&self, game: Option<&str>) -> Option<Display> {
        let all = hdr::all(&self.app.data);
        let remembered = game.and_then(|game| self.screens.get(game));
        let last = remembered.and_then(|gdi| all.iter().find(|d| d.gdi == *gdi && d.supported));
        last.or_else(|| hdr::primary(&all, &hdr::primary_gdi(&self.app.data))).cloned()
    }

    /// True if HDR was switched on just now: on the screen the game was on last time, or the main one. No game:
    /// the first running one from the list.
    fn switch_on(&mut self, game: Option<&str>) -> bool {
        if self.recorder.is_some() || self.paused {
            let why = match &self.recorder {
                Some(recorder) => format!("skipped (held by recorder {recorder})"),
                None => "skipped (paused)".to_string(),
            };
            self.log("hdr-on", &[kv("game", game), then(&why)]);
            return false;
        }
        let first = self
            .running
            .iter()
            .map(|r| r.name.as_str())
            .find(|name| self.listed.contains(*name));
        let outcome = match self.hdr_display_for(game.or(first)) {
            None => Err((None, "skipped (no display that can do HDR)")),
            Some(display) if display.on => Err((Some(display), "skipped (HDR already on: not ours to switch back)")),
            Some(display) => Ok(display),
        };
        let display = match outcome {
            Ok(display) => display,
            Err((display, why)) => {
                self.log(
                    "hdr-on",
                    &[kv("game", game), kv("display", display.as_ref().map(|d| &d.gdi)), then(why)],
                );
                return false;
            }
        };
        let ours = self.in_our_mode();
        let switched = hdr::set(&self.app.data, &display, true);
        self.log(
            "hdr-on",
            &[
                kv("game", game),
                kv("display", &display.gdi),
                kv("inOurMode", ours),
                then(if switched { "on" } else { "failed (Windows refused)" }),
            ],
        );
        if switched {
            self.own(display);
            if ours {
                self.keep_mode(); // e.g. an HDR game started while another game has its competitive resolution
            }
        }
        switched
    }

    /// HDR this app has just switched on: remembered, also in hdr.state.
    fn own(&mut self, mut display: Display) {
        if self.owned.iter().any(|o| o.same(&display)) {
            return;
        }
        if display.path.is_empty() {
            display.path = hdr::names(&self.app.data, &display).1; // who it is after a reboot
        }
        self.owned.push(display);
        save_owned(self.app, &self.owned);
    }

    /// HDR this app has just switched off again.
    fn disown(&mut self, display: &Display) {
        let before = self.owned.len();
        self.owned.retain(|o| !o.same(display));
        if self.owned.len() != before {
            save_owned(self.app, &self.owned);
        }
    }

    /// Every display this app switched to HDR goes back to SDR. One Windows refuses to switch back stays this
    /// app's (HDR is still on there, and still ours to switch off): the scan tries again, a few times. from_scan:
    /// this is such a retry.
    fn all_to_sdr(&mut self, from_scan: bool) {
        let before = self.owned.len();
        let (app, tries) = (self.app, &mut self.tries);
        self.owned
            .retain(|display| !to_sdr(app, tries, display, NO_LONGER_NEEDED, from_scan));
        if self.owned.len() != before || !from_scan {
            save_owned(self.app, &self.owned);
        }
    }

    /// A previous run ended while it had HDR on: each display in hdr.state that still has HDR on is this app's
    /// again. One with HDR off now (switched by hand, or gone) is dropped. HDR that isn't listed was never this
    /// app's and stays as it is.
    fn recover_hdr(&mut self) {
        let data = &self.app.data;
        // No file, or one that can't be read: nothing was left on.
        let Ok(bytes) = std::fs::read(data.dir.join("hdr.state")) else {
            return;
        };
        // Why: .NET's File.ReadAllText turns bytes that aren't UTF-8 into U+FFFD and drops a byte order mark.
        let text = String::from_utf8_lossy(&bytes);
        let ids = hdr::parse_hdr_state(text.trim_start_matches('\u{feff}'));
        for mut display in hdr::all(data).into_iter().filter(|d| d.on) {
            if display.path.is_empty() {
                display.path = hdr::names(data, &display).1;
            }
            if ids.iter().any(|id| display.is(id)) && !self.owned.iter().any(|o| o.same(&display)) {
                self.owned.push(display);
            }
        }
        self.log(
            "recover-hdr",
            &[
                kv("listed", ids.len()),
                kv("takenBack", self.owned.len()),
                kv("hdr", &self.hdr_text()),
                then(if self.owned.is_empty() {
                    "nothing to take back (HDR is off there now, or the display is gone)"
                } else {
                    "HDR left on by a previous run is this app's again"
                }),
            ],
        );
        save_owned(self.app, &self.owned); // only what was taken back stays listed
    }

    /// The scan: a display that wouldn't go back to SDR is tried again, while nothing wants HDR on it.
    fn retry_sdr(&mut self) {
        if self.owned.is_empty() || !self.tries.any_left("off|") {
            return;
        }
        let wanted = !self.paused && self.recorder.is_none() && (self.hdr_running() || self.grace.is_some() || self.steam.is_some());
        if wanted {
            return;
        }
        let ours = self.in_our_mode();
        let before = self.owned.len();
        self.all_to_sdr(true);
        if self.owned.len() == before {
            return;
        }
        if ours {
            self.keep_mode();
        }
        self.update_tray();
    }

    // ---- the game's own screen ----
    //
    // HDR goes on the screen a game is on. That screen is only known once its window is up, often seconds after HDR
    // had to be on, so a game starts with HDR on the screen it used last time (the main one the first time), and
    // once a second its windows are looked at: a game on another screen that can do HDR gets HDR there, and a
    // screen this app switched that no running game is on goes back to SDR.

    fn follow_game_screens(&mut self) {
        self.window_of.clear();
        // Where every followed game's window is: remembered for its next start, for HDR and for its resolution alike.
        // The HDR games, and the screen each one's window is on (None: no window yet).
        let (mut hdr_games, mut on) = (Vec::new(), Vec::new());
        for at in 0..self.running.len() {
            let (pid, name) = (self.running[at].pid, self.running[at].name.clone());
            let screen = scan::window_screen(pid);
            if let Some(screen) = &screen {
                self.remember_screen(&name, screen); // for its next start
            }
            if self.profiles.contains_key(&name) {
                match self.window_of.iter_mut().find(|(game, _)| *game == name) {
                    Some((_, seen @ None)) => *seen = screen.clone(),
                    Some(_) => {}
                    None => self.window_of.push((name.clone(), screen.clone())),
                }
            }
            if self.listed.contains(&name) {
                hdr_games.push(name);
                on.push(screen);
            }
        }
        if !self.paused && self.recorder.is_none() && !hdr_games.is_empty() {
            self.follow_hdr_screens(&hdr_games, &on);
        }
        self.follow_mode_screen(); // with nothing to follow, it forgets a move it was waiting on
    }

    fn follow_hdr_screens(&mut self, hdr_games: &[String], screens: &[Option<String>]) {
        const WHY: &str = "the game's window is on this screen";
        let data = &self.app.data;
        let (on, off) = hdr::plan_screens(screens, &hdr::all(data), &self.owned);
        if on.is_empty() && off.is_empty() {
            return;
        }
        let ours = self.in_our_mode();
        let mut changed = false;
        for display in on {
            // Windows may refuse: tried a few times for this game on this screen, then said once and left alone
            // till the game is next started.
            let at = screens.iter().position(|screen| screen.as_deref() == Some(&display.gdi));
            let game = at.map_or("", |at| hdr_games[at].as_str());
            let key = format!("on|{game}|{}", display.key());
            if !self.tries.may(&key) {
                continue;
            }
            let start = [kv("game", game), kv("display", &display.gdi), kv("why", WHY)];
            if hdr::set(data, &display, true) {
                self.tries.clear(&key);
                self.log("hdr-on", &[start.join(" "), kv("inOurMode", ours), then("on")]);
                self.own(display);
                changed = true;
                continue;
            }
            let failures = self.tries.fail(&key);
            let again = self.tries.may(&key);
            let outcome = if again {
                "FAILED (Windows refused): tried again in a second".to_string()
            } else {
                format!(
                    "FAILED (Windows refused {HDR_TRIES} times): not tried again for this game on this screen until the game is next started"
                )
            };
            self.log(
                "hdr-on",
                &[start.join(" "), kv("try", &format!("{failures}/{HDR_TRIES}")), then(&outcome)],
            );
            if !again && !game.is_empty() {
                let text = format!(
                    "Couldn't switch HDR on for {} on the screen it is on: Windows refused. It is tried again when the game is next started.",
                    self.display_name(game)
                );
                self.problem(game, "hdr-screen", &text);
            }
        }
        for display in off {
            // Refused a few times already: left for the next settle. Refused now: HDR is still on, and still ours.
            if self.tries.may(&format!("off|{}", display.key())) {
                self.restore_brightness_on(&display);
            }
            if to_sdr(self.app, &mut self.tries, &display, "no running game is on this screen", true) {
                self.disown(&display);
                changed = true;
            }
        }
        if !changed {
            return;
        }
        if ours {
            self.keep_mode();
        }
        self.update_tray();
    }

    fn remember_screen(&mut self, game: &str, screen: &str) {
        if self.screens.get(game).is_some_and(|was| was == screen) {
            return;
        }
        self.screens.insert(game.to_string(), screen.to_string());
        self.app.data.write_screen(game, screen);
    }

    // ---- telling the user ----

    /// Something is wrong with a game's own switch: a notification the first time this reason comes up since the
    /// game was started, and the text kept for the game's page either way.
    fn problem(&mut self, game: &str, reason: &str, text: &str) {
        if self.notices.tell(game, reason, text) {
            self.hint(text);
        } else {
            let outcome = "not notified again (said once since this game was started): kept on the game's page";
            self.log(
                "hint-kept",
                &[kv("game", game), kv("reason", reason), kv("text", text), then(outcome)],
            );
        }
    }

    /// A setup hint: a notification that also stays in the flyout's status card.
    fn hint(&mut self, text: &str) {
        self.notice = Some(text.to_string());
        self.log("hint", &[kv("text", text)]);
        tray::notify(text);
    }

    // ---- pause and the wait before SDR ----

    /// Paused: what this app switched goes back at once and nothing switches until it is resumed. Games are still
    /// followed meanwhile, so resuming switches for the ones that are running.
    pub fn set_paused(&mut self, on: bool) {
        if on == self.paused {
            return;
        }
        self.paused = on;
        self.log(
            if on { "pause" } else { "resume" },
            &[
                kv("ours", &self.ours()),
                kv("hdrOwned", self.owned.len()),
                kv("running", self.running.len()),
                then(if on {
                    "everything this app switched goes back now"
                } else {
                    "switching again for the games that run"
                }),
            ],
        );
        if on {
            self.stop_grace();
            self.stop_steam();
            self.revert_resolution();
            self.restore_stray_scaling();
            self.restore_brightness();
            self.all_to_sdr(false);
            tray::notify(&format!(
                "Paused: HDR and resolutions stay as they are until you resume ({HOTKEY_TEXT})."
            ));
        } else {
            if self.hdr_running() {
                self.switch_on(None);
            }
            self.reapply_profiles();
            tray::notify("Resumed.");
        }
        self.update_tray();
    }

    // ---- SDR while recording ----

    /// A recording app started (its exe) or closed (None). While it runs, HDR this app turned on goes back to SDR,
    /// so a recording keeps its colours; once it closes, a game that is still running gets its HDR back. HDR turned
    /// on elsewhere is left alone, as always.
    fn set_recorder(&mut self, exe: Option<&str>) {
        if exe == self.recorder.as_deref() {
            return;
        }
        self.recorder = exe.map(str::to_string);
        let (owned, hdr_running) = (self.owned.len(), self.hdr_running());
        let outcome = match exe {
            None => "closed: HDR may come back for a running game",
            Some(_) if owned > 0 => "running: HDR this app switched goes off and is held off",
            Some(_) => "running: HDR is held off",
        };
        self.log(
            "recorder",
            &[kv("exe", exe), kv("hdrOwned", owned), kv("hdrRunning", hdr_running), then(outcome)],
        );
        match exe {
            // The SDR brightness goes back first. A competitive mode of this app's is kept, as at a settle.
            Some(exe) if owned > 0 => {
                let ours = self.in_our_mode();
                self.restore_brightness();
                self.all_to_sdr(false);
                if ours {
                    self.keep_mode();
                }
                tray::notify(&format!("HDR is off while {} runs.", recording::shown_name(&self.recorders, exe)));
            }
            None if hdr_running => {
                self.switch_on(None);
            }
            _ => {}
        }
        self.update_tray();
    }

    fn set_sdr_while_recording(&mut self, on: bool) {
        self.sdr_while_recording = on;
        self.app.data.write_int("SdrWhileRecording", i32::from(on));
        if on {
            self.rescan();
        } else {
            self.set_recorder(None);
        }
    }

    /// recorders.txt, written first if it isn't there. A file that can't be read just now leaves the list as it was.
    fn load_recorders(&mut self) {
        let file = self.app.data.dir.join("recorders.txt");
        if !file.is_file() {
            self.app.guard.save_lines(&file, &recording::header());
        }
        let Some(lines) = games::read_list(&file, &self.app.guard) else {
            return;
        };
        self.recorders = recording::parse(&lines);
        if self.recorder.as_ref().is_some_and(|exe| !self.recorders.contains_key(exe)) {
            self.set_recorder(None); // taken off the list
        }
    }

    /// Start with Windows on or off. A Run key that can't be changed (a policy, security software) is logged and
    /// left as it is.
    fn set_start_with_windows(&mut self, on: bool) {
        let done = std::env::current_exe()
            .map_err(|e| e.to_string())
            .and_then(|exe| self.app.data.set_start_with_windows(on, &exe));
        if let Err(e) = done {
            self.app.guard.error("Couldn't change Start with Windows", &e);
        }
    }

    fn set_delay(&mut self, seconds: i32) {
        self.delay = valid_delay(seconds);
        self.app.data.write_int("SdrDelay", self.delay);
        if self.grace.is_some() {
            // The countdown starts again at the new length.
            tray::set_timer(GRACE, self.delay as u32 * 1000);
            self.grace = Some(Instant::now());
        }
    }

    // ---- the game list ----

    fn load_list(&mut self) {
        self.list.load(&self.app.data.dir.join("games.txt"), &self.app.guard);
        self.listed = self.list.games.iter().cloned().collect();
    }

    /// The flyout's switch for a game: onto the list, or onto the "never" list so the next scan doesn't add it again.
    fn set_game_hdr(&mut self, exe: &str, on: bool) {
        let name = exe.to_string();
        let (to, from) = if on {
            (&mut self.list.games, &mut self.list.excluded)
        } else {
            (&mut self.list.excluded, &mut self.list.games)
        };
        from.retain(|listed| *listed != name);
        if !to.contains(&name) {
            to.push(name.clone());
        }
        if on {
            self.list.labels.entry(name).or_insert_with(|| "added by hand".to_string());
        }
        self.list.save(&self.app.data.dir.join("games.txt"), &self.app.guard);
        self.listed = self.list.games.iter().cloned().collect();
        if on {
            self.rescan();
        } else {
            self.forget_removed();
        }
    }

    // ---- the game scan ----

    /// Looks for newly installed games on a thread of its own, at below-normal priority, so switching never waits
    /// for it; what it finds is merged once it is done (`scanned`). Asked again while one runs: nothing more.
    fn scan_in_background(&mut self, announce: bool) {
        if self.scanning.is_some() {
            return;
        }
        // Steam's folder is read here, on the UI thread: the checks' registry is a thread's own (data.rs).
        let (app, steam) = (self.app, steam::folder(&self.app.data));
        let thread = std::thread::Builder::new().name("Game scan".to_string()).spawn(move || {
            discover::below_normal();
            // Why: as in the C# app, a scan that fails finds nothing; the panic is still written to error.log.
            let found = crate::carry_on(|| discover::scan(&Roots::of_this_pc(steam), &app.guard)).unwrap_or_default();
            tray::post(tray::SCANNED, 0);
            found
        });
        match thread {
            Ok(thread) => self.scanning = Some((thread, announce)),
            Err(e) => self.app.guard.error("Couldn't start the game scan", &e.to_string()),
        }
    }

    /// The scan's thread is done (it ends right after it says so): what it found goes onto the list.
    fn scanned(&mut self) {
        let Some((thread, announce)) = self.scanning.take() else { return };
        let found = thread.join().unwrap_or_default();
        self.merge_found(&found, announce);
    }

    /// A game found that isn't on either list is added with its launcher's note. Nothing the user wrote is changed,
    /// reordered or removed: a game on the never list stays there, and only a game added by hand (or without a
    /// note) is given the launcher's note. A line the user deleted is found again, as the file's header says.
    fn merge_found(&mut self, found: &[Found], announce: bool) {
        let list = &mut self.list;
        let added: Vec<&Found> = found
            .iter()
            .filter(|f| !list.games.contains(&f.name) && !list.excluded.contains(&f.name))
            .collect();
        for f in &added {
            list.games.push(f.name.clone());
            list.labels.insert(f.name.clone(), f.label.clone());
        }
        let unnamed: Vec<&Found> = found
            .iter()
            .filter(|f| list.games.contains(&f.name) && list.labels.get(&f.name).is_none_or(|label| label == "added by hand"))
            .collect();
        for f in &unnamed {
            list.labels.insert(f.name.clone(), f.label.clone());
        }
        self.listed = self.list.games.iter().cloned().collect();
        if !added.is_empty() || !unnamed.is_empty() {
            self.list.save(&self.app.data.dir.join("games.txt"), &self.app.guard);
        }
        if !added.is_empty() {
            self.rescan(); // a game just added may be running already
            let names: Vec<&str> = added.iter().take(3).map(|f| f.label.as_str()).collect();
            let (s, more) = (if added.len() == 1 { "" } else { "s" }, if added.len() > 3 { "…" } else { "" });
            tray::notify(&format!("Found {} new game{s}: {}{more}", added.len(), names.join(", ")));
        } else if announce {
            tray::notify("No new games found.");
        }
        self.sync_due = true;
        discover::trim();
    }

    /// The note a list has for a game ("Steam: Cyberpunk 2077"): games.txt's, else resolutions.txt's, else its name.
    fn label_of<'a>(&'a self, name: &'a str) -> &'a str {
        let label = self.list.labels.get(name).filter(|label| !label.is_empty());
        let label = label.or_else(|| self.profile_labels.get(name).filter(|label| !label.is_empty()));
        label.map_or(name, String::as_str)
    }

    /// "Dying Light: The Beast" (the launcher's name without "Steam: "), or "game.exe".
    fn display_name(&self, name: &str) -> String {
        if name.is_empty() {
            return "a game".to_string(); // a mode taken over after a restart, before its game is found
        }
        let label = self.label_of(name);
        if label == name || label == "added by hand" {
            return format!("{name}.exe");
        }
        // Why: the C# app looks for ": " within the first ten UTF-16 units, where a launcher's name ends.
        match label.find(": ") {
            Some(colon) if (1..10).contains(&label[..colon].encode_utf16().count()) => label[colon + 2..].to_string(),
            _ => label.to_string(),
        }
    }

    // ---- the tray ----

    /// "HDR on – Dying Light: The Beast", "Waiting for a game", …: the tray icon's tooltip, with a second line such as
    /// "2368 × 1332 – Counter-Strike 2" while a competitive resolution is set.
    fn status_text(&self, displays: &[Display]) -> String {
        if self.paused {
            return format!("Paused – {HOTKEY_TEXT} resumes");
        }
        let mut hdr_games: Vec<String> = Vec::new();
        for game in self.running.iter().filter(|r| self.listed.contains(&r.name)) {
            let name = self.display_name(&game.name);
            if !hdr_games.contains(&name) {
                hdr_games.push(name);
            }
        }
        let any_on = displays.iter().any(|d| d.on);
        let hdr = if !displays.iter().any(|d| d.supported) {
            "No HDR display".to_string()
        } else if let Some(recorder) = self.recorder.as_deref().filter(|_| !any_on) {
            format!("SDR – {} running", recording::shown_name(&self.recorders, recorder))
        } else if !hdr_games.is_empty() {
            format!("HDR on – {}", hdr_games.join(", "))
        } else if any_on {
            "HDR is on".to_string()
        } else {
            "Waiting for a game".to_string()
        };
        match self.mode_status() {
            None => hdr,
            Some(mode) if !hdr_games.is_empty() || self.recorder.is_some() || any_on => format!("{hdr}\n{mode}"),
            Some(mode) => mode, // "Waiting for a game" adds nothing here
        }
    }

    /// Every change of state comes through here.
    fn update_tray(&mut self) {
        self.sync_brightness();
        let displays = hdr::all(&self.app.data);
        let tip = tray::tooltip(VERSION, &self.status_text(&displays));
        tray::show(displays.iter().any(|d| d.on), &tip);
        self.sync_due = true;
    }

    // ---- the log ----

    /// Every display's HDR: "\\.\DISPLAY1:on:ours,\\.\DISPLAY2:off,\\.\DISPLAY3:unsupported".
    fn hdr_text(&self) -> String {
        let all = hdr::all(&self.app.data);
        if all.is_empty() {
            return "none".to_string();
        }
        let one = |d: &Display| {
            let state = if !d.supported {
                "unsupported"
            } else if d.on {
                "on"
            } else {
                "off"
            };
            let ours = if self.owned.iter().any(|o| o.same(d)) { ":ours" } else { "" };
            format!("{}:{state}{ours}", d.gdi)
        };
        all.iter().map(one).collect::<Vec<_>>().join(",")
    }

    // ---- the ways out ----

    /// Exit: SDR again, whatever is still running.
    pub fn exit(&mut self) {
        #[cfg(windows)]
        steam::stop();
        self.log(
            "exit",
            &[
                kv("ours", &self.ours()),
                kv("hdrOwned", self.owned.len()),
                kv("running", self.running.len()),
                then("putting back whatever is still switched"),
            ],
        );
        for timer in [
            SCAN,
            GRACE,
            RELOAD,
            STEAM,
            LATER,
            MODE_CHECK,
            STRETCH_VERIFY,
            UPDATE_CHECK,
            RESTART,
            FAILED_BACK,
            TRIM,
        ] {
            tray::kill_timer(timer);
        }
        (self.grace, self.steam, self.mode_check, self.stretch_verify) = (None, None, false, false);
        for game in self.running.drain(..) {
            if let Some(watch) = game.watch {
                watch.stop();
            }
        }
        self.settle();
    }

    // ---- what the flyout shows ----

    /// Everything the flyout shows, read afresh. Changes nothing.
    fn snapshot(&self) -> Snapshot {
        let data = &self.app.data;
        let displays = hdr::all(data);
        let primary = hdr::primary_gdi(data);
        let connected: Vec<String> = displays.iter().map(|d| d.gdi.clone()).collect();
        let file = |name: &str| data.dir.join(name).display().to_string();
        let name_of = |d: &Display| hdr::names(data, d).0;

        // The game Live is about: one with HDR first, else one with a resolution, else the first.
        let mut running = self.running.iter().map(|r| &r.name);
        let game = (running.clone().find(|name| self.listed.contains(*name)))
            .or_else(|| running.clone().find(|name| self.profiles.contains_key(*name)))
            .or_else(|| running.next());
        let left = |since: Instant| (i64::from(self.delay) * 1000 - since.elapsed().as_millis() as i64).max(0) as i32;

        let listed = self.list.games.iter().map(|exe| (exe, true));
        let excluded = self.list.excluded.iter().map(|exe| (exe, false));
        let on_lists = |exe: &String| self.list.games.contains(exe) || self.list.excluded.contains(exe);
        let profiled = self.profiles.keys().filter(|exe| !on_lists(exe)).map(|exe| (exe, false));
        let games = listed.chain(excluded).chain(profiled).map(|(exe, hdr)| contract::Game {
            exe: exe.clone(),
            name: self.display_name(exe),
            label: self.list.labels.get(exe).cloned().unwrap_or_default(),
            hdr,
            running: self.running.iter().any(|r| r.name == *exe),
            area: self.profiles.get(exe).copied(),
            stretch: self.stretch_of(exe),
            brightness: self.brightness.get(exe).copied(),
            problem: self.notices.latest(exe).map(str::to_string),
            display: target_display(self.screens.get(exe).map(String::as_str), &primary, &connected).0,
        });

        Snapshot {
            app: AppInfo {
                version: VERSION.to_string(),
                hotkey_text: HOTKEY_TEXT.to_string(),
                hotkey_registered: self.hotkey,
                data_dir: data.dir.display().to_string(),
                games_file: file("games.txt"),
                resolutions_file: file("resolutions.txt"),
                brightness_file: file("brightness.txt"),
                switch_log_file: file("display.log"),
            },
            settings: Settings {
                delay_secs: self.delay,
                sdr_while_recording: self.sdr_while_recording,
                start_with_windows: data.starts_with_windows(),
            },
            live: Live {
                paused: self.paused,
                hdr_supported: displays.iter().any(|d| d.supported),
                hdr_on: displays.iter().any(|d| d.on),
                hdr_ours: !self.owned.is_empty(),
                game: game.cloned(),
                // The monitor in play: the one with HDR on for the game, else the one with its resolution.
                screen: self
                    .owned
                    .first()
                    .cloned()
                    .or_else(|| self.res_display())
                    .as_ref()
                    .and_then(name_of),
                grace_left_ms: self.grace.map(left),
                brightness: (self.bright_back >= 0 && self.bright_set >= 0).then(|| brightness::percent_of(self.bright_set)),
                brightness_left: self.bright_left.is_some(),
                active: self.active(),
                scaling_stray: self.scaling_stray(),
                recorder: self.recorder.as_deref().map(|exe| recording::shown_name(&self.recorders, exe)),
                steam_starting: self.steam_starting(),
            },
            games: games.collect(),
            displays: displays
                .iter()
                .map(|d| {
                    let mut shown = contract::Display {
                        gdi: d.gdi.clone(),
                        name: name_of(d).unwrap_or_default(),
                        primary: d.gdi == primary,
                        ..Default::default()
                    };
                    self.display_modes(&mut shown);
                    shown
                })
                .collect(),
            notice: self.notice.clone(),
            scanning: self.scanning.is_some(),
            windows_sdr_level: self.windows_sdr_level(),
            update: self.update_shown(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::DELAY_CHOICES;
    use crate::prop;

    const D1: &str = r"\\.\DISPLAY1";
    const D2: &str = r"\\.\DISPLAY2";
    const D3: &str = r"\\.\DISPLAY3";
    const D4: &str = r"\\.\DISPLAY4";

    fn two_screens() -> Vec<String> {
        vec![D1.to_string(), D2.to_string()]
    }

    #[test]
    fn delay_cycle() {
        assert_eq!(1, valid_delay(0), "at least 1 s");
        assert_eq!(600, valid_delay(100000), "at most 10 minutes");
    }

    // The wait before SDR comes back is stored in the registry. Whatever is there (also a value set by hand, or
    // nonsense), what is used is always a wait the timer can run.
    #[test]
    fn prop_safe_stored_delay_is_always_usable() {
        prop::for_all(
            "a stored wait is always one the timer can run",
            0,
            |g| {
                let (any, small, choice) = (g.int(-100, 700) as i32, g.int(0, 70) as i32, g.pick(&DELAY_CHOICES));
                g.pick(&[any, small, choice, i32::MIN, i32::MAX, 0, -1])
            },
            |&stored| {
                let valid = valid_delay(stored);
                if !(1..=600).contains(&valid) {
                    return Some(format!("a stored {stored} is used as {valid} s"));
                }
                let expected = if (1..=600).contains(&stored) {
                    stored
                } else if stored < 1 {
                    1
                } else {
                    600
                };
                (valid != expected).then(|| format!("a stored {stored} became {valid}"))
            },
        );
    }

    #[test]
    fn target_display_is_the_games_screen() {
        let (target, why) = target_display(Some(D2), D1, &two_screens());
        assert_eq!(D2, target, "the screen the game was on last time");
        assert_eq!("games-screen(remembered)", why, "why: remembered");
        let (target, why) = target_display(Some(D1), D1, &two_screens());
        assert_eq!(D1, target, "remembered, and it is the main one");
        assert_eq!("games-screen(remembered,primary)", why, "why: remembered and primary");
    }

    #[test]
    fn target_display_falls_back_to_the_main_display() {
        let (target, why) = target_display(None, D1, &two_screens());
        assert_eq!(D1, target, "never seen: the main display");
        assert_eq!("primary(no-remembered-screen)", why, "why: nothing remembered");
        assert_eq!(D1, target_display(Some(""), D1, &two_screens()).0, "an empty memory is none");
        let (target, why) = target_display(Some(D3), D1, &two_screens());
        assert_eq!(D1, target, "its screen is unplugged: the main display");
        assert_eq!(r"primary(remembered=\\.\DISPLAY3,not-connected)", why, "why: not connected");
        assert_eq!(
            D2,
            target_display(Some(D3), D2, &two_screens()).0,
            "the main display is whichever Windows says, not the first"
        );
        // The C# check's "no list of screens" (a null list) is an empty one here.
        assert_eq!(D1, target_display(Some(D2), D1, &[]).0, "no screens: the main display");
    }

    // With two screens the competitive mode went on the display HDR would pick, not the game's (4feec3b). Whatever a
    // game remembers and whatever is plugged in: its mode goes on the screen it was on last time if that is
    // connected, and on the main display otherwise, never on any third one.
    #[test]
    fn prop_sw_target_is_the_games_screen_or_the_main_one() {
        const SCREENS: [&str; 4] = [D1, D2, D3, D4];
        prop::for_all(
            "the mode's display is the game's last screen if connected, else the main display, never another",
            0,
            |g| {
                let connected: Vec<String> = SCREENS.iter().filter(|_| g.bool()).map(|s| s.to_string()).collect();
                let remembered = g.pick(&[None, Some(""), Some(D1), Some(D2), Some(D3), Some(D4)]);
                (remembered, g.pick(&SCREENS), if g.one_in(10) { Vec::new() } else { connected })
            },
            |(remembered, primary, connected)| {
                let (target, why) = target_display(*remembered, primary, connected);
                let there = remembered.is_some_and(|screen| !screen.is_empty() && connected.iter().any(|c| c == screen));
                if target != if there { remembered.unwrap_or_default() } else { *primary } {
                    return Some(format!("goes on {target}"));
                }
                (!why.starts_with(if there { "games-screen" } else { "primary" })).then(|| format!("the log says: {why}"))
            },
        );
    }

    #[test]
    fn notices_once_per_launch() {
        let mut n = Notices::default();
        assert!(n.tell("cs2.exe", "missing", "No 2368 × 1332"), "the first time: notify");
        assert!(
            !n.tell("cs2.exe", "missing", "No 2368 × 1332"),
            "the same reason again in this launch: quiet"
        );
        assert!(
            n.tell("cs2.exe", "refused", "Couldn't switch"),
            "another reason isn't silenced by the first (they used to share one key)"
        );
        assert!(n.tell("valorant.exe", "missing", "No 1776 × 1332"), "another game has its own");
        n.launch("cs2.exe");
        assert!(
            n.tell("cs2.exe", "missing", "No 2368 × 1332"),
            "the game was started again: said again"
        );
        assert!(n.tell("cs2.exe", "refused", "Couldn't switch"), "every reason of that game");
        assert!(
            !n.tell("valorant.exe", "missing", "No 1776 × 1332"),
            "the other game wasn't started again: still quiet"
        );
        n.launch("CS2.EXE");
        assert!(n.tell("cs2.exe", "missing", "x"), "names are compared without case");
        n.launch("cs2");
        assert!(
            !n.tell("cs2.exe", "missing", "x"),
            "a name that only starts the same is another game"
        );
    }

    #[test]
    fn notices_latest_stays_until_next_switch() {
        let mut n = Notices::default();
        assert_eq!(None, n.latest("cs2.exe"), "nothing said yet");
        n.tell("cs2.exe", "missing", "first");
        n.tell("cs2.exe", "missing", "second");
        assert_eq!(
            Some("second"),
            n.latest("cs2.exe"),
            "the latest is kept even when it wasn't notified"
        );
        n.launch("cs2.exe");
        assert_eq!(
            Some("second"),
            n.latest("cs2.exe"),
            "a new start alone doesn't remove it: the switch may fail again"
        );
        n.clear("cs2.exe");
        assert_eq!(None, n.latest("cs2.exe"), "a new switch begins: gone, unless it comes up again");
        n.tell("cs2.exe", "missing", "third");
        assert_eq!(Some("third"), n.latest("cs2.exe"), "and kept again");
        n.forget("cs2.exe");
        assert_eq!(None, n.latest("cs2.exe"), "the profile changed: nothing kept");
        assert!(n.tell("cs2.exe", "missing", "x"), "and everything is said again");
        assert_eq!(None, n.latest("valorant.exe"), "another game's page shows nothing of it");
    }

    // Notices shared one key and were said once per session instead of once per start of the game (ccdc640). For any
    // interleaving of games, reasons and new starts: a reason is notified exactly when it hasn't been said for that
    // game since the game was last started; one game's start brings back only its own; and the latest text stays on
    // the game's page until the next switch for it.
    #[test]
    fn prop_sw_notices_once_per_start() {
        const GAMES: [&str; 5] = ["cs2", "cs2.exe", "CS2", "valorant", "Valorant"];
        const REASONS: [&str; 6] = ["missing", "no-stretch", "rate", "reset", "own", "OWN"];
        prop::for_all(
            "each reason is notified once per start of its game, whatever else is said and started in between",
            0,
            |g| g.list(1, 80, |g| (g.pick(&[0, 0, 0, 0, 1, 2]), g.int(0, 4) as usize, g.int(0, 5) as usize)),
            |ops| {
                let mut n = Notices::default();
                let mut said: HashSet<String> = HashSet::new();
                let mut latest: HashMap<String, String> = HashMap::new();
                for (step, &(op, game, reason)) in ops.iter().enumerate() {
                    let (step, game, reason) = (step + 1, GAMES[game], REASONS[reason]);
                    let key = game.to_lowercase();
                    match op {
                        0 => {
                            let text = format!("text {step}");
                            let expected = said.insert(format!("{key}/{}", reason.to_lowercase()));
                            if n.tell(game, reason, &text) != expected {
                                let what = if expected {
                                    "wasn't notified, though it hasn't been said since the game started"
                                } else {
                                    "was notified again in the same start"
                                };
                                return Some(format!("step {step}: {reason} for {game} {what}"));
                            }
                            latest.insert(key, text);
                        }
                        1 => {
                            n.launch(game);
                            said.retain(|k| !k.starts_with(&format!("{key}/")));
                        }
                        _ => {
                            n.clear(game);
                            latest.remove(&key);
                        }
                    }
                    for name in GAMES {
                        let kept = latest.get(&name.to_lowercase()).map(String::as_str);
                        if n.latest(name) != kept {
                            return Some(format!(
                                "step {step}: the page of {name} shows {:?}, expected {kept:?}",
                                n.latest(name)
                            ));
                        }
                    }
                }
                None
            },
        );
    }
}

/// The engine at work, on made-up displays, programs and a registry of the check's own (see hdr.rs, scan.rs and
/// data.rs): what it switches, and the lines it writes, which are the C# app's for the same events.
#[cfg(all(test, not(windows)))]
mod runs {
    use std::cell::Cell;
    use std::fs;
    use std::sync::Mutex;

    use super::*;
    use crate::guard::Guard;
    use crate::scan::sim::{Program, RUNNING};
    use crate::switchlog::SwitchLog;
    use crate::testkit::{starts_like, TempDir, MILLIS};
    use crate::tray::sim::{HOTKEY_TAKEN, NOTIFIED, SHOWN, TIMERS};

    const LG: &str = r"\\.\DISPLAY1|\\?\DISPLAY#LG#1|LG 27GR95QE|hdr primary";
    const DELL: &str = r"\\.\DISPLAY2|\\?\DISPLAY#DEL#2|Dell U2723QE|hdr";
    const CS2: &str = "cs2.exe                             # Steam: Counter-Strike 2";
    const SLOW: &str = "once a second (a game runs, the app is paused, or the lists are empty)";
    const FAST: &str = "no game runs: looking for one four times a second";
    const OFF_1: &str = r#"hdr-off display=\\.\DISPLAY1 why="nothing needs HDR on it any more" by=event try=- -> off"#;
    /// What a settle, a pause or a dying thread writes about the mode when this app set none.
    const NO_MODE: &str = "revert -> nothing to put back (no mode of ours)";
    /// What a start writes after the first look when no game with a resolution runs.
    const STARTUP_REVERT: &str =
        "startup-revert ours=- strayScaling=-1 -> no profiled game is running: putting back what a previous run left";

    /// A data folder with its lists and displays, and what the engine wrote to display.log since it was last asked.
    struct Rig {
        dir: TempDir,
        app: &'static App,
        read: Cell<usize>,
    }

    fn setup(games: &[&str], displays: &[&str]) -> Rig {
        let dir = TempDir::new();
        fs::write(dir.join("games.txt"), games.join("\r\n")).unwrap();
        fs::write(dir.join("displays.fake"), displays.join("\r\n")).unwrap();
        // The app is shared for the life of a process; a check's own is small and simply never freed.
        let app = Box::leak(Box::new(App {
            data: crate::data::locate(Some(dir.join("").into_os_string())),
            guard: Guard::new(dir.join("error.log")),
            log: SwitchLog::new(dir.join("display.log")),
            owned: Mutex::default(),
            mode: Mutex::default(),
            bright: Mutex::default(),
        }));
        let read = Cell::new(0);
        Rig { dir, app, read }
    }

    impl Rig {
        /// The lines written since the last call, without their time.
        fn lines(&self) -> Vec<String> {
            let text = crate::testkit::text_of(&self.dir.join("display.log"));
            let all: Vec<&str> = text.split("\r\n").filter(|line| !line.is_empty()).collect();
            let new = &all[self.read.replace(all.len())..];
            assert!(new.iter().all(|line| starts_like(line, MILLIS)), "every line starts with its time");
            new.iter().map(|line| line[MILLIS.len() + 1..].to_string()).collect()
        }

        fn hdr(&self) -> Vec<bool> {
            hdr::all(&self.app.data).iter().map(|d| d.on).collect()
        }

        fn state(&self) -> Option<String> {
            fs::read_to_string(self.dir.join("hdr.state")).ok()
        }

        fn tip(&self) -> (bool, String) {
            let (on, tip) = SHOWN.with_borrow(Clone::clone);
            (on, tip.split_once('\n').unwrap().1.to_string())
        }
    }

    fn run(programs: &[(u32, &'static str, f64, Option<&'static str>)]) {
        RUNNING.set(
            programs
                .iter()
                .map(|&(pid, exe, age, screen)| Program { pid, exe, age, screen })
                .collect(),
        );
    }

    fn timer(id: usize) -> Option<u32> {
        TIMERS.with_borrow(|timers| timers.get(&id).copied())
    }

    fn said() -> Vec<String> {
        NOTIFIED.take()
    }

    /// The names of the lines: what happened, in order.
    fn names(lines: &[String]) -> Vec<&str> {
        lines.iter().map(|line| line.split(' ').next().unwrap()).collect()
    }

    /// An engine with cs2 running since just now, HDR on for it on the LG.
    fn playing() -> (Rig, Engine) {
        let rig = setup(&[CS2], &[LG]);
        run(&[(4120, "cs2.exe", 0.1, None)]);
        let engine = Engine::start(rig.app);
        assert_eq!(vec![true], rig.hdr(), "HDR is on for the game");
        rig.lines();
        (rig, engine)
    }

    #[test]
    fn a_game_that_starts_is_found_and_hdr_goes_on() {
        let rig = setup(&[CS2], &[LG]);
        run(&[(1, "explorer.exe", 900.0, None)]);
        let mut e = Engine::start(rig.app);
        assert_eq!(
            vec![
                format!(
                    r#"start version={VERSION} games=1 profiles=0 target=\\.\DISPLAY1 why="primary(a game's resolution goes on the screen the game was on last time, else here)" current=- saved=- hdr=\\.\DISPLAY1:off"#
                ),
                STARTUP_REVERT.to_string(),
                NO_MODE.to_string(),
                format!("scan-rate everyMs=250 was=1000 gamesOnLists=1 running=0 paused=no -> {FAST}"),
            ],
            rig.lines(),
            "the app is up, and looks four times a second while no game runs"
        );
        assert_eq!((Some(250), None), (timer(SCAN), timer(GRACE)), "one timer ticks");
        assert_eq!((false, "Waiting for a game".to_string()), rig.tip());

        e.on_timer(SCAN);
        assert!(rig.lines().is_empty(), "a look that finds nothing writes nothing");

        run(&[(1, "explorer.exe", 900.0, None), (4120, "CS2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        assert_eq!(
            vec![
                "scan-detected pid=4120 exe=cs2 ageMs=100 ageFrom=start-time scanEveryMs=250 hdrListed=yes profiled=no exitWatched=yes running=1 steamPending=no graceRunning=no".to_string(),
                "launch game=cs2 from=process steamStartedIt=no othersRunning=0 -> a new start: its notices are shown again if they come up".to_string(),
                r"hdr-on game=cs2 display=\\.\DISPLAY1 inOurMode=no -> on".to_string(),
                r"tracked pid=4120 exe=cs2 hdrSwitched=yes modeSwitched=no ours=- hdr=\\.\DISPLAY1:on:ours".to_string(),
                "grace-skip ours=- hdrOwned=1 hdrRunning=yes profiledRunning=no -> still needed by a running game".to_string(),
                format!("scan-rate everyMs=1000 was=250 gamesOnLists=1 running=1 paused=no -> {SLOW}"),
            ],
            rig.lines(),
            "the C# app's lines for a game found as it starts, key for key"
        );
        assert_eq!(vec![true], rig.hdr(), "HDR is on");
        assert_eq!(
            Some("\\\\?\\DISPLAY#LG#1\r\n".to_string()),
            rig.state(),
            "and hdr.state says whose it is"
        );
        assert_eq!(Some(1000), timer(SCAN), "a game runs: once a second");
        assert_eq!((true, "HDR on – Counter-Strike 2".to_string()), rig.tip(), "the icon is amber");
        assert!(said().is_empty(), "found as it started: nothing to say");
        assert_eq!(rig.app.owned.lock().unwrap().len(), 1, "what a dying thread would put back");
    }

    #[test]
    fn without_an_hdr_display_the_game_is_followed_and_nothing_switches() {
        let rig = setup(&[CS2], &[r"\\.\DISPLAY1|||primary"]);
        run(&[(4120, "cs2.exe", -1.0, None)]);
        let mut e = Engine::start(rig.app);
        let lines = rig.lines();
        assert_eq!(
            vec!["start", "scan-detected", "launch", "hdr-on", "tracked", "startup-revert", "revert"],
            names(&lines),
            "found by the first look; the scan stays at once a second"
        );
        assert_eq!(
            "scan-detected pid=4120 exe=cs2 ageMs=unknown ageFrom=none(running-before-the-first-look) scanEveryMs=1000 hdrListed=yes profiled=no exitWatched=no running=1 steamPending=no graceRunning=no",
            lines[1],
            "a game Windows won't open, there before the app looked"
        );
        assert_eq!("hdr-on game=cs2 display=- -> skipped (no display that can do HDR)", lines[3]);
        assert_eq!(
            r"tracked pid=4120 exe=cs2 hdrSwitched=no modeSwitched=no ours=- hdr=\\.\DISPLAY1:unsupported",
            lines[4]
        );
        assert_eq!((false, "No HDR display".to_string()), rig.tip());
        assert_eq!(None, rig.state(), "nothing switched, nothing to remember");

        // Its exit can't be waited for: the once-a-second look notices it.
        run(&[]);
        e.on_timer(SCAN);
        assert_eq!(
            vec![
                "game-exit pid=4120 exe=cs2 running=0 hdrRunning=no profiledRunning=no ours=-".to_string(),
                format!("scan-rate everyMs=250 was=1000 gamesOnLists=1 running=0 paused=no -> {FAST}"),
            ],
            rig.lines(),
            "nothing was switched, so there is nothing to wait for"
        );
        assert_eq!(None, timer(GRACE));
    }

    #[test]
    fn a_game_that_closes_gets_sdr_back_after_the_wait() {
        let (rig, mut e) = playing();
        run(&[]);
        e.posted(tray::EXITED, 4120);
        assert_eq!(
            vec![
                "game-exit pid=4120 exe=cs2 running=0 hdrRunning=no profiledRunning=no ours=-",
                "grace-start seconds=3 for=SDR ours=- hdrOwned=1 running=0",
            ],
            rig.lines(),
            "the wait starts at once"
        );
        assert_eq!(Some(3000), timer(GRACE), "three seconds");
        assert_eq!(vec![true], rig.hdr(), "HDR stays on meanwhile");
        let left = e.snapshot().live.grace_left_ms.expect("counting down");
        assert!((2000..=3000).contains(&left), "the flyout counts down from {left} ms");

        e.on_timer(SCAN);
        assert_eq!(
            vec![format!(
                "scan-rate everyMs=250 was=1000 gamesOnLists=1 running=0 paused=no -> {FAST}"
            )],
            rig.lines(),
            "no game runs: four looks a second again"
        );
        e.posted(tray::EXITED, 4120);
        assert!(rig.lines().is_empty(), "an exit told twice is one exit");

        e.on_timer(GRACE);
        assert_eq!(
            vec![
                "grace-fire afterSeconds=3",
                "settle hdrBack=yes modeBack=no ours=- running=0 hdrRunning=no profiledRunning=no strayScaling=-1",
                NO_MODE,
                OFF_1,
            ],
            rig.lines()
        );
        assert_eq!(
            (vec![false], None),
            (rig.hdr(), rig.state()),
            "SDR again, and nothing left to remember"
        );
        assert_eq!(
            (None, Some(250)),
            (timer(GRACE), timer(SCAN)),
            "the wait is over; only the scan ticks"
        );
        assert_eq!((false, "Waiting for a game".to_string()), rig.tip());
        assert_eq!(None, e.snapshot().live.grace_left_ms);
        assert!(rig.app.owned.lock().unwrap().is_empty());
    }

    #[test]
    fn the_wait_is_the_stored_one() {
        for (stored, seconds) in [(None, 3), (Some(10), 10), (Some(0), 1), (Some(100_000), 600)] {
            let rig = setup(&[CS2], &[LG]);
            if let Some(stored) = stored {
                rig.app.data.write_int("SdrDelay", stored);
            }
            run(&[(4120, "cs2.exe", 0.1, None)]);
            let mut e = Engine::start(rig.app);
            run(&[]);
            e.posted(tray::EXITED, 4120);
            assert_eq!(Some(seconds as u32 * 1000), timer(GRACE), "SdrDelay {stored:?}");
            assert_eq!(
                format!("grace-start seconds={seconds} for=SDR ours=- hdrOwned=1 running=0"),
                rig.lines().last().unwrap().as_str()
            );
            assert_eq!(seconds, e.snapshot().settings.delay_secs);

            // The flyout sets another: stored, and the countdown starts again at the new length.
            e.send(Command::SetDelay(30));
            assert_eq!((Some(30_000), Some(30)), (timer(GRACE), rig.app.data.read_int("SdrDelay")));
            let left = e.snapshot().live.grace_left_ms.unwrap();
            assert!((29_000..=30_000).contains(&left), "{left}");
            e.on_timer(GRACE);
            assert_eq!("grace-fire afterSeconds=30", rig.lines()[0]);
            e.send(Command::SetDelay(-5));
            assert_eq!(
                (1, None),
                (e.snapshot().settings.delay_secs, timer(GRACE)),
                "never a wait the timer can't run"
            );
        }
    }

    #[test]
    fn a_game_started_again_inside_the_wait_cancels_it() {
        let (rig, mut e) = playing();
        run(&[]);
        e.posted(tray::EXITED, 4120);
        assert_eq!(Some(3000), timer(GRACE));
        rig.lines();

        run(&[(5000, "cs2.exe", 0.2, None)]);
        e.on_timer(SCAN);
        let lines = rig.lines();
        assert_eq!(vec!["scan-detected", "launch", "hdr-on", "tracked", "grace-skip"], names(&lines));
        assert!(lines[0].ends_with("running=1 steamPending=no graceRunning=yes"), "{}", lines[0]);
        assert_eq!(
            r"hdr-on game=cs2 display=\\.\DISPLAY1 -> skipped (HDR already on: not ours to switch back)", lines[2],
            "HDR is still on from the first start"
        );
        assert_eq!(
            "grace-skip ours=- hdrOwned=1 hdrRunning=yes profiledRunning=no -> still needed by a running game",
            lines[4]
        );
        assert_eq!(None, timer(GRACE), "the wait is off");
        assert_eq!(
            (vec![true], 1),
            (rig.hdr(), e.owned.len()),
            "HDR stays on, and stays this app's to switch off"
        );
        e.on_timer(GRACE); // a tick that was already on its way
        assert_eq!(vec![true], rig.hdr(), "even a late tick switches nothing while the game runs");
    }

    #[test]
    fn a_second_game_keeps_hdr_on_until_the_last_one_closes() {
        let rig = setup(&[CS2, "eldenring.exe"], &[LG]);
        run(&[
            (1, "cs2.exe", 0.1, None),
            (2, "eldenring.exe", 0.1, None),
            (3, "cs2.exe", 0.0, None),
        ]);
        let mut e = Engine::start(rig.app);
        let lines = rig.lines();
        assert_eq!(3, lines.iter().filter(|line| line.starts_with("scan-detected")).count());
        assert!(
            lines.contains(
                &"launch game=cs2 from=process steamStartedIt=no othersRunning=1 -> not a new start: notices already shown stay quiet"
                    .to_string()
            ),
            "a second process of a running game is not another start"
        );
        assert_eq!(
            (true, "HDR on – Counter-Strike 2, eldenring.exe".to_string()),
            rig.tip(),
            "each game once"
        );

        e.posted(tray::EXITED, 1);
        e.posted(tray::EXITED, 3);
        assert_eq!(
            vec!["game-exit", "grace-skip", "game-exit", "grace-skip"],
            names(&rig.lines()),
            "while one still runs, nothing waits"
        );
        e.posted(tray::EXITED, 2);
        assert_eq!(vec!["game-exit", "grace-start"], names(&rig.lines()));
    }

    #[test]
    fn hdr_that_was_on_before_the_game_stays_on_after_it() {
        // One display, HDR turned on by the user.
        let rig = setup(&[CS2], &[r"\\.\DISPLAY1|\\?\DISPLAY#LG#1|LG|hdr on primary"]);
        run(&[(4120, "cs2.exe", 0.1, None)]);
        let mut e = Engine::start(rig.app);
        assert!(rig
            .lines()
            .contains(&r"hdr-on game=cs2 display=\\.\DISPLAY1 -> skipped (HDR already on: not ours to switch back)".to_string()));
        assert_eq!(None, rig.state(), "not this app's");
        run(&[]);
        e.posted(tray::EXITED, 4120);
        assert_eq!(vec!["game-exit"], names(&rig.lines()), "nothing of ours is on: no wait");
        e.exit();
        assert_eq!(vec![true], rig.hdr(), "the user's HDR is still on, also after Exit");
        assert!(!rig.lines().iter().any(|line| line.starts_with("hdr-off")));

        // Two displays: the user's HDR on the first, the game's window on the second.
        let rig = setup(&[CS2], &[r"\\.\DISPLAY1|\\?\DISPLAY#LG#1|LG|hdr on primary", DELL]);
        run(&[(4120, "cs2.exe", 0.1, Some(D2))]);
        let mut e = Engine::start(rig.app);
        e.on_timer(SCAN);
        assert!(
            rig.lines().contains(
                &r#"hdr-on game=cs2 display=\\.\DISPLAY2 why="the game's window is on this screen" inOurMode=no -> on"#.to_string()
            ),
            "HDR goes on where the game is"
        );
        assert_eq!(
            (vec![true, true], Some("\\\\?\\DISPLAY#DEL#2\r\n".to_string())),
            (rig.hdr(), rig.state())
        );
        run(&[]);
        e.posted(tray::EXITED, 4120);
        e.on_timer(GRACE);
        assert_eq!(vec![true, false], rig.hdr(), "only the display this app switched goes back");
        assert_eq!(
            r#"hdr-off display=\\.\DISPLAY2 why="nothing needs HDR on it any more" by=event try=- -> off"#,
            rig.lines().last().unwrap().as_str()
        );
    }

    const D2: &str = r"\\.\DISPLAY2";

    #[test]
    fn hdr_follows_the_game_to_the_screen_its_window_is_on() {
        let rig = setup(&[CS2], &[LG, DELL]);
        run(&[(4120, "cs2.exe", 0.1, None)]);
        let mut e = Engine::start(rig.app);
        assert_eq!(vec![true, false], rig.hdr(), "no window yet: the main display");
        rig.lines();
        e.on_timer(SCAN);
        assert!(rig.lines().is_empty(), "still no window: nothing changes");

        run(&[(4120, "cs2.exe", 3.0, Some(D2))]);
        e.last_chores = -1;
        e.on_timer(SCAN);
        assert_eq!(
            vec![
                r#"hdr-on game=cs2 display=\\.\DISPLAY2 why="the game's window is on this screen" inOurMode=no -> on"#,
                r#"hdr-off display=\\.\DISPLAY1 why="no running game is on this screen" by=scan-retry try=- -> off"#,
            ],
            rig.lines()
        );
        assert_eq!(vec![false, true], rig.hdr());
        assert_eq!(Some("\\\\?\\DISPLAY#DEL#2\r\n".to_string()), rig.state());
        assert_eq!(
            Some(D2.to_string()),
            rig.app.data.read_screens().get("cs2").cloned(),
            "remembered for next time"
        );
        let shown = e.snapshot();
        assert_eq!(Some("Dell U2723QE"), shown.live.screen.as_deref(), "the monitor in play");
        assert_eq!(D2, shown.games[0].display, "and where its resolution will go");

        // The next start goes straight to that screen.
        run(&[]);
        e.posted(tray::EXITED, 4120);
        e.on_timer(GRACE);
        rig.lines();
        run(&[(4200, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        assert_eq!(r"hdr-on game=cs2 display=\\.\DISPLAY2 inOurMode=no -> on", rig.lines()[2]);
    }

    #[test]
    fn a_screen_windows_wont_switch_is_tried_three_times_and_said_once() {
        let rig = setup(&[CS2], &[LG, &format!("{DELL} refuse")]);
        run(&[(4120, "cs2.exe", 0.1, Some(D2))]);
        let mut e = Engine::start(rig.app);
        rig.lines();
        let mut lines = Vec::new();
        for _ in 0..5 {
            e.last_chores = -1;
            e.on_timer(SCAN);
            lines.extend(rig.lines().into_iter().filter(|line| !line.starts_with("scan-rate")));
        }
        let start = r#"hdr-on game=cs2 display=\\.\DISPLAY2 why="the game's window is on this screen""#;
        let text = "Couldn't switch HDR on for Counter-Strike 2 on the screen it is on: Windows refused. It is tried again when the game is next started.";
        assert_eq!(
            vec![
                format!("{start} try=1/3 -> FAILED (Windows refused): tried again in a second"),
                r#"hdr-off display=\\.\DISPLAY1 why="no running game is on this screen" by=scan-retry try=- -> off"#.to_string(),
                format!("{start} try=2/3 -> FAILED (Windows refused): tried again in a second"),
                format!(
                    "{start} try=3/3 -> FAILED (Windows refused 3 times): not tried again for this game on this screen until the game is next started"
                ),
                format!("hint text=\"{text}\""),
            ],
            lines,
            "three tries, then it is said and left alone; the screen the game left goes back all the same, as in the C# app"
        );
        assert_eq!(vec![text.to_string()], said());
        assert_eq!(vec![false, false], rig.hdr());
        let shown = e.snapshot();
        assert_eq!(
            (Some(text), Some(text)),
            (shown.notice.as_deref(), shown.games[0].problem.as_deref())
        );
    }

    #[test]
    fn hdr_windows_wont_switch_off_stays_ours_and_is_tried_again() {
        let (rig, mut e) = playing();
        fs::write(rig.dir.join("displays.fake"), format!("{LG} on refuse")).unwrap();
        run(&[]);
        e.posted(tray::EXITED, 4120);
        e.on_timer(GRACE);
        let off = r#"hdr-off display=\\.\DISPLAY1 why="nothing needs HDR on it any more""#;
        assert_eq!(
            format!("{off} by=event try=1/3 -> FAILED (Windows refused, HDR is still on): still this app's, tried again by the scan in a second"),
            rig.lines().last().unwrap().as_str()
        );
        assert_eq!(
            (1, true),
            (e.owned.len(), rig.state().is_some()),
            "still ours, and still written down"
        );
        for _ in 0..4 {
            e.last_chores = -1;
            e.on_timer(SCAN);
        }
        let lines: Vec<String> = rig.lines().into_iter().filter(|line| line.starts_with("hdr-off")).collect();
        assert_eq!(2, lines.len(), "the scan tries twice more, then stops");
        assert!(
            lines[1].starts_with(&format!("{off} by=scan-retry try=3/3 -> FAILED (Windows refused 3 times")),
            "{}",
            lines[1]
        );

        // Exit has a reason of its own: tried once more, and now Windows lets it.
        fs::write(rig.dir.join("displays.fake"), format!("{LG} on")).unwrap();
        e.exit();
        assert_eq!((vec![false], None, 0), (rig.hdr(), rig.state(), e.owned.len()));
    }

    #[test]
    fn hdr_left_on_by_a_killed_run_is_taken_back() {
        // HDR is still on, and no game runs any more: ours again, and back to SDR after the usual wait.
        let rig = setup(&[CS2], &[&format!("{LG} on"), &format!("{DELL} on")]);
        fs::write(rig.dir.join("hdr.state"), "\\\\?\\DISPLAY#LG#1\r\n\\\\?\\DISPLAY#GONE#9\r\n").unwrap();
        run(&[]);
        let mut e = Engine::start(rig.app);
        assert_eq!(
            vec![
                r"recover-hdr listed=2 takenBack=1 hdr=\\.\DISPLAY1:on:ours,\\.\DISPLAY2:on -> HDR left on by a previous run is this app's again",
                STARTUP_REVERT,
                NO_MODE,
                "grace-start seconds=3 for=SDR ours=- hdrOwned=1 running=0",
            ],
            rig.lines()[1..5]
        );
        assert_eq!(
            Some("\\\\?\\DISPLAY#LG#1\r\n".to_string()),
            rig.state(),
            "only what was taken back stays listed"
        );
        e.on_timer(GRACE);
        assert_eq!(vec![false, true], rig.hdr(), "the display that wasn't listed keeps its HDR");
        assert_eq!(None, rig.state());

        // The game is still running: taken back, and kept on for it.
        let rig = setup(&[CS2], &[&format!("{LG} on")]);
        fs::write(rig.dir.join("hdr.state"), "# by hand\n  \\\\.\\display1  \n").unwrap();
        run(&[(4120, "cs2.exe", 600.0, None)]);
        let mut e = Engine::start(rig.app);
        let lines = rig.lines();
        assert_eq!(
            vec![
                "start",
                "recover-hdr",
                "scan-detected",
                "launch",
                "hdr-on",
                "tracked",
                "grace-skip",
                "startup-revert",
                "revert",
                "grace-skip"
            ],
            names(&lines),
            "found again by its GDI name, whatever its case"
        );
        assert!(lines[4].ends_with("skipped (HDR already on: not ours to switch back)"));
        assert!(said().is_empty(), "nothing was switched late: nothing to say");
        assert_eq!((None, 1), (timer(GRACE), e.owned.len()));
        run(&[]);
        e.posted(tray::EXITED, 4120);
        e.on_timer(GRACE);
        assert_eq!(vec![false], rig.hdr(), "and it goes back when the game closes");

        // HDR is off there now (switched by hand), or the display is gone: nothing to take back.
        let rig = setup(&[CS2], &[LG, &format!("{DELL} on")]);
        fs::write(rig.dir.join("hdr.state"), "\\\\?\\DISPLAY#LG#1\r\n").unwrap();
        let e = Engine::start(rig.app);
        assert_eq!(
            r"recover-hdr listed=1 takenBack=0 hdr=\\.\DISPLAY1:off,\\.\DISPLAY2:on -> nothing to take back (HDR is off there now, or the display is gone)",
            rig.lines()[1]
        );
        assert_eq!((None, None, 0), (rig.state(), timer(GRACE), e.owned.len()), "the file goes");
        assert_eq!(vec![false, true], rig.hdr());
    }

    #[test]
    fn a_broken_state_file_never_stops_the_app() {
        let broken: [&[u8]; 5] = [
            b"",
            b"\xff\xfe\x00|||\n\x01\x02\n",
            b"\\\\?\\DISPLAY#LG",
            b"\xef\xbb\xbf\\\\?\\DISPLAY#LG#1",
            &[b'x'; 5000],
        ];
        for (n, bytes) in broken.into_iter().enumerate() {
            let rig = setup(&[CS2], &[&format!("{LG} on")]);
            fs::write(rig.dir.join("hdr.state"), bytes).unwrap();
            run(&[]);
            let e = Engine::start(rig.app);
            let lines = rig.lines();
            assert_eq!(vec!["start", "recover-hdr"], names(&lines)[..2], "file {n}");
            // Cut short inside the id: no display has that id. Whole, behind a byte order mark: it is found.
            assert_eq!(
                usize::from(n == 3),
                e.owned.len(),
                "file {n}: only a display the file names is taken back"
            );
            assert_eq!(n == 3, rig.state().is_some(), "file {n}: a file that names nothing of ours goes");
            assert_eq!(vec![true], rig.hdr(), "file {n}: nothing is switched at the start");
        }

        // Something that isn't a file in its place: left alone, and the app starts.
        let rig = setup(&[CS2], &[&format!("{LG} on")]);
        fs::create_dir(rig.dir.join("hdr.state")).unwrap();
        run(&[(4120, "cs2.exe", 0.1, None)]);
        let e = Engine::start(rig.app);
        assert_eq!(
            vec!["start", "scan-detected", "launch", "hdr-on", "tracked", "startup-revert", "revert"],
            names(&rig.lines())
        );
        assert_eq!(1, e.running.len());
    }

    #[test]
    fn paused_puts_everything_back_and_switches_nothing_until_resumed() {
        let rig = setup(&[CS2, "eldenring.exe"], &[LG]);
        run(&[(4120, "cs2.exe", 0.1, None)]);
        let mut e = Engine::start(rig.app);
        rig.lines();
        e.send(Command::SetPaused(true));
        assert_eq!(
            vec![
                "pause ours=- hdrOwned=1 running=1 -> everything this app switched goes back now",
                NO_MODE,
                OFF_1
            ],
            rig.lines()
        );
        assert_eq!(
            vec!["Paused: HDR and resolutions stay as they are until you resume (Ctrl+Alt+H).".to_string()],
            said()
        );
        assert_eq!((vec![false], None), (rig.hdr(), rig.state()), "back at once, with no wait");
        assert_eq!((false, "Paused – Ctrl+Alt+H resumes".to_string()), rig.tip());
        let shown = e.snapshot().live;
        assert!(shown.paused && !shown.hdr_on && !shown.hdr_ours && shown.game.as_deref() == Some("cs2"));
        e.send(Command::SetPaused(true));
        assert!(rig.lines().is_empty() && said().is_empty(), "paused twice is paused once");

        // A game started while paused is followed, and not switched.
        run(&[(4120, "cs2.exe", 60.0, None), (4300, "eldenring.exe", 0.1, None)]);
        e.on_timer(SCAN);
        let lines = rig.lines();
        assert_eq!(vec!["scan-detected", "launch", "hdr-on", "tracked"], names(&lines));
        assert_eq!("hdr-on game=eldenring -> skipped (paused)", lines[2]);
        e.last_chores = -1;
        e.on_timer(SCAN);
        assert_eq!(
            (vec![false], Some(1000)),
            (rig.hdr(), timer(SCAN)),
            "nothing switches; the scan stays slow"
        );
        assert!(rig.lines().is_empty());

        // Ctrl+Alt+H: the same switch the tray's window flips.
        e.set_paused(!e.paused);
        assert_eq!(
            vec![
                "resume ours=- hdrOwned=0 running=2 -> switching again for the games that run",
                r"hdr-on game=- display=\\.\DISPLAY1 inOurMode=no -> on",
            ],
            rig.lines()
        );
        assert_eq!(vec!["Resumed.".to_string()], said());
        assert_eq!((vec![true], true), (rig.hdr(), rig.state().is_some()));
        assert!(e.snapshot().app.hotkey_registered, "the hotkey was free");
    }

    #[test]
    fn paused_with_no_game_looks_once_a_second() {
        let rig = setup(&[CS2], &[LG]);
        run(&[]);
        let mut e = Engine::start(rig.app);
        e.set_paused(true);
        e.on_timer(SCAN);
        assert_eq!(Some(1000), timer(SCAN));
        assert_eq!(
            format!("scan-rate everyMs=1000 was=250 gamesOnLists=1 running=0 paused=yes -> {SLOW}"),
            rig.lines().last().unwrap().as_str()
        );
    }

    #[test]
    fn a_taken_hotkey_is_noted_and_the_app_runs() {
        HOTKEY_TAKEN.set(true);
        let rig = setup(&[CS2], &[LG]);
        run(&[(4120, "cs2.exe", 0.1, None)]);
        let e = Engine::start(rig.app);
        let app = e.snapshot().app;
        assert!(!app.hotkey_registered, "another program has Ctrl+Alt+H");
        assert_eq!("Ctrl+Alt+H", app.hotkey_text);
        assert_eq!(vec![true], rig.hdr(), "and the switch works all the same");
    }

    #[test]
    fn a_saved_list_is_read_again_without_a_restart() {
        let rig = setup(&[], &[LG]);
        run(&[(77, "dsbench-game.exe", 30.0, None)]);
        let mut e = Engine::start(rig.app);
        assert_eq!(
            vec!["start", "startup-revert", "revert"],
            names(&rig.lines()),
            "nothing on the list: nothing to look for"
        );
        assert_eq!(Some(1000), timer(SCAN));
        e.on_timer(SCAN);

        fs::write(rig.dir.join("games.txt"), "dsbench-game.exe\r\n").unwrap();
        e.posted(tray::FILES_CHANGED, 0);
        e.posted(tray::FILES_CHANGED, 0);
        assert_eq!(Some(300), timer(RELOAD), "read once the saving has stopped for 300 ms");
        assert!(rig.lines().is_empty());
        e.on_timer(RELOAD);
        assert_eq!(None, timer(RELOAD), "once");
        let lines = rig.lines();
        assert_eq!(
            vec!["scan-detected", "launch", "hdr-on", "hint", "late", "tracked", "grace-skip"],
            names(&lines)
        );
        assert!(
            lines[0].starts_with("scan-detected pid=77 exe=dsbench-game ageMs=30000 ageFrom=start-time scanEveryMs=1000 hdrListed=yes"),
            "{}",
            lines[0]
        );
        let text = "HDR came on after dsbench-game.exe started. If HDR is greyed out in the game, restart it.";
        assert_eq!(format!("hint text=\"{text}\""), lines[3]);
        assert_eq!(
            "late exe=dsbench-game ageMs=30000 hdrSwitched=yes modeSwitched=no -> the switch came after the game had started (more than 2000 ms, or for an unknown time): 'restart the game' is said once per game",
            lines[4]
        );
        assert_eq!(vec![text.to_string()], said(), "HDR came on under a running game: say so");
        assert_eq!(Some(text), e.snapshot().notice.as_deref());
        assert_eq!(vec![true], rig.hdr());

        // Taken off the list again while it runs: no longer followed, and SDR after the wait.
        fs::write(rig.dir.join("games.txt"), "# nothing\r\n").unwrap();
        e.posted(tray::FILES_CHANGED, 0);
        e.on_timer(RELOAD);
        assert_eq!(vec!["game-exit", "grace-start"], names(&rig.lines()));
        e.on_timer(GRACE);
        assert_eq!(
            (vec![false], None),
            (rig.hdr(), e.snapshot().notice),
            "and the hint goes with the last game"
        );
    }

    #[test]
    fn exit_mid_game_puts_hdr_back() {
        let (rig, mut e) = playing();
        e.exit();
        assert_eq!(
            vec![
                "exit ours=- hdrOwned=1 running=1 -> putting back whatever is still switched",
                "settle hdrBack=yes modeBack=no ours=- running=0 hdrRunning=no profiledRunning=no strayScaling=-1",
                NO_MODE,
                OFF_1,
            ],
            rig.lines()
        );
        assert_eq!((vec![false], None), (rig.hdr(), rig.state()));
        assert!(TIMERS.with_borrow(|timers| timers.is_empty()), "no timer is left ticking");
        assert!(rig.app.owned.lock().unwrap().is_empty());
    }

    #[test]
    fn a_dying_thread_puts_hdr_back_without_the_engine() {
        let (rig, e) = playing();
        let app = rig.app;
        std::thread::spawn(move || put_back(app)).join().unwrap(); // what last_chance does, on the thread that failed
        assert_eq!(vec![NO_MODE, OFF_1], rig.lines(), "the mode first: none of ours here");
        assert_eq!(
            (vec![false], None),
            (rig.hdr(), rig.state()),
            "SDR again, and the next start has nothing to take back"
        );
        put_back(app);
        assert_eq!(vec![NO_MODE], rig.lines(), "once is enough: nothing is switched again");
        drop(e);

        // Nothing of ours is on: nothing is touched.
        let rig = setup(&[CS2], &[&format!("{LG} on")]);
        put_back(rig.app);
        assert_eq!((vec![true], vec![NO_MODE.to_string()]), (rig.hdr(), rig.lines()));
    }

    #[test]
    fn display_power_and_session_changes_are_written_down() {
        let (rig, mut e) = playing();
        let state = r"display=\\.\DISPLAY1 current=- saved=- picture=- ours=- inOurMode=no stretchLost=no profiledRunning=no running=1 paused=no hdr=\\.\DISPLAY1:on:ours";
        e.posted(tray::DISPLAY_CHANGED, 32);
        e.posted(tray::POWER, 4);
        e.posted(tray::POWER, 7);
        e.posted(tray::POWER, 10);
        e.posted(tray::POWER, 18); // Windows' own "resumed", which .NET doesn't pass on
        e.posted(tray::SESSION, 7);
        e.posted(tray::SESSION, 8);
        e.posted(tray::SESSION, 0);
        e.posted(99, 0);
        assert_eq!(
            vec![
                format!("display-changed {state} -> no mode of ours: nothing to do"),
                format!("power event=Suspend {state} -> noted"),
                format!("power event=Resume {state} -> noted (no mode of ours)"),
                format!("power event=StatusChange {state} -> noted"),
                format!("session event=SessionLock {state} -> noted"),
                format!("session event=SessionUnlock {state} -> noted (no mode of ours)"),
            ],
            rig.lines()
        );
    }

    // ---- what the flyout is given ----

    /// The lists the C# render harness (TrayApp.RenderFlyout) makes up.
    const HARNESS: [&str; 10] = [
        "cs2.exe # Steam: Counter-Strike 2",
        "cyberpunk2077.exe # Steam: Cyberpunk 2077",
        "eldenring.exe # Steam: ELDEN RING",
        "valorant.exe # Riot: VALORANT",
        "r5apex.exe # EA: Apex Legends",
        "bg3.exe # GOG: Baldur's Gate 3",
        "forzahorizon5.exe # Xbox: Forza Horizon 5",
        "helldivers2.exe # Steam: HELLDIVERS 2",
        "-hades2.exe # Steam: Hades II",
        "-stardewvalley.exe # added by hand",
    ];

    fn live(e: &Engine) -> Live {
        e.snapshot().live
    }

    #[test]
    fn the_snapshot_shows_the_harness_states() {
        // idle
        let rig = setup(&HARNESS, &[LG]);
        run(&[(9, "discord.exe", 50.0, Some(D1))]);
        let mut e = Engine::start(rig.app);
        let idle = e.snapshot();
        assert_eq!(
            Live {
                hdr_supported: true,
                ..Default::default()
            },
            idle.live,
            "idle: nothing runs, nothing is on"
        );
        assert_eq!(3, idle.settings.delay_secs);
        let dir = rig.dir.join("");
        assert_eq!(
            AppInfo {
                version: VERSION.to_string(),
                hotkey_text: "Ctrl+Alt+H".to_string(),
                hotkey_registered: true,
                data_dir: dir.display().to_string(),
                games_file: dir.join("games.txt").display().to_string(),
                resolutions_file: dir.join("resolutions.txt").display().to_string(),
                brightness_file: dir.join("brightness.txt").display().to_string(),
                switch_log_file: dir.join("display.log").display().to_string(),
            },
            idle.app
        );
        assert_eq!(
            vec![contract::Display {
                gdi: D1.to_string(),
                name: "LG 27GR95QE".to_string(),
                primary: true,
                ..Default::default()
            }],
            idle.displays
        );
        let row = |exe: &str| idle.games.iter().find(|g| g.exe == exe).unwrap().clone();
        assert_eq!(10, idle.games.len(), "the library: the list and the never list");
        assert_eq!(
            contract::Game {
                exe: "cs2".to_string(),
                name: "Counter-Strike 2".to_string(),
                label: "Steam: Counter-Strike 2".to_string(),
                hdr: true,
                display: D1.to_string(),
                ..Default::default()
            },
            row("cs2")
        );
        assert_eq!(
            ("Baldur's Gate 3", "GOG: Baldur's Gate 3"),
            (row("bg3").name.as_str(), row("bg3").label.as_str())
        );
        assert_eq!(
            ("Hades II", false),
            (row("hades2").name.as_str(), row("hades2").hdr),
            "never: on the list, HDR off"
        );
        assert_eq!(
            ("stardewvalley.exe", "added by hand"),
            (row("stardewvalley").name.as_str(), row("stardewvalley").label.as_str()),
            "a game without a launcher's name goes by its exe"
        );
        assert_eq!((None, None, false), (idle.notice, idle.update, idle.scanning));

        // running: cs2, HDR on for it on the LG
        run(&[(1, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        let running = e.snapshot();
        assert_eq!(
            Live {
                hdr_supported: true,
                hdr_on: true,
                hdr_ours: true,
                game: Some("cs2".to_string()),
                screen: Some("LG 27GR95QE".to_string()),
                ..Default::default()
            },
            running.live,
            "running"
        );
        assert!(running.games.iter().all(|g| g.running == (g.exe == "cs2")), "only cs2 runs");

        // paused: cs2 runs, nothing is switched
        e.send(Command::SetPaused(true));
        assert_eq!(
            Live {
                paused: true,
                hdr_supported: true,
                game: Some("cs2".to_string()),
                ..Default::default()
            },
            live(&e),
            "paused"
        );
        e.send(Command::SetPaused(false));
        assert_eq!(running.live, live(&e), "resumed: as before");

        // grace: no game, HDR still ours, two of the three seconds left
        run(&[]);
        e.posted(tray::EXITED, 1);
        e.grace = Some(Instant::now() - std::time::Duration::from_millis(1000));
        let grace = live(&e);
        let left = grace.grace_left_ms.expect("counting down");
        assert!((1900..=2000).contains(&left), "{left} ms left");
        assert_eq!(
            Live {
                hdr_supported: true,
                hdr_on: true,
                hdr_ours: true,
                screen: Some("LG 27GR95QE".to_string()),
                grace_left_ms: Some(left),
                ..Default::default()
            },
            grace,
            "grace"
        );
        e.grace = Some(Instant::now() - std::time::Duration::from_secs(5));
        assert_eq!(Some(0), live(&e).grace_left_ms, "a tick that is late never counts below nothing");
    }

    #[test]
    fn a_snapshot_changes_nothing_and_works_without_displays() {
        let (rig, mut e) = playing();
        fs::write(rig.dir.join("displays.fake"), format!("{LG} on\r\n{DELL} on")).unwrap();
        let files = |rig: &Rig| {
            let mut names: Vec<String> = fs::read_dir(rig.dir.join(""))
                .unwrap()
                .map(|f| f.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            (names, rig.hdr(), rig.state(), TIMERS.with_borrow(Clone::clone), rig.tip())
        };
        let before = files(&rig);
        let first = e.snapshot();
        for _ in 0..3 {
            assert_eq!(first, e.snapshot(), "asked again, the same answer");
        }
        assert_eq!(before, files(&rig), "no file, display, timer or tooltip changed");
        assert!(rig.lines().is_empty() && said().is_empty(), "nothing logged, nothing said");
        assert_eq!((1, 1), (e.owned.len(), e.running.len()));

        // Every display unplugged, and then no word from Windows about displays at all.
        for displays in [Some(""), None] {
            match displays {
                Some(text) => fs::write(rig.dir.join("displays.fake"), text).unwrap(),
                None => fs::remove_file(rig.dir.join("displays.fake")).unwrap(),
            }
            let shown = e.snapshot();
            assert!(shown.displays.is_empty() && !shown.live.hdr_supported && !shown.live.hdr_on);
            assert_eq!(
                (true, None),
                (shown.live.hdr_ours, shown.live.screen),
                "still to be put back, on a monitor without a name"
            );
            assert_eq!("", shown.games[0].display, "no main display to name");
        }
        e.on_timer(SCAN);
        e.posted(tray::DISPLAY_CHANGED, 0);
        assert!(
            rig.lines().last().unwrap().contains(" hdr=none -> "),
            "and the engine carries on without them"
        );
        e.exit();
        assert_eq!(
            r#"hdr-off display=\\.\DISPLAY1 why="nothing needs HDR on it any more" by=event try=0/3 -> refused, but the display is gone or its HDR is off already: nothing left to switch, let go of"#,
            rig.lines().last().unwrap().as_str()
        );
        assert_eq!(None, rig.state(), "a display that is gone is let go of");
    }

    const D1: &str = r"\\.\DISPLAY1";

    #[test]
    fn a_command_is_done_before_send_returns() {
        let rig = setup(&[CS2], &[LG]);
        run(&[(4120, "cs2.exe", 0.1, None), (4500, "hades2.exe", 20.0, None)]);
        let mut e = Engine::start(rig.app);
        rig.lines();

        // On the list: saved, and a game that runs is found at once.
        e.send(Command::SetGameHdr {
            exe: "hades2".to_string(),
            on: true,
        });
        let shown = e.snapshot();
        let hades = shown.games.iter().find(|g| g.exe == "hades2").expect("in the library");
        assert!(hades.hdr && hades.running && hades.label == "added by hand" && hades.name == "hades2.exe");
        let file = crate::testkit::text_of(&rig.dir.join("games.txt"));
        assert!(file.contains(&format!("{:<35} # added by hand\r\n", "hades2.exe")), "{file}");
        assert_eq!(
            vec!["scan-detected", "launch", "hdr-on", "tracked", "grace-skip"],
            names(&rig.lines())
        );

        // Never: saved under "never", and no longer followed.
        e.send(Command::SetGameHdr {
            exe: "cs2".to_string(),
            on: false,
        });
        let shown = e.snapshot();
        let cs2 = shown.games.iter().find(|g| g.exe == "cs2").unwrap();
        assert!(!cs2.hdr && !cs2.running && cs2.label == "Steam: Counter-Strike 2");
        assert_eq!(Some("hades2"), shown.live.game.as_deref());
        let file = crate::testkit::text_of(&rig.dir.join("games.txt"));
        assert!(file.contains("# Never switch HDR for these:\r\n-cs2.exe "), "{file}");
        assert_eq!(vec!["game-exit", "grace-skip"], names(&rig.lines()));
        e.send(Command::SetGameHdr {
            exe: "cs2".to_string(),
            on: true,
        });
        assert!(!e.list.excluded.contains(&"cs2".to_string()) && e.running.len() == 2, "and back");
        rig.lines();

        // A profile or stretch put back for a game that has none, and an update with none found: nothing to do.
        let before = e.snapshot();
        for command in [
            Command::InstallUpdate,
            Command::SetArea {
                exe: "cs2".to_string(),
                mode: None,
            },
            Command::SetStretch {
                exe: "cs2".to_string(),
                mode: None,
            },
        ] {
            e.send(command);
        }
        assert_eq!(before, e.snapshot());
        assert!(rig.lines().is_empty());
    }

    #[test]
    fn the_flyouts_functions_reach_the_ui_threads_engine() {
        let host = host();
        assert_eq!(Snapshot::default(), (host.snapshot)(), "no engine yet: an empty answer, no panic");
        (host.send)(Command::SetPaused(true));

        let rig = setup(&[CS2], &[LG]);
        run(&[
            (4120, "cs2.exe", 0.1, Some(D1)),
            (9, "Discord.exe", 5.0, Some(D1)),
            (10, "svchost.exe", 5.0, None),
        ]);
        start(rig.app);
        assert_eq!(Some("cs2"), (host.snapshot)().live.game.as_deref());
        (host.send)(Command::SetPaused(true));
        assert!((host.snapshot)().live.paused, "done when send returns");
        assert_eq!(vec!["cs2", "discord"], (host.programs)(), "the programs with a window, by name");
        assert_eq!(None, with(|_| with(|_| ())).unwrap(), "work inside work is turned away, not run");

        // The end-to-end tests' way in.
        test_command(rig.app, 1, 0);
        test_command(rig.app, 2, 10);
        let text = crate::testkit::text_of(&rig.dir.join("snapshot.txt"));
        assert!(text.contains("paused: false,") && text.contains("delay_secs: 10,"), "{text}");
        assert!(text.contains("programs: [\"cs2\", \"discord\"]"), "{text}");
        test_command(rig.app, 3, 0);
        let text = crate::testkit::text_of(&rig.dir.join("snapshot.txt"));
        assert!(text.contains("scanning: true,"), "{text}");
        test_command(rig.app, 5, 45);
        let text = crate::testkit::text_of(&rig.dir.join("brightness.txt"));
        assert!(
            text.ends_with("\r\ncs2.exe                             45    # Steam: Counter-Strike 2\r\n"),
            "{text}"
        );
        test_command(rig.app, 5, -1);
        assert!(!crate::testkit::text_of(&rig.dir.join("brightness.txt")).contains("cs2.exe"));
        with(Engine::exit);
        assert_eq!(vec![false], rig.hdr());
    }

    #[test]
    fn an_idle_app_does_nothing_between_looks() {
        let rig = setup(&[CS2], &[LG]);
        run(&[(1, "explorer.exe", 900.0, None), (2, "svchost.exe", 900.0, None)]);
        let mut e = Engine::start(rig.app);
        rig.lines();
        let shown = SHOWN.with_borrow(Clone::clone);
        e.sync_due = false;
        for _ in 0..40 {
            e.on_timer(SCAN);
        }
        assert!(rig.lines().is_empty(), "ten seconds of looks: not a line in display.log");
        assert_eq!(
            vec![(SCAN, 250), (LATER, 30_000), (TRIM, 5_000)],
            TIMERS.with_borrow(|timers| timers.clone().into_iter().collect::<Vec<_>>()),
            "the looks' timer, the game scan's half a minute after the start, and the trim's"
        );
        assert_eq!(shown, SHOWN.with_borrow(Clone::clone));
        assert!(!rig.dir.join("error.log").exists() && !rig.dir.join("hdr.state").exists());
        assert!(!e.sync_due, "and the flyout isn't told of anything");
    }

    // ---- the game scan ----

    /// Steam with these games installed, each in a folder of its name with its exe: what the game scan finds.
    fn steam_games(rig: &Rig, games: &[(u32, &str, &str)]) {
        let apps = rig.dir.join("Steam").join("steamapps");
        for (id, name, exe) in games {
            let folder = apps.join("common").join(name);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(exe), [0u8; 64]).unwrap();
            let text = format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"installdir\"\t\t\"{name}\"\n}}\n");
            fs::write(apps.join(format!("appmanifest_{id}.acf")), text).unwrap();
        }
        let steam = rig.dir.join("Steam").display().to_string();
        crate::data::registry::write_text(rig.app.data.steam_key, "SteamPath", &steam);
    }

    /// games.txt as the app writes it: its explanation, then these lines.
    fn games_file(lines: &[&str]) -> String {
        let mut text = String::from("\u{feff}");
        for line in crate::games::Games::default()
            .lines()
            .iter()
            .map(String::as_str)
            .chain(lines.iter().copied())
        {
            text = text + line + "\r\n";
        }
        text
    }

    fn scanning(e: &Engine) -> bool {
        e.snapshot().scanning
    }

    // The C# app: no games.txt yet is a first run, which scans at once (LoadGames, then ScanInBackground(true)).
    #[test]
    fn a_first_run_scans_at_once_and_lists_what_it_finds() {
        let rig = setup(&[], &[LG]);
        fs::remove_file(rig.dir.join("games.txt")).unwrap();
        steam_games(&rig, &[(730, "Counter-Strike 2", "cs2.exe"), (1145350, "Hades II", "Hades2.exe")]);
        run(&[]);
        let mut e = Engine::start(rig.app);
        assert!(scanning(&e), "the scan runs from the start");
        assert_eq!(None, timer(LATER), "and isn't run again half a minute later");
        assert_eq!(
            games_file(&[]),
            crate::testkit::text_of(&rig.dir.join("games.txt")),
            "the list, empty so far"
        );
        e.sync_due = false;
        rig.lines();

        e.posted(tray::SCANNED, 0);
        assert!(!scanning(&e) && e.scanning.is_none(), "done, and its thread with it");
        let cs2 = format!("{:<35} # Steam: Counter-Strike 2", "cs2.exe");
        let hades = format!("{:<35} # Steam: Hades II", "hades2.exe");
        assert_eq!(
            games_file(&[&cs2, &hades]),
            crate::testkit::text_of(&rig.dir.join("games.txt")),
            "by note"
        );
        let said = said();
        assert!(
            said.len() == 1
                && said[0].starts_with("Found 2 new games: ")
                && said[0].contains("Steam: Counter-Strike 2")
                && said[0].contains("Steam: Hades II"),
            "{said:?}"
        );
        assert!(e.sync_due, "the flyout is told");
        assert!(rig.lines().is_empty(), "no game runs: display.log has nothing to say");
        assert!(!rig.dir.join("error.log").exists());
    }

    // The C# MergeFound: a game found that is on neither list is added under its launcher's note; one on the list
    // "added by hand" (or with no note) is given that note; a game on the never list stays there; anything else the
    // user wrote stays as written. Only a change saves, and the C# SaveList writes the whole file again (its
    // explanation, the games by note, the never list), so a comment of the user's is not kept by a save.
    #[test]
    fn a_later_start_scans_after_half_a_minute_and_keeps_what_the_user_chose() {
        let rig = setup(
            &[
                "hades2.exe # added by hand",
                "-cs2.exe",
                "# my own comment",
                "portal2.exe # My own name",
            ],
            &[LG],
        );
        let installed = [
            (730, "Counter-Strike 2", "cs2.exe"),
            (1145350, "Hades II", "Hades2.exe"),
            (620, "Portal 2", "portal2.exe"),
            (588650, "Dead Cells", "deadcells.exe"),
        ];
        steam_games(&rig, &installed);
        run(&[(4120, "deadcells.exe", 0.1, None)]);
        let mut e = Engine::start(rig.app);
        rig.lines();
        assert!(!scanning(&e), "not at the start");
        assert_eq!(Some(30_000), timer(LATER), "but half a minute later");

        e.on_timer(LATER);
        assert_eq!(None, timer(LATER), "once");
        assert!(scanning(&e));
        e.posted(tray::SCANNED, 0);
        let lines = [
            format!("{:<35} # My own name", "portal2.exe"),
            format!("{:<35} # Steam: Dead Cells", "deadcells.exe"),
            format!("{:<35} # Steam: Hades II", "hades2.exe"),
            String::new(),
            "# Never switch HDR for these:".to_string(),
            "-cs2.exe".to_string(),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let file = rig.dir.join("games.txt");
        assert_eq!(games_file(&lines), crate::testkit::text_of(&file));
        assert_eq!(
            vec!["Found 1 new game: Steam: Dead Cells"],
            said(),
            "said, though the scan was a quiet one"
        );
        assert_eq!(vec![true], rig.hdr(), "a game found running gets its HDR at once");
        assert_eq!(
            vec![
                "scan-detected pid=4120 exe=deadcells ageMs=100 ageFrom=start-time scanEveryMs=250 hdrListed=yes profiled=no exitWatched=yes running=1 steamPending=no graceRunning=no",
                "launch game=deadcells from=process steamStartedIt=no othersRunning=0 -> a new start: its notices are shown again if they come up",
                r"hdr-on game=deadcells display=\\.\DISPLAY1 inOurMode=no -> on",
                r"tracked pid=4120 exe=deadcells hdrSwitched=yes modeSwitched=no ours=- hdr=\\.\DISPLAY1:on:ours",
                "grace-skip ours=- hdrOwned=1 hdrRunning=yes profiledRunning=no -> still needed by a running game",
            ],
            rig.lines(),
            "as the C# app's Rescan writes it; the scan itself writes nothing"
        );

        // Nothing new: the file isn't written (the comment added since stays) and a quiet scan says nothing.
        let text = crate::testkit::text_of(&file) + "# added since\r\n";
        fs::write(&file, &text).unwrap();
        e.scan_in_background(false);
        e.posted(tray::SCANNED, 0);
        assert_eq!(text, crate::testkit::text_of(&file));
        assert!(said().is_empty());
    }

    #[test]
    fn scan_for_games_runs_one_scan_at_a_time_and_says_when_nothing_is_new() {
        let rig = setup(&[CS2], &[LG]);
        steam_games(&rig, &[(730, "Counter-Strike 2", "cs2.exe")]);
        run(&[]);
        let mut e = Engine::start(rig.app);
        e.send(Command::ScanForGames);
        let first = e.scanning.as_ref().map(|(thread, _)| thread.thread().id());
        e.send(Command::ScanForGames);
        assert!(first.is_some(), "a scan runs");
        assert_eq!(
            first,
            e.scanning.as_ref().map(|(thread, _)| thread.thread().id()),
            "and a second waits for none"
        );
        assert!(scanning(&e), "the flyout shows it");
        e.posted(tray::SCANNED, 0);
        assert_eq!(vec!["No new games found."], said());
        assert!(!scanning(&e));
        e.posted(tray::SCANNED, 0);
        assert!(said().is_empty(), "a word from a scan that is over does nothing");
        assert_eq!(
            CS2,
            crate::testkit::text_of(&rig.dir.join("games.txt")),
            "nothing changed, nothing saved"
        );
    }

    #[test]
    fn a_game_is_noticed_while_the_scan_runs() {
        let rig = setup(&[CS2], &[LG]);
        run(&[]);
        let mut e = Engine::start(rig.app);
        rig.lines();
        e.send(Command::ScanForGames);
        run(&[(4120, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        assert!(scanning(&e), "the scan isn't done");
        assert_eq!(
            Some("cs2"),
            e.snapshot().live.game.as_deref(),
            "but the game is seen at the next look"
        );
        assert_eq!(vec![true], rig.hdr());
        e.posted(tray::SCANNED, 0);
    }

    #[test]
    fn exit_while_the_scan_runs_leaves_the_list_as_it_was() {
        let rig = setup(&[CS2], &[LG]);
        steam_games(&rig, &[(1145350, "Hades II", "Hades2.exe")]);
        run(&[]);
        let mut e = Engine::start(rig.app);
        let file = rig.dir.join("games.txt");
        let before = crate::testkit::text_of(&file);
        e.send(Command::ScanForGames);
        e.exit();
        assert!(
            TIMERS.with_borrow(|timers| timers.is_empty()),
            "no timer is left, the later scan's neither"
        );
        // Windows ends the scan's thread with the process; here it ends on its own, and nothing hears of it.
        let (thread, _) = e.scanning.take().unwrap();
        assert_eq!(1, thread.join().unwrap().len(), "it found Hades II");
        assert_eq!(
            before,
            crate::testkit::text_of(&file),
            "only the UI thread writes the list, and it has stopped"
        );
        assert!(said().is_empty());
    }

    // ---- Steam's Play ----

    const BEAST: &str = "dyinglightgame_thebeast_x64_rwdi.exe # Steam: Dying Light: The Beast";
    const RUNS_CS2: &str =
        "steam-running appId=730 label=\"Steam: Counter-Strike 2\" exe=cs2 hdrListed=yes profiled=no -> switching before the game starts";
    const NEW_START: &str = "a new start: its notices are shown again if they come up";
    const SAME_START: &str = "not a new start: notices already shown stay quiet";
    const ON_1: &str = r"hdr-on game=cs2 display=\\.\DISPLAY1 inOurMode=no -> on";
    const ALREADY_ON: &str = r"hdr-on game=cs2 display=\\.\DISPLAY1 -> skipped (HDR already on: not ours to switch back)";
    const SETTLE_BACK: &str = "settle hdrBack=yes modeBack=no ours=- running=0 hdrRunning=no profiledRunning=no strayScaling=-1";
    const STEAM_HOLDS: &str = "Steam is starting a game";

    /// Steam, as far as the app looks at it: a folder with three installed apps, and the registry value that says
    /// where it is. The registry is this check's own (data.rs).
    fn install_steam(rig: &Rig) {
        let apps = rig.dir.join("Steam").join("steamapps");
        fs::create_dir_all(&apps).unwrap();
        for (id, name) in [
            (730, "Counter-Strike 2"),
            (3008130, "Dying Light: The Beast"),
            (10, "Not On The List"),
        ] {
            let text = format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n}}\n");
            fs::write(apps.join(format!("appmanifest_{id}.acf")), text).unwrap();
        }
        let steam = rig.dir.join("Steam").display().to_string();
        crate::data::registry::write_text(rig.app.data.steam_key, "SteamPath", &steam);
    }

    /// An engine with the list given, Steam installed and no game running.
    fn with_steam(games: &[&str]) -> (Rig, Engine) {
        let rig = setup(games, &[LG]);
        install_steam(&rig);
        run(&[]);
        let engine = Engine::start(rig.app);
        rig.lines();
        (rig, engine)
    }

    /// Play was pressed in Steam: what the watcher's thread posts.
    fn play(e: &mut Engine, app_id: isize) {
        e.posted(tray::STEAM_STARTED, app_id);
    }

    #[test]
    fn steams_play_switches_hdr_on_before_the_game_starts() {
        let (rig, mut e) = with_steam(&[CS2, BEAST]);
        play(&mut e, 730);
        assert_eq!(
            vec![
                RUNS_CS2.to_string(),
                format!("launch game=cs2 from=steam steamStartedIt=no othersRunning=0 -> {NEW_START}"),
                ON_1.to_string(),
                "steam-prelaunch exe=cs2 hdrSwitched=yes modeSwitched=no ours=- -> waiting up to 60 s for the game's process".to_string(),
            ],
            rig.lines(),
            "the C# app's lines for Play, key for key"
        );
        assert_eq!(
            (vec![true], Some("\\\\?\\DISPLAY#LG#1\r\n".to_string())),
            (rig.hdr(), rig.state()),
            "HDR is on with no process of the game anywhere, and written down as this app's"
        );
        assert_eq!(
            (Some(60_000), None, Some(250)),
            (timer(STEAM), timer(GRACE), timer(SCAN)),
            "a minute for the game to appear; nothing counts down to SDR meanwhile"
        );
        assert_eq!(
            (true, "HDR is on".to_string()),
            rig.tip(),
            "no game runs yet: the tooltip names none, as in the C# app"
        );
        assert_eq!(
            Live {
                hdr_supported: true,
                hdr_on: true,
                hdr_ours: true,
                screen: Some("LG 27GR95QE".to_string()),
                steam_starting: true,
                ..Default::default()
            },
            live(&e),
            "and Live has no game either, only that Steam is starting one (an update waits)"
        );
        for _ in 0..8 {
            e.last_chores = -1;
            e.on_timer(SCAN);
        }
        assert!(rig.lines().is_empty(), "waiting for the game writes nothing");
        assert_eq!(vec![true], rig.hdr());

        // The game's process appears, five seconds old by the time it is seen: not late, Play had switched already.
        run(&[(4120, "cs2.exe", 5.0, None)]);
        e.on_timer(SCAN);
        assert_eq!(
            vec![
                "scan-detected pid=4120 exe=cs2 ageMs=5000 ageFrom=start-time scanEveryMs=250 hdrListed=yes profiled=no exitWatched=yes running=1 steamPending=yes graceRunning=no".to_string(),
                "steam-window steamGame=cs2 found=cs2 -> ended (the game Steam was starting is running)".to_string(),
                format!("launch game=cs2 from=process steamStartedIt=yes othersRunning=0 -> {SAME_START}"),
                ALREADY_ON.to_string(),
                r"tracked pid=4120 exe=cs2 hdrSwitched=no modeSwitched=no ours=- hdr=\\.\DISPLAY1:on:ours".to_string(),
                "grace-skip ours=- hdrOwned=1 hdrRunning=yes profiledRunning=no -> still needed by a running game".to_string(),
                format!("scan-rate everyMs=1000 was=250 gamesOnLists=2 running=1 paused=no -> {SLOW}"),
            ],
            rig.lines(),
            "tracked as Steam's start: nothing switches twice, nothing is said"
        );
        assert_eq!((None, None), (timer(STEAM), timer(GRACE)), "the minute is called off");
        assert!(said().is_empty(), "no 'restart the game': HDR was on before the game started");
        assert_eq!((true, "HDR on – Counter-Strike 2".to_string()), rig.tip());
        assert_eq!(Some("cs2"), live(&e).game.as_deref());
        e.on_timer(STEAM); // a tick that was already on its way
        assert!(
            rig.lines().is_empty() && rig.hdr() == vec![true],
            "a late tick of the minute does nothing"
        );

        // From here on it is a game like any other.
        run(&[]);
        e.posted(tray::EXITED, 4120);
        assert_eq!(vec!["game-exit", "grace-start"], names(&rig.lines()));
        e.on_timer(GRACE);
        assert_eq!((vec![false], None), (rig.hdr(), rig.state()));
        rig.lines();

        // Started again without Steam's Play: a start of its own, and late if it is found late.
        run(&[(4200, "cs2.exe", 5.0, None)]);
        e.on_timer(SCAN);
        let lines = rig.lines();
        assert_eq!(
            format!("launch game=cs2 from=process steamStartedIt=no othersRunning=0 -> {NEW_START}"),
            lines[1],
            "Steam's start was used up by the process it started"
        );
        assert!(names(&lines).contains(&"late"), "{lines:?}");
    }

    #[test]
    fn no_game_after_steams_play_settles_after_a_minute() {
        let (rig, mut e) = with_steam(&[CS2]);
        play(&mut e, 730);
        assert_eq!((vec![true], Some(STEAM_WAIT_MS)), (rig.hdr(), timer(STEAM)));
        assert_eq!(60_000, STEAM_WAIT_MS, "a minute, as the C# app's steamTimeout");
        rig.lines();

        // Play again meanwhile (Steam marks it again): the minute starts again, nothing switches twice.
        play(&mut e, 730);
        assert_eq!(
            vec![
                RUNS_CS2.to_string(),
                format!("launch game=cs2 from=steam steamStartedIt=no othersRunning=0 -> {NEW_START}"),
                ALREADY_ON.to_string(),
                "steam-prelaunch exe=cs2 hdrSwitched=no modeSwitched=no ours=- -> waiting up to 60 s for the game's process".to_string(),
            ],
            rig.lines()
        );
        assert_eq!(
            (1, Some(60_000)),
            (e.owned.len(), timer(STEAM)),
            "still this app's HDR, to be put back"
        );

        e.on_timer(STEAM);
        assert_eq!(
            vec![
                "steam-timeout steamGame=cs2 running=0 -> the game Steam was starting didn't appear within 60 s of Play: settling",
                SETTLE_BACK,
                NO_MODE,
                OFF_1,
            ],
            rig.lines(),
            "no game came: settled at once, as the C# app does (the minute was the wait)"
        );
        assert_eq!((vec![false], None), (rig.hdr(), rig.state()), "SDR again");
        assert_eq!(
            (None, None, Some(250)),
            (timer(STEAM), timer(GRACE), timer(SCAN)),
            "only the scan ticks"
        );
        assert_eq!((false, "Waiting for a game".to_string()), rig.tip());
        assert!(rig.app.owned.lock().unwrap().is_empty());
        e.on_timer(STEAM);
        assert!(rig.lines().is_empty(), "the minute ends once");

        // The game turns up after all, inside the 90 s a process still counts as Steam's start: HDR for it now.
        run(&[(4120, "cs2.exe", 1.0, None)]);
        e.on_timer(SCAN);
        let lines = rig.lines();
        assert_eq!(
            vec!["scan-detected", "launch", "hdr-on", "tracked", "grace-skip", "scan-rate"],
            names(&lines),
            "no steam-window line: the minute was over"
        );
        assert!(lines[0].ends_with("running=1 steamPending=no graceRunning=no"), "{}", lines[0]);
        assert_eq!(
            format!("launch game=cs2 from=process steamStartedIt=yes othersRunning=0 -> {SAME_START}"),
            lines[1]
        );
        assert_eq!((ON_1, vec![true]), (lines[2].as_str(), rig.hdr()));
    }

    #[test]
    fn steams_start_is_forgotten_after_ninety_seconds() {
        let (rig, mut e) = with_steam(&[CS2]);
        play(&mut e, 730);
        e.on_timer(STEAM);
        e.prelaunched = e.prelaunched.take().map(|(game, at)| (game, at - STEAM_START_MS));
        rig.lines();
        run(&[(4120, "cs2.exe", 1.0, None)]);
        e.on_timer(SCAN);
        assert_eq!(
            format!("launch game=cs2 from=process steamStartedIt=no othersRunning=0 -> {NEW_START}"),
            rig.lines()[1],
            "a process this long after Play is a start of its own"
        );
    }

    #[test]
    fn another_game_leaves_steams_wait_running() {
        let (rig, mut e) = with_steam(&[CS2, "eldenring.exe"]);
        play(&mut e, 730);
        rig.lines();

        run(&[(7, "eldenring.exe", 0.1, None)]);
        e.on_timer(SCAN);
        let lines = rig.lines();
        assert_eq!(
            vec![
                "scan-detected",
                "steam-window",
                "launch",
                "hdr-on",
                "tracked",
                "grace-skip",
                "scan-rate"
            ],
            names(&lines)
        );
        assert!(lines[0].ends_with("running=1 steamPending=yes graceRunning=no"), "{}", lines[0]);
        assert_eq!(
            "steam-window steamGame=cs2 found=eldenring -> kept (another game than the one Steam is starting: still waiting for that one, up to 60 s after Play)",
            lines[1]
        );
        assert_eq!(
            format!("launch game=eldenring from=process steamStartedIt=no othersRunning=0 -> {NEW_START}"),
            lines[2],
            "its own start, not Steam's"
        );
        assert_eq!(
            format!("grace-skip ours=- hdrOwned=1 hdrRunning=yes profiledRunning=no -> {STEAM_HOLDS}"),
            lines[5]
        );
        assert_eq!(Some(60_000), timer(STEAM), "the minute for Steam's game runs on");

        // It closes again: HDR stays for the game Steam is starting, with no countdown.
        run(&[]);
        e.posted(tray::EXITED, 7);
        assert_eq!(
            vec![
                "game-exit pid=7 exe=eldenring running=0 hdrRunning=no profiledRunning=no ours=-".to_string(),
                format!("grace-skip ours=- hdrOwned=1 hdrRunning=no profiledRunning=no -> {STEAM_HOLDS}"),
            ],
            rig.lines()
        );
        assert_eq!((None, vec![true]), (timer(GRACE), rig.hdr()));

        // Steam's game never shows up: what was switched for it goes back.
        e.on_timer(STEAM);
        assert_eq!(vec!["steam-timeout", "settle", "revert", "hdr-off"], names(&rig.lines()));
        assert_eq!(vec![false], rig.hdr());

        // The minute ends while the other game still runs: HDR stays for that one.
        play(&mut e, 730);
        run(&[(8, "eldenring.exe", 0.1, None)]);
        e.on_timer(SCAN);
        rig.lines();
        e.on_timer(STEAM);
        assert_eq!(
            vec![
                "steam-timeout steamGame=cs2 running=1 -> the game Steam was starting didn't appear within 60 s of Play: settling",
                "settle hdrBack=no modeBack=no ours=- running=1 hdrRunning=yes profiledRunning=no strayScaling=-1",
                NO_MODE,
            ],
            rig.lines()
        );
        assert_eq!(vec![true], rig.hdr());
    }

    #[test]
    fn another_exe_of_steams_game_ends_the_wait() {
        let (rig, mut e) = with_steam(&[CS2, "cs2-launcher.exe # Steam: Counter-Strike 2"]);
        play(&mut e, 730);
        assert_eq!(RUNS_CS2, rig.lines()[0], "of two games with the label, the first on the list");
        run(&[(9, "cs2-launcher.exe", 0.1, None)]);
        e.on_timer(SCAN);
        assert_eq!(
            "steam-window steamGame=cs2 found=cs2-launcher -> ended (the game Steam was starting is running)",
            rig.lines()[1]
        );
        assert_eq!(None, timer(STEAM));
    }

    #[test]
    fn an_app_that_is_no_game_on_the_list_switches_nothing() {
        let (rig, mut e) = with_steam(&[
            CS2,
            "-dyinglightgame_thebeast_x64_rwdi.exe # Steam: Dying Light: The Beast",
            "lower.exe # steam: not on the list",
        ]);
        for app_id in [4, 10, 3008130, -1, 0] {
            play(&mut e, app_id);
        }
        const NOT_LISTED: &str = "no match (no game on the lists has this label: it is caught by the process scan, if it is listed)";
        const NOT_INSTALLED: &str = "no match (Steam has no installed app with this id)";
        assert_eq!(
            vec![
                format!("steam-running appId=4 -> {NOT_INSTALLED}"),
                format!("steam-running appId=10 label=\"Steam: Not On The List\" -> {NOT_LISTED}"),
                format!("steam-running appId=3008130 label=\"Steam: Dying Light: The Beast\" -> {NOT_LISTED}"),
                format!("steam-running appId=-1 -> {NOT_INSTALLED}"),
                format!("steam-running appId=0 -> {NOT_INSTALLED}"),
            ],
            rig.lines(),
            "not installed; not on the list (labels are compared as they are); on the never list"
        );
        assert_eq!(
            (vec![false], None, None),
            (rig.hdr(), timer(STEAM), rig.state()),
            "nothing switches"
        );
        assert!(e.steam.is_none() && e.prelaunched.is_none() && said().is_empty());

        // Steam's folder is gone, or Steam was never installed: every id is unknown, and nothing fails.
        fs::remove_dir_all(rig.dir.join("Steam")).unwrap();
        play(&mut e, 730);
        crate::data::registry::write_text(rig.app.data.steam_key, "SteamPath", "");
        play(&mut e, 730);
        assert_eq!(vec![format!("steam-running appId=730 -> {NOT_INSTALLED}"); 2], rig.lines());
        assert!(!rig.dir.join("error.log").exists());
    }

    #[test]
    fn steams_play_inside_the_wait_before_sdr_keeps_hdr_on() {
        let (rig, mut e) = with_steam(&[CS2, "eldenring.exe"]);
        run(&[(7, "eldenring.exe", 0.1, None)]);
        e.on_timer(SCAN);
        run(&[]);
        e.posted(tray::EXITED, 7);
        assert_eq!(Some(3000), timer(GRACE), "counting down to SDR");
        rig.lines();

        play(&mut e, 730);
        assert_eq!(vec!["steam-running", "launch", "hdr-on", "steam-prelaunch"], names(&rig.lines()));
        assert_eq!(
            (None, Some(60_000), vec![true]),
            (timer(GRACE), timer(STEAM), rig.hdr()),
            "the countdown is off: HDR stays on for the game Steam is starting"
        );
        assert_eq!(None, live(&e).grace_left_ms);
        e.on_timer(STEAM);
        assert_eq!(
            vec![false],
            rig.hdr(),
            "and goes back if it never comes: it was this app's from the game before"
        );
    }

    #[test]
    fn paused_steams_play_switches_nothing() {
        let (rig, mut e) = with_steam(&[CS2]);
        e.set_paused(true);
        rig.lines();
        play(&mut e, 730);
        assert_eq!(
            vec![
                RUNS_CS2.to_string(),
                format!("launch game=cs2 from=steam steamStartedIt=no othersRunning=0 -> {NEW_START}"),
                "hdr-on game=cs2 -> skipped (paused)".to_string(),
                "steam-prelaunch exe=cs2 hdrSwitched=no modeSwitched=no ours=- -> waiting up to 60 s for the game's process".to_string(),
            ],
            rig.lines()
        );
        assert_eq!((vec![false], None), (rig.hdr(), rig.state()), "paused: Play switches nothing");
        assert_eq!(
            Some(60_000),
            timer(STEAM),
            "the wait for the game runs all the same, as in the C# app"
        );

        // Resumed while Steam is still starting the game: no game runs, so nothing switches until its process is there.
        e.set_paused(false);
        assert_eq!(
            vec!["resume ours=- hdrOwned=0 running=0 -> switching again for the games that run"],
            rig.lines()
        );
        assert_eq!((vec![false], Some(60_000)), (rig.hdr(), timer(STEAM)));
        run(&[(4120, "cs2.exe", 0.3, None)]);
        e.on_timer(SCAN);
        let lines = rig.lines();
        assert_eq!(
            "steam-window steamGame=cs2 found=cs2 -> ended (the game Steam was starting is running)",
            lines[1]
        );
        assert_eq!((ON_1, vec![true]), (lines[3].as_str(), rig.hdr()), "HDR comes with the process");
        said();

        // Paused while Steam is starting a game: HDR back at once, and the wait is over.
        run(&[]);
        e.posted(tray::EXITED, 4120);
        play(&mut e, 730);
        assert_eq!((None, Some(60_000), vec![true]), (timer(GRACE), timer(STEAM), rig.hdr()));
        rig.lines();
        e.set_paused(true);
        assert_eq!(
            vec![
                "pause ours=- hdrOwned=1 running=0 -> everything this app switched goes back now",
                NO_MODE,
                OFF_1
            ],
            rig.lines()
        );
        assert_eq!((None, vec![false]), (timer(STEAM), rig.hdr()));
        e.on_timer(STEAM);
        e.set_paused(false);
        assert_eq!(
            vec!["resume"],
            names(&rig.lines()),
            "no timeout line, and resuming switches nothing"
        );
        assert_eq!(vec![false], rig.hdr());
    }

    #[test]
    fn hdr_that_wont_go_off_is_left_alone_while_steam_starts_a_game() {
        let (rig, mut e) = with_steam(&[CS2]);
        run(&[(4120, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        fs::write(rig.dir.join("displays.fake"), format!("{LG} on refuse")).unwrap();
        run(&[]);
        e.posted(tray::EXITED, 4120);
        e.on_timer(GRACE);
        assert!(
            rig.lines().last().unwrap().contains("try=1/3 -> FAILED"),
            "Windows refused: the scan would try again"
        );

        play(&mut e, 730);
        rig.lines();
        for _ in 0..3 {
            e.last_chores = -1;
            e.on_timer(SCAN);
        }
        assert!(
            !rig.lines().iter().any(|line| line.starts_with("hdr-off")),
            "Steam is starting a game that wants HDR: the scan leaves it on"
        );
        e.on_timer(STEAM);
        assert_eq!(
            vec!["steam-timeout", "settle", "revert", "hdr-off"],
            names(&rig.lines()),
            "and it is tried again when that is over"
        );
    }

    #[test]
    fn exit_puts_back_hdr_that_steams_play_switched() {
        let (rig, mut e) = with_steam(&[CS2]);
        play(&mut e, 730);
        rig.lines();
        e.exit();
        assert_eq!(
            vec![
                "exit ours=- hdrOwned=1 running=0 -> putting back whatever is still switched",
                SETTLE_BACK,
                NO_MODE,
                OFF_1,
            ],
            rig.lines()
        );
        assert_eq!((vec![false], None), (rig.hdr(), rig.state()));
        assert!(
            TIMERS.with_borrow(|timers| timers.is_empty()),
            "no timer is left ticking, the minute included"
        );
    }

    #[test]
    fn a_dying_thread_puts_back_hdr_that_steams_play_switched() {
        let (rig, mut e) = with_steam(&[CS2]);
        play(&mut e, 730);
        rig.lines();
        let app = rig.app;
        std::thread::spawn(move || put_back(app)).join().unwrap(); // what last_chance does
        assert_eq!(vec![NO_MODE, OFF_1], rig.lines());
        assert_eq!(
            (vec![false], None),
            (rig.hdr(), rig.state()),
            "SDR again with no game ever having run"
        );
    }

    // ---- SDR while recording ----

    const OBS: (u32, &str, f64, Option<&str>) = (50, "obs64.exe", 60.0, None);
    const GAME: (u32, &str, f64, Option<&str>) = (4120, "cs2.exe", 0.1, None);
    const OBS_HOLDS: &str = "recorder exe=obs64 hdrOwned=0 hdrRunning=no -> running: HDR is held off";
    const OBS_TAKES: &str = "recorder exe=obs64 hdrOwned=1 hdrRunning=yes -> running: HDR this app switched goes off and is held off";
    const OBS_CLOSED: &str = "recorder exe=- hdrOwned=0 hdrRunning=yes -> closed: HDR may come back for a running game";
    const HELD: &str = "hdr-on game=cs2 -> skipped (held by recorder obs64)";
    const BACK_ON: &str = r"hdr-on game=- display=\\.\DISPLAY1 inOurMode=no -> on";
    const OFF_WHILE_OBS: &str = "HDR is off while OBS Studio runs.";

    /// An engine with "SDR while recording" on (as the registry holds it), these programs running and cs2 listed.
    fn recording(displays: &[&str], programs: &[(u32, &'static str, f64, Option<&'static str>)]) -> (Rig, Engine) {
        let rig = setup(&[CS2], displays);
        rig.app.data.write_int("SdrWhileRecording", 1);
        run(programs);
        let engine = Engine::start(rig.app);
        (rig, engine)
    }

    #[test]
    fn a_game_that_starts_while_a_recorder_runs_stays_in_sdr() {
        let (rig, mut e) = recording(&[LG], &[OBS]);
        assert_eq!(
            vec![
                OBS_HOLDS.to_string(),
                STARTUP_REVERT.to_string(),
                NO_MODE.to_string(),
                format!("scan-rate everyMs=250 was=1000 gamesOnLists=1 running=0 paused=no -> {FAST}"),
            ],
            rig.lines()[1..],
            "the first look sees the recorder"
        );
        assert_eq!((false, "SDR – OBS Studio running".to_string()), rig.tip());

        run(&[OBS, GAME]);
        e.on_timer(SCAN);
        assert_eq!(
            vec![
                "scan-detected pid=4120 exe=cs2 ageMs=100 ageFrom=start-time scanEveryMs=250 hdrListed=yes profiled=no exitWatched=yes running=1 steamPending=no graceRunning=no".to_string(),
                format!("launch game=cs2 from=process steamStartedIt=no othersRunning=0 -> {NEW_START}"),
                HELD.to_string(),
                r"tracked pid=4120 exe=cs2 hdrSwitched=no modeSwitched=no ours=- hdr=\\.\DISPLAY1:off".to_string(),
                format!("scan-rate everyMs=1000 was=250 gamesOnLists=1 running=1 paused=no -> {SLOW}"),
            ],
            rig.lines(),
            "the C# app's lines: HDR is not switched on, and nothing waits"
        );
        assert_eq!((vec![false], None, None), (rig.hdr(), rig.state(), timer(GRACE)));
        assert!(said().is_empty(), "nothing was switched off: nothing to say");
        assert_eq!((false, "SDR – OBS Studio running".to_string()), rig.tip());
        assert_eq!(
            Live {
                hdr_supported: true,
                game: Some("cs2".to_string()),
                recorder: Some("OBS Studio".to_string()),
                ..Default::default()
            },
            live(&e),
            "the harness's recording state (its competitive mode comes with the resolutions)"
        );
        for _ in 0..5 {
            e.last_chores = -1;
            e.on_timer(SCAN);
        }
        assert!(rig.lines().is_empty() && rig.hdr() == vec![false], "held: the looks switch nothing");
    }

    #[test]
    fn a_recorder_that_starts_puts_hdr_back_at_once() {
        let (rig, mut e) = recording(&[LG], &[GAME]);
        assert_eq!(vec![true], rig.hdr(), "no recorder yet: HDR for the game");
        rig.lines();

        run(&[GAME, OBS]);
        e.on_timer(SCAN);
        assert_eq!(
            vec![OBS_TAKES, OFF_1],
            rig.lines(),
            "within the one look that sees it, with no wait"
        );
        assert_eq!(vec![OFF_WHILE_OBS.to_string()], said());
        assert_eq!((vec![false], None, None), (rig.hdr(), rig.state(), timer(GRACE)));
        assert_eq!((false, "SDR – OBS Studio running".to_string()), rig.tip());
        assert!(
            rig.app.owned.lock().unwrap().is_empty(),
            "nothing left for a dying thread to put back"
        );
        assert_eq!(Some("OBS Studio"), live(&e).recorder.as_deref());

        // It keeps running: said once, and the game's window doesn't bring HDR back either.
        run(&[(4120, "cs2.exe", 5.0, Some(D1)), OBS]);
        for _ in 0..5 {
            e.last_chores = -1;
            e.on_timer(SCAN);
        }
        assert!(rig.lines().is_empty() && said().is_empty() && rig.hdr() == vec![false]);
    }

    #[test]
    fn a_recorder_that_closes_gives_a_running_game_its_hdr_back() {
        let (rig, mut e) = recording(&[LG], &[GAME, OBS]);
        rig.lines();
        run(&[GAME]);
        e.on_timer(SCAN);
        assert_eq!(vec![OBS_CLOSED, BACK_ON], rig.lines());
        assert_eq!((vec![true], true), (rig.hdr(), rig.state().is_some()), "on, and this app's again");
        assert!(said().is_empty(), "nothing is said when it comes back");
        assert_eq!((true, "HDR on – Counter-Strike 2".to_string()), rig.tip());
        assert_eq!(None, live(&e).recorder);

        // The game closed while the recorder ran: nothing switches when the recorder closes.
        run(&[OBS]);
        e.on_timer(SCAN);
        e.posted(tray::EXITED, 4120);
        e.on_timer(GRACE);
        rig.lines();
        said();
        assert_eq!(vec![false], rig.hdr());
        run(&[]);
        e.on_timer(SCAN);
        assert_eq!(
            vec![
                "recorder exe=- hdrOwned=0 hdrRunning=no -> closed: HDR may come back for a running game".to_string(),
                format!("scan-rate everyMs=250 was=1000 gamesOnLists=1 running=0 paused=no -> {FAST}"),
            ],
            rig.lines()
        );
        assert_eq!((vec![false], (false, "Waiting for a game".to_string())), (rig.hdr(), rig.tip()));
    }

    #[test]
    fn the_game_closing_under_a_hold_has_nothing_to_wait_for() {
        let (rig, mut e) = recording(&[LG], &[GAME, OBS]);
        rig.lines();
        run(&[OBS]);
        e.posted(tray::EXITED, 4120);
        assert_eq!(
            vec!["game-exit pid=4120 exe=cs2 running=0 hdrRunning=no profiledRunning=no ours=-"],
            rig.lines(),
            "nothing of this app's is on: no countdown"
        );
        assert_eq!(None, timer(GRACE));

        // A recorder that starts inside the countdown: HDR back at once; the countdown's end has nothing left.
        let (rig, mut e) = recording(&[LG], &[GAME]);
        run(&[]);
        e.posted(tray::EXITED, 4120);
        assert_eq!(Some(3000), timer(GRACE));
        rig.lines();
        run(&[OBS]);
        e.on_timer(SCAN);
        assert_eq!(
            vec![
                "recorder exe=obs64 hdrOwned=1 hdrRunning=no -> running: HDR this app switched goes off and is held off".to_string(),
                OFF_1.to_string(),
                format!("scan-rate everyMs=250 was=1000 gamesOnLists=1 running=0 paused=no -> {FAST}"),
            ],
            rig.lines()
        );
        assert_eq!(vec![OFF_WHILE_OBS.to_string()], said());
        e.on_timer(GRACE);
        assert_eq!(
            vec![
                "grace-fire afterSeconds=3",
                "settle hdrBack=no modeBack=no ours=- running=0 hdrRunning=no profiledRunning=no strayScaling=-1",
                NO_MODE,
            ],
            rig.lines()
        );
    }

    #[test]
    fn with_the_setting_off_a_recorder_changes_nothing() {
        let rig = setup(&[CS2], &[LG]);
        run(&[OBS, GAME]);
        let mut e = Engine::start(rig.app);
        assert!(
            !rig.lines().iter().any(|line| line.starts_with("recorder")),
            "off until it is turned on"
        );
        assert_eq!(vec![true], rig.hdr());
        e.on_timer(SCAN);
        assert!(rig.lines().is_empty());
        let shown = e.snapshot();
        assert_eq!((false, None), (shown.settings.sdr_while_recording, shown.live.recorder));
        assert_eq!(None, rig.app.data.read_int("SdrWhileRecording"), "never written until changed");

        // Turned on while the game and the recorder run: HDR goes back at once.
        e.send(Command::SetSdrWhileRecording(true));
        assert_eq!(vec![OBS_TAKES, OFF_1], rig.lines());
        assert_eq!(vec![OFF_WHILE_OBS.to_string()], said());
        assert_eq!((vec![false], Some(1)), (rig.hdr(), rig.app.data.read_int("SdrWhileRecording")));
        let shown = e.snapshot();
        assert_eq!(
            (true, Some("OBS Studio")),
            (shown.settings.sdr_while_recording, shown.live.recorder.as_deref())
        );

        // And off again: the game gets its HDR back at once.
        e.send(Command::SetSdrWhileRecording(false));
        assert_eq!(vec![OBS_CLOSED, BACK_ON], rig.lines());
        assert_eq!((vec![true], Some(0)), (rig.hdr(), rig.app.data.read_int("SdrWhileRecording")));
        assert_eq!(None, live(&e).recorder);
        e.on_timer(SCAN);
        assert!(rig.lines().is_empty() && said().is_empty());

        // Read back at the next start.
        e.send(Command::SetSdrWhileRecording(true));
        let again = Engine::start(rig.app);
        assert!(again.snapshot().settings.sdr_while_recording);
    }

    #[test]
    fn the_setting_alone_keeps_the_looks_going_with_an_empty_list() {
        let rig = setup(&[], &[LG]);
        rig.app.data.write_int("SdrWhileRecording", 1);
        run(&[OBS]);
        let mut e = Engine::start(rig.app);
        assert_eq!(
            vec!["start", "recorder", "startup-revert", "revert"],
            names(&rig.lines()),
            "no game on the list, and still the recorder is seen"
        );
        assert_eq!(Some(1000), timer(SCAN), "once a second, as with an empty list");
        assert_eq!(Some("OBS Studio"), live(&e).recorder.as_deref());
        run(&[]);
        e.on_timer(SCAN);
        assert_eq!(
            vec!["recorder exe=- hdrOwned=0 hdrRunning=no -> closed: HDR may come back for a running game"],
            rig.lines()
        );
    }

    #[test]
    fn an_idle_app_with_the_setting_on_does_nothing_between_looks() {
        let (rig, mut e) = recording(&[LG], &[(1, "explorer.exe", 900.0, None)]);
        rig.lines();
        e.sync_due = false;
        for _ in 0..40 {
            e.on_timer(SCAN);
        }
        assert!(rig.lines().is_empty() && !e.sync_due);
        assert_eq!(
            vec![(SCAN, 250), (LATER, 30_000), (TRIM, 5_000)],
            TIMERS.with_borrow(|timers| timers.clone().into_iter().collect::<Vec<_>>()),
            "no timer of its own: the recorder is seen by the looks for games"
        );
    }

    #[test]
    fn hdr_the_user_turned_on_is_left_alone_by_the_hold() {
        let (rig, mut e) = recording(&[&format!("{LG} on")], &[GAME]);
        rig.lines();
        run(&[GAME, OBS]);
        e.on_timer(SCAN);
        assert_eq!(
            vec!["recorder exe=obs64 hdrOwned=0 hdrRunning=yes -> running: HDR is held off"],
            rig.lines()
        );
        assert_eq!(vec![true], rig.hdr(), "not this app's to switch off");
        assert!(said().is_empty());
        assert_eq!(
            (true, "HDR on – Counter-Strike 2".to_string()),
            rig.tip(),
            "HDR is on: the C# tooltip says so"
        );
        assert_eq!(Some("OBS Studio"), live(&e).recorder.as_deref());
        run(&[GAME]);
        e.on_timer(SCAN);
        assert_eq!(
            vec![
                OBS_CLOSED,
                r"hdr-on game=- display=\\.\DISPLAY1 -> skipped (HDR already on: not ours to switch back)"
            ],
            rig.lines()
        );
        e.exit();
        assert_eq!(vec![true], rig.hdr());
    }

    #[test]
    fn recorders_txt_adds_recorders_and_an_edit_applies_when_it_is_saved() {
        let (rig, mut e) = recording(&[LG], &[GAME, (60, "Capture.EXE", 5.0, None), (61, "medal.exe", 5.0, None)]);
        let file = rig.dir.join("recorders.txt");
        let mut header = String::from("\u{feff}");
        for line in recording::header() {
            header = header + &line + "\r\n";
        }
        assert_eq!(
            header,
            crate::testkit::text_of(&file),
            "written at the start, as the C# app writes it"
        );
        assert_eq!(vec![true], rig.hdr(), "nothing on it is running");
        rig.lines();

        fs::write(&file, "# mine\r\n  C:\\Tools\\capture.exe   # My Capture\r\n").unwrap();
        e.posted(tray::FILES_CHANGED, 0);
        e.on_timer(SCAN);
        assert_eq!(vec![true], rig.hdr(), "not before the saving has stopped");
        assert_eq!(Some(300), timer(RELOAD));
        e.on_timer(RELOAD);
        assert_eq!(
            vec![
                "recorder exe=capture hdrOwned=1 hdrRunning=yes -> running: HDR this app switched goes off and is held off",
                OFF_1
            ],
            rig.lines()
        );
        assert_eq!(vec!["HDR is off while My Capture runs.".to_string()], said());
        assert_eq!((false, "SDR – My Capture running".to_string()), rig.tip());
        assert_eq!(Some("My Capture"), live(&e).recorder.as_deref());

        // Another without a name: shown by its exe, once the first is taken off the list.
        fs::write(&file, "medal.exe\r\n").unwrap();
        e.posted(tray::FILES_CHANGED, 0);
        e.on_timer(RELOAD);
        assert_eq!(
            vec![
                "recorder exe=- hdrOwned=0 hdrRunning=yes -> closed: HDR may come back for a running game",
                BACK_ON,
                "recorder exe=medal hdrOwned=1 hdrRunning=yes -> running: HDR this app switched goes off and is held off",
                OFF_1,
            ],
            rig.lines(),
            "taken off the list while it runs: as if it closed; then the next look finds the other"
        );
        assert_eq!(vec!["HDR is off while medal.exe runs.".to_string()], said());
        assert_eq!(Some("medal.exe"), live(&e).recorder.as_deref());

        // Empty: the built-in ones only.
        fs::write(&file, "").unwrap();
        e.posted(tray::FILES_CHANGED, 0);
        e.on_timer(RELOAD);
        assert_eq!(vec![OBS_CLOSED, BACK_ON], rig.lines());

        // Deleted: written again at the next reading, with nothing on it.
        fs::remove_file(&file).unwrap();
        e.posted(tray::FILES_CHANGED, 0);
        e.on_timer(RELOAD);
        assert_eq!(header, crate::testkit::text_of(&file));
        assert!(rig.lines().is_empty());
    }

    #[test]
    fn a_recorders_txt_that_cant_be_read_leaves_the_built_in_ones() {
        let rig = setup(&[CS2], &[LG]);
        rig.app.data.write_int("SdrWhileRecording", 1);
        fs::create_dir(rig.dir.join("recorders.txt")).unwrap();
        run(&[GAME, OBS]);
        let e = Engine::start(rig.app);
        assert_eq!(vec![false], rig.hdr(), "OBS holds HDR off all the same");
        assert_eq!(Some("OBS Studio"), live(&e).recorder.as_deref());
        assert!(rig.dir.join("recorders.txt").is_dir(), "left as it is");
    }

    #[test]
    fn of_two_recorders_the_hold_names_the_one_still_running() {
        let (rig, mut e) = recording(&[LG], &[GAME, OBS, (51, "bdcam.exe", 5.0, None)]);
        assert_eq!(Some("OBS Studio"), live(&e).recorder.as_deref(), "the first in the process list");
        rig.lines();
        run(&[GAME, (51, "bdcam.exe", 5.0, None)]);
        e.on_timer(SCAN);
        assert_eq!(
            vec!["recorder exe=bdcam hdrOwned=0 hdrRunning=yes -> running: HDR is held off"],
            rig.lines(),
            "still held, now by Bandicam"
        );
        assert_eq!((vec![false], (false, "SDR – Bandicam running".to_string())), (rig.hdr(), rig.tip()));
    }

    #[test]
    fn paused_under_a_hold_neither_recorder_nor_resume_switches() {
        let (rig, mut e) = recording(&[LG], &[GAME, OBS]);
        rig.lines();
        e.set_paused(true);
        assert_eq!(
            vec![
                "pause ours=- hdrOwned=0 running=1 -> everything this app switched goes back now",
                NO_MODE
            ],
            rig.lines()
        );
        said();
        assert_eq!(
            (false, "Paused – Ctrl+Alt+H resumes".to_string()),
            rig.tip(),
            "paused says so first"
        );
        e.set_paused(false);
        assert_eq!(
            vec![
                "resume ours=- hdrOwned=0 running=1 -> switching again for the games that run",
                "hdr-on game=- -> skipped (held by recorder obs64)",
            ],
            rig.lines(),
            "resumed while the recorder runs: still held"
        );
        assert_eq!(vec![false], rig.hdr());

        // The recorder closes while paused: still nothing until resumed.
        e.set_paused(true);
        rig.lines();
        run(&[GAME]);
        e.on_timer(SCAN);
        assert_eq!(vec![OBS_CLOSED, "hdr-on game=- -> skipped (paused)"], rig.lines());
        e.set_paused(false);
        assert_eq!(vec!["resume", "hdr-on"], names(&rig.lines()));
        assert_eq!(vec![true], rig.hdr());

        // A recorder that starts while paused finds nothing of this app's on.
        e.set_paused(true);
        said();
        rig.lines();
        run(&[GAME, OBS]);
        e.on_timer(SCAN);
        assert_eq!(
            vec!["recorder exe=obs64 hdrOwned=0 hdrRunning=yes -> running: HDR is held off"],
            rig.lines()
        );
        assert!(said().is_empty());
    }

    #[test]
    fn steams_play_under_a_hold_switches_nothing() {
        let (rig, mut e) = with_steam(&[CS2]);
        e.send(Command::SetSdrWhileRecording(true));
        run(&[OBS]);
        e.on_timer(SCAN);
        rig.lines();
        play(&mut e, 730);
        assert_eq!(
            vec![
                RUNS_CS2.to_string(),
                format!("launch game=cs2 from=steam steamStartedIt=no othersRunning=0 -> {NEW_START}"),
                HELD.to_string(),
                "steam-prelaunch exe=cs2 hdrSwitched=no modeSwitched=no ours=- -> waiting up to 60 s for the game's process".to_string(),
            ],
            rig.lines()
        );
        assert_eq!(
            (vec![false], Some(60_000)),
            (rig.hdr(), timer(STEAM)),
            "the wait for the game runs all the same"
        );
        e.on_timer(STEAM);
        assert_eq!(
            vec![
                "steam-timeout steamGame=cs2 running=0 -> the game Steam was starting didn't appear within 60 s of Play: settling"
                    .to_string(),
                "settle hdrBack=no modeBack=no ours=- running=0 hdrRunning=no profiledRunning=no strayScaling=-1".to_string(),
                NO_MODE.to_string(),
            ],
            rig.lines()
        );

        // A recorder that starts while Steam is starting the game: what Play switched goes back at once.
        run(&[]);
        e.on_timer(SCAN);
        play(&mut e, 730);
        rig.lines();
        run(&[OBS]);
        e.on_timer(SCAN);
        assert_eq!(
            vec![
                "recorder exe=obs64 hdrOwned=1 hdrRunning=no -> running: HDR this app switched goes off and is held off",
                OFF_1
            ],
            rig.lines()
        );
        assert_eq!((vec![false], Some(60_000)), (rig.hdr(), timer(STEAM)));
    }

    #[test]
    fn hdr_windows_wont_switch_off_for_a_recorder_is_tried_again_while_the_game_runs() {
        let (rig, mut e) = recording(&[LG], &[GAME]);
        fs::write(rig.dir.join("displays.fake"), format!("{LG} on refuse")).unwrap();
        rig.lines();
        run(&[GAME, OBS]);
        e.on_timer(SCAN);
        let off = r#"hdr-off display=\\.\DISPLAY1 why="nothing needs HDR on it any more""#;
        assert_eq!(
            vec![
                OBS_TAKES.to_string(),
                format!("{off} by=event try=1/3 -> FAILED (Windows refused, HDR is still on): still this app's, tried again by the scan in a second"),
                format!("{off} by=scan-retry try=2/3 -> FAILED (Windows refused, HDR is still on): still this app's, tried again by the scan in a second"),
            ],
            rig.lines(),
            "the game still runs, but the recorder doesn't want HDR: the same look's chores try again"
        );
        assert_eq!(vec![OFF_WHILE_OBS.to_string()], said(), "said all the same, as in the C# app");
        assert_eq!((1, true), (e.owned.len(), rig.state().is_some()), "still ours, and written down");

        fs::write(rig.dir.join("displays.fake"), format!("{LG} on")).unwrap();
        e.last_chores = -1;
        e.on_timer(SCAN);
        assert_eq!(vec![format!("{off} by=scan-retry try=- -> off")], rig.lines());
        assert_eq!((vec![false], None), (rig.hdr(), rig.state()));
    }

    #[test]
    fn exit_and_a_dying_thread_under_a_hold_put_back_only_what_is_still_ours() {
        // Held: nothing of this app's is on, so nothing is switched on the way out.
        let (rig, mut e) = recording(&[LG], &[GAME, OBS]);
        rig.lines();
        e.exit();
        assert_eq!(
            vec![
                "exit ours=- hdrOwned=0 running=1 -> putting back whatever is still switched",
                "settle hdrBack=no modeBack=no ours=- running=0 hdrRunning=no profiledRunning=no strayScaling=-1",
                NO_MODE,
            ],
            rig.lines()
        );
        assert_eq!(vec![false], rig.hdr());
        put_back(rig.app);
        assert_eq!(vec![NO_MODE], rig.lines(), "a dying thread finds nothing to put back either");

        // HDR Windows refused to switch off when the recorder started: still ours, and Exit tries again.
        for dying in [false, true] {
            let (rig, mut e) = recording(&[LG], &[GAME]);
            fs::write(rig.dir.join("displays.fake"), format!("{LG} on refuse")).unwrap();
            run(&[GAME, OBS]);
            e.on_timer(SCAN);
            fs::write(rig.dir.join("displays.fake"), format!("{LG} on")).unwrap();
            rig.lines();
            if dying {
                let app = rig.app;
                std::thread::spawn(move || put_back(app)).join().unwrap(); // what last_chance does
            } else {
                e.exit();
            }
            assert_eq!(OFF_1, rig.lines().last().unwrap().as_str(), "dying: {dying}");
            assert_eq!((vec![false], None), (rig.hdr(), rig.state()), "dying: {dying}");
        }
    }

    // ---- the competitive resolution (engine/modes.rs) ----

    /// A 2560×1440@240 panel offering three smaller modes at 240 and 144 Hz (displays.fake's fifth field).
    const LG_MODES: &str = r"\\.\DISPLAY1|\\?\DISPLAY#LG#1|LG 27GR95QE|hdr primary|modes=2560x1440@240,2560x1440@144,2368x1332@240,2368x1332@144,1920x1080@240,1920x1080@144,1776x1332@240,1776x1332@144 panel=2560x1440 inches=27";
    const DELL_MODES: &str =
        r"\\.\DISPLAY2|\\?\DISPLAY#DEL#2|Dell U2723QE|hdr|modes=2560x1440@144,2368x1332@144,2368x1332@240 panel=2560x1440";
    const SCREEN_1: &str = r"\\.\DISPLAY1";
    const SCREEN_2: &str = r"\\.\DISPLAY2";
    const AREA: &str = "cs2.exe 2368x1332@240\r\n";
    const STRETCHED: &str = "cs2.exe 2368x1332@240 stretch 1776x1332\r\n";
    const OURS: &str = "2368x1332@240(game=cs2,scalingBack=-1)";
    const STRETCH_OURS: &str = "1776x1332@240/area=2368x1332(game=cs2,scalingBack=-1)";
    /// What resolution.state holds for the 1:1 mode on the LG: the mode, no scaling, no area, the display, the mode to go back to.
    const STATE_1: &str = r"\\.\DISPLAY1|2368|1332|240|-1|0|0|\\?\DISPLAY#LG#1|2560|1440|240";
    /// Without an NVIDIA driver (D-034): what the C# app writes about the scaling setting.
    const TAKE_1: &str = r"scaling-take display=\\.\DISPLAY1 nvidia=unreadable(-1) -> not taken (the setting couldn't be read: no NVIDIA driver, another GPU's display, or the driver answered with an error) – a game in exclusive fullscreen is scaled as the driver is set";
    const RESTORE_1: &str = r"scaling-restore display=\\.\DISPLAY1 -> nothing to put back (this app didn't change it)";
    const APPLY_1: &str = r#"apply game=cs2 display=\\.\DISPLAY1 why=primary(no-remembered-screen) want=2368x1332@240 area=- profileHz=240 current=2560x1440@240 saved=2560x1440@240 plan="as-wanted (2368x1332 at 240 Hz)" back=2560x1440@240 scalingBack=-1 how=cds=ok(0) -> applied (1:1, centred)"#;
    const CENTRED_1: &str = r"picture game=cs2 display=\\.\DISPLAY1 before=2560x1440>2560x1440/identity(1) after=2368x1332>2560x1440/centred(2) now=2368x1332@240 nvidia=unreadable(-1) -> centred 1:1, the panel keeps its signal";
    const REVERT_1: &str = r"revert display=\\.\DISPLAY1 ours=2368x1332@240(game=cs2,scalingBack=-1) current=2368x1332@240 saved=2560x1440@240 cds=ok(0) now=2560x1440@240 -> put back to the saved mode";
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

    /// An engine with resolutions.txt as given, cs2 on the lists, and these programs running at the start.
    fn profiled(profiles: &str, displays: &[&str], programs: &[(u32, &'static str, f64, Option<&'static str>)]) -> (Rig, Engine) {
        let rig = setup(&[CS2], displays);
        fs::write(rig.dir.join("resolutions.txt"), profiles).unwrap();
        run(programs);
        let engine = Engine::start(rig.app);
        (rig, engine)
    }

    /// cs2 running since the start, in its competitive mode 1:1 on the LG.
    fn in_mode() -> (Rig, Engine) {
        let (rig, e) = profiled(AREA, &[LG_MODES], &[(4120, "cs2.exe", 0.1, None)]);
        assert_eq!(Some(COMP), desktop(&rig, SCREEN_1));
        rig.lines();
        said();
        (rig, e)
    }

    fn res_state(rig: &Rig) -> Option<String> {
        fs::read_to_string(rig.dir.join("resolution.state")).ok()
    }

    fn desktop(rig: &Rig, gdi: &str) -> Option<Mode> {
        resolution::current(&rig.app.data, gdi)
    }

    /// What a script does to play Windows, a game or the user changing the mode: edits the made-up display.
    fn edit_fake(rig: &Rig, from: &str, to: &str) {
        let path = rig.dir.join("displays.fake");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{from} in {text}");
        fs::write(&path, text.replace(from, to)).unwrap();
    }

    /// Windows says the display changed, and the check a second later runs.
    fn display_changed(e: &mut Engine) {
        e.posted(tray::DISPLAY_CHANGED, 32);
        assert_eq!(Some(1000), timer(MODE_CHECK), "decided once the burst is over");
        e.on_timer(MODE_CHECK);
    }

    fn game_closes(e: &mut Engine, pid: isize) {
        run(&[]);
        e.posted(tray::EXITED, pid);
        e.on_timer(GRACE);
    }

    #[test]
    fn a_game_with_an_area_gets_it_centred_and_back_after_the_wait() {
        let (rig, mut e) = profiled(AREA, &[LG_MODES], &[(1, "explorer.exe", 900.0, None)]);
        assert_eq!(
            vec![
                format!(
                    r#"start version={VERSION} games=1 profiles=1 target=\\.\DISPLAY1 why="primary(a game's resolution goes on the screen the game was on last time, else here)" current=2560x1440@240 saved=2560x1440@240 hdr=\\.\DISPLAY1:off"#
                ),
                STARTUP_REVERT.to_string(),
                NO_MODE.to_string(),
                format!("scan-rate everyMs=250 was=1000 gamesOnLists=2 running=0 paused=no -> {FAST}"),
            ],
            rig.lines()
        );

        run(&[(1, "explorer.exe", 900.0, None), (4120, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        assert_eq!(
            vec![
                "scan-detected pid=4120 exe=cs2 ageMs=100 ageFrom=start-time scanEveryMs=250 hdrListed=yes profiled=yes exitWatched=yes running=1 steamPending=no graceRunning=no".to_string(),
                format!("launch game=cs2 from=process steamStartedIt=no othersRunning=0 -> {NEW_START}"),
                ON_1.to_string(),
                TAKE_1.to_string(),
                APPLY_1.to_string(),
                CENTRED_1.to_string(),
                format!(r"tracked pid=4120 exe=cs2 hdrSwitched=yes modeSwitched=yes ours={OURS} hdr=\\.\DISPLAY1:on:ours"),
                format!("grace-skip ours={OURS} hdrOwned=1 hdrRunning=yes profiledRunning=yes -> still needed by a running game"),
                format!("scan-rate everyMs=1000 was=250 gamesOnLists=2 running=1 paused=no -> {SLOW}"),
            ],
            rig.lines(),
            "HDR first, then the scaling, then the mode, as the C# app does"
        );
        assert_eq!(Some(COMP), desktop(&rig, SCREEN_1), "within one look");
        assert_eq!(Some(STATE_1.to_string()), res_state(&rig), "what a crash would put back");
        assert!(said().is_empty(), "as wanted, from the start: nothing to say");
        assert_eq!(
            Some(contract::ActiveMode {
                display: SCREEN_1.to_string(),
                mode: COMP,
                back: NATIVE,
                ..Default::default()
            }),
            live(&e).active
        );
        assert!(rig.app.mode.lock().unwrap().is_some(), "what a dying thread would put back");

        display_changed(&mut e);
        let lines = rig.lines();
        assert_eq!(vec!["display-changed", "display-recheck", "mode-check"], names(&lines));
        assert!(lines[2].ends_with("-> keep (still in our mode)"), "{}", lines[2]);

        game_closes(&mut e, 4120);
        assert_eq!(
            vec![
                format!("game-exit pid=4120 exe=cs2 running=0 hdrRunning=no profiledRunning=no ours={OURS}"),
                format!("grace-start seconds=3 for=SDR ours={OURS} hdrOwned=1 running=0"),
                "grace-fire afterSeconds=3".to_string(),
                format!("settle hdrBack=yes modeBack=yes ours={OURS} running=0 hdrRunning=no profiledRunning=no strayScaling=-1"),
                REVERT_1.to_string(),
                RESTORE_1.to_string(),
                OFF_1.to_string(),
            ],
            rig.lines()
        );
        assert_eq!(
            (Some(NATIVE), None),
            (desktop(&rig, SCREEN_1), res_state(&rig)),
            "back, and the file goes"
        );
        assert!(live(&e).active.is_none() && rig.app.mode.lock().unwrap().is_none());
    }

    #[test]
    fn every_way_back_is_written_down() {
        // The game set its own mode meanwhile: not ours to put back.
        let (rig, mut e) = in_mode();
        edit_fake(&rig, "current=2368x1332@240", "current=1920x1080@240");
        display_changed(&mut e);
        rig.lines();
        game_closes(&mut e, 4120);
        assert_eq!(
            format!(
                r"revert display=\\.\DISPLAY1 ours={OURS} current=1920x1080@240 saved=2560x1440@240 -> mode left alone (the desktop is no longer in our mode: changed elsewhere, not ours to put back)"
            ),
            rig.lines()[4]
        );
        assert_eq!((Some(m(1920, 1080, 240)), None), (desktop(&rig, SCREEN_1), res_state(&rig)));

        // Windows refuses the saved mode: still ours, remembered, and taken over by the game's next start.
        let (rig, mut e) = profiled(
            AREA,
            &[&format!("{LG_MODES} refuse=2560x1440@240")],
            &[(4120, "cs2.exe", 0.1, None)],
        );
        rig.lines();
        game_closes(&mut e, 4120);
        assert_eq!(
            vec![
                format!(
                    r"revert display=\\.\DISPLAY1 ours={OURS} current=2368x1332@240 saved=2560x1440@240 cds=failed(-1) now=2368x1332@240 -> FAILED to put back the saved mode"
                ),
                RESTORE_1.to_string(),
                format!(
                    r"revert display=\\.\DISPLAY1 ours={OURS} now=2368x1332@240 -> the desktop is still in our mode: remembered as ours (the next game that wants it, or the next start, takes it over)"
                ),
            ],
            rig.lines()[4..7]
        );
        assert_eq!(Some(STATE_1.to_string()), res_state(&rig), "kept for the next start");
        run(&[(4200, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        let lines = rig.lines();
        assert!(
            lines.contains(&r#"apply game=cs2 display=\\.\DISPLAY1 why=primary(no-remembered-screen) want=2368x1332@240 area=- profileHz=240 current=2368x1332@240 saved=2560x1440@240 plan="as-wanted (2368x1332 at 240 Hz)" back=2560x1440@240 scalingBack=-1 picture=2368x1332>2560x1440/centred(2) -> taken over (the desktop is already in this mode, left there by this app when it couldn't be put back: tracked again, put back when the game closes)"#.to_string()),
            "{lines:#?}"
        );

        // Our mode got saved in display settings (a Control Panel change mid-game): undone by saving the old one.
        let (rig, mut e) = in_mode();
        edit_fake(&rig, "saved=2560x1440@240", "saved=2368x1332@240");
        game_closes(&mut e, 4120);
        assert_eq!(
            format!(
                r"revert display=\\.\DISPLAY1 ours={OURS} current=2368x1332@240 saved=2368x1332@240 back=2560x1440@240 cds=ok(0) now=2560x1440@240 -> put back by saving 2560x1440@240 (our temporary mode had been saved in display settings)"
            ),
            rig.lines()[4]
        );
        assert_eq!(
            (Some(NATIVE), resolution::saved(&rig.app.data, SCREEN_1)),
            (desktop(&rig, SCREEN_1), Some(NATIVE))
        );

        // ... and refused even that.
        let (rig, mut e) = profiled(
            AREA,
            &[&format!("{LG_MODES} refuse=2560x1440@240")],
            &[(4120, "cs2.exe", 0.1, None)],
        );
        edit_fake(&rig, "saved=2560x1440@240", "saved=2368x1332@240");
        rig.lines();
        game_closes(&mut e, 4120);
        assert!(rig.lines()[4]
            .ends_with("-> FAILED to put back by saving 2560x1440@240 (our temporary mode had been saved in display settings)"));
    }

    #[test]
    fn a_stretch_is_looked_at_again_half_a_second_later() {
        // Shown stretched at once: nothing to look at again.
        let (rig, _e) = profiled(STRETCHED, &[LG_MODES], &[(4120, "cs2.exe", 0.1, None)]);
        let lines = rig.lines();
        assert_eq!(
            vec![
                r#"apply game=cs2 display=\\.\DISPLAY1 why=primary(no-remembered-screen) want=1776x1332@240 area=2368x1332@240 profileHz=240 current=2560x1440@240 saved=2560x1440@240 plan="as-wanted (1776x1332 stretched over 2368x1332 at 240 Hz)" back=2560x1440@240 scalingBack=-1 how=one-step(sdc=0:signal=2560x1440) -> applied (stretched over the area)"#,
                r"picture game=cs2 display=\\.\DISPLAY1 before=2560x1440>2560x1440/identity(1) after=1776x1332>2560x1440/identity(1) now=1776x1332@240 stretched=yes -> the desktop is stretched over the area",
            ],
            lines[5..7]
        );
        assert_eq!(None, timer(STRETCH_VERIFY));
        assert_eq!(
            Some(r"\\.\DISPLAY1|1776|1332|240|-1|2368|1332|\\?\DISPLAY#LG#1|2560|1440|240".to_string()),
            res_state(&rig)
        );

        // Windows took it, but it doesn't show: looked at in 500 ms, set once more, then the plain area.
        let (rig, mut e) = profiled(STRETCHED, &[&format!("{LG_MODES} hide-stretch")], &[(4120, "cs2.exe", 0.1, None)]);
        assert_eq!(
            r"picture game=cs2 display=\\.\DISPLAY1 before=2560x1440>2560x1440/identity(1) after=1776x1332>2560x1440/identity(1) now=1776x1332@240 stretched=no -> NOT stretched over the area after the switch: looked at again in 500 ms, then set once more or replaced by the plain area",
            rig.lines()[6]
        );
        assert_eq!(Some(500), timer(STRETCH_VERIFY));
        said();
        e.on_timer(STRETCH_VERIFY);
        let failed = "1776 × 1332 couldn't be stretched over 2368 × 1332 (the graphics driver didn't take it): playing at 2368 × 1332 without the stretch.";
        assert_eq!(
            vec![
                format!(r"stretch-verify game=cs2 display=\\.\DISPLAY1 ours={STRETCH_OURS} now=1776x1332@240 picture=1776x1332>2560x1440/identity(1) stretched=no -> still not stretched over the area 500 ms after the switch: deciding like any lost mode, once"),
                format!(r"mode-check how=StretchVerify game=cs2 display=\\.\DISPLAY1 ours={STRETCH_OURS} current=1776x1332@240 saved=2560x1440@240 back=2560x1440@240 picture=1776x1332>2560x1440/identity(1) stretched=no wasCentred=- retries=0/3 gaveUp=no sinceChangeMs=-1 -> reapply (our mode is set but no longer stretched over its area)"),
                format!(r"reapply how=StretchVerify game=cs2 display=\\.\DISPLAY1 ours={STRETCH_OURS} was=1776x1332@240 saved=2560x1440@240 scaling=not-ours trace=one-step(sdc=0:signal=2560x1440) now=1776x1332@240 picture=1776x1332>2560x1440/identity(1) stretched=no retries=1/3 -> re-applied"),
                format!(r"stretch-verify game=cs2 display=\\.\DISPLAY1 ours={STRETCH_OURS} now=1776x1332@240 picture=1776x1332>2560x1440/identity(1) stretched=no trace=one-step(sdc=0:signal=2560x1440) -> NOT stretched after setting it once more: falling back to the plain area"),
                format!(r"fallback game=cs2 display=\\.\DISPLAY1 from={STRETCH_OURS} to=2368x1332@240 cds=ok(0) now=2368x1332@240 -> the plain area is set, 1:1, without the stretch"),
                r"picture game=cs2 display=\\.\DISPLAY1 before=- after=2368x1332>2560x1440/centred(2) now=2368x1332@240 nvidia=unreadable(-1) -> centred 1:1 (the signal before the switch isn't known: not compared)".to_string(),
                format!("hint text=\"{failed}\""),
            ],
            rig.lines()
        );
        assert_eq!(vec![failed.to_string()], said());
        let snap = e.snapshot();
        assert_eq!(Some(failed), snap.games[0].problem.as_deref(), "on the game's page");
        let active = snap.live.active.unwrap();
        assert_eq!(
            (COMP, None, false),
            (active.mode, active.area, active.stretch_lost),
            "the plain area now: no stretch left to lose"
        );
        assert_eq!(Some(STATE_1.to_string()), res_state(&rig));

        // SetDisplayConfig refuses it: the plain area at once.
        let (rig, _e) = profiled(STRETCHED, &[&format!("{LG_MODES} refuse-stretch")], &[(4120, "cs2.exe", 0.1, None)]);
        let lines = rig.lines();
        assert_eq!(
            vec![
                r#"apply game=cs2 display=\\.\DISPLAY1 why=primary(no-remembered-screen) want=1776x1332@240 area=2368x1332@240 profileHz=240 current=2560x1440@240 saved=2560x1440@240 plan="as-wanted (1776x1332 stretched over 2368x1332 at 240 Hz)" pictureBefore=2560x1440>2560x1440/identity(1) scalingBack=-1 how=one-step(sdc=87:signal=2560x1440),set-mode(ok),aim(sdc=87:signal=2560x1440),restored now=2560x1440@240 -> the stretch FAILED (Windows refused it: one-step(sdc=87:signal=2560x1440),set-mode(ok),aim(sdc=87:signal=2560x1440),restored): falling back to the plain area"#.to_string(),
                format!(r"fallback game=cs2 display=\\.\DISPLAY1 from={STRETCH_OURS} to=2368x1332@240 cds=ok(0) now=2368x1332@240 -> the plain area is set, 1:1, without the stretch"),
                format!("hint text=\"{failed}\""),
                r#"apply game=cs2 display=\\.\DISPLAY1 why=primary(no-remembered-screen) want=1776x1332@240 area=2368x1332@240 profileHz=240 current=2560x1440@240 saved=2560x1440@240 plan="as-wanted (1776x1332 stretched over 2368x1332 at 240 Hz)" back=2560x1440@240 scalingBack=-1 how=one-step(sdc=87:signal=2560x1440),set-mode(ok),aim(sdc=87:signal=2560x1440),restored,fallback(cds=ok(0)) -> applied (1:1, centred: the plain area, without the stretch)"#.to_string(),
            ],
            lines[5..9]
        );
        assert_eq!((Some(COMP), vec![failed.to_string()]), (desktop(&rig, SCREEN_1), said()));
    }

    #[test]
    fn what_cant_be_had_is_said_once_per_start() {
        // The rate the profile names doesn't exist: nothing switched, and what to create is said.
        let (rig, mut e) = profiled("cs2.exe 2368x1332@165\r\n", &[LG_MODES], &[(4120, "cs2.exe", 0.1, None)]);
        let missing = "No 2368 × 1332 at 165 Hz for Counter-Strike 2. Create it as a custom resolution in NVIDIA Control Panel.";
        let lines = rig.lines();
        assert_eq!(
            vec![
                r#"apply game=cs2 display=\\.\DISPLAY1 why=primary(no-remembered-screen) want=2368x1332@165 area=- profileHz=165 current=2560x1440@240 saved=2560x1440@240 plan="nothing (no 2368x1332 at 165 Hz (only at 144,240 Hz); the profile names the rate, so no other is used)" sizeExistsAtHz=144,240 areaExistsAtHz=- -> unavailable (the display has no 2368x1332 at 165 Hz: nothing switched)"#.to_string(),
                format!("hint text=\"{missing}\""),
                r"tracked pid=4120 exe=cs2 hdrSwitched=yes modeSwitched=no ours=- hdr=\\.\DISPLAY1:on:ours".to_string(),
            ],
            lines[4..7]
        );
        assert_eq!((vec![missing.to_string()], None), (said(), res_state(&rig)));
        assert_eq!(Some(missing), e.snapshot().games[0].problem.as_deref(), "Game.problem");
        // The same start again (a second process): quiet. A new start: said again.
        run(&[(4120, "cs2.exe", 5.0, None), (4121, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        assert!(said().is_empty(), "once per start");
        game_closes(&mut e, 4120);
        game_closes(&mut e, 4121);
        run(&[(4300, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        assert_eq!(vec![missing.to_string()], said(), "the game was started again");

        // No @Hz and the area only at a lower rate: played at that rate, and said.
        let lower = r"\\.\DISPLAY1|\\?\DISPLAY#LG#1|LG 27GR95QE|hdr primary|modes=2560x1440@240,2368x1332@144";
        let (rig, _e) = profiled("cs2.exe 2368x1332\r\n", &[lower], &[(4120, "cs2.exe", 0.1, None)]);
        assert_eq!(vec!["2368 × 1332 doesn't exist at 240 Hz: playing at 144 Hz.".to_string()], said());
        assert_eq!(Some(m(2368, 1332, 144)), desktop(&rig, SCREEN_1));

        // Windows refuses the mode.
        let (rig, _e) = profiled(
            AREA,
            &[&format!("{LG_MODES} refuse=2368x1332@240")],
            &[(4120, "cs2.exe", 0.1, None)],
        );
        assert_eq!(
            r#"apply game=cs2 display=\\.\DISPLAY1 why=primary(no-remembered-screen) want=2368x1332@240 area=- profileHz=240 current=2560x1440@240 saved=2560x1440@240 plan="as-wanted (2368x1332 at 240 Hz)" pictureBefore=2560x1440>2560x1440/identity(1) scalingBack=-1 how=cds=failed(-1) now=2560x1440@240 -> failed (Windows refused the mode: cds=failed(-1))"#,
            rig.lines()[5]
        );
        assert_eq!(
            (
                vec!["Couldn't switch to 2368 × 1332 at 240 Hz for Counter-Strike 2.".to_string()],
                None
            ),
            (said(), res_state(&rig))
        );
    }

    #[test]
    fn the_mode_is_kept_while_the_game_runs() {
        // Windows resets it: set again three times a minute, then given up, said once.
        let (rig, mut e) = in_mode();
        for retries in 1..=4 {
            edit_fake(&rig, "current=2368x1332@240", "current=2560x1440@240");
            display_changed(&mut e);
            let lines = rig.lines();
            if retries <= 3 {
                assert_eq!(
                    format!(
                        r"mode-check how=DisplayChange game=cs2 display=\\.\DISPLAY1 ours={OURS} current=2560x1440@240 saved=2560x1440@240 back=2560x1440@240 picture=2560x1440>2560x1440/identity(1) stretched=- wasCentred=yes retries={}/3 gaveUp=no sinceChangeMs=-1 -> reapply (Windows or the driver reset it to the saved mode)",
                        retries - 1
                    ),
                    lines[2]
                );
                assert_eq!(
                    format!(
                        r"reapply how=DisplayChange game=cs2 display=\\.\DISPLAY1 ours={OURS} was=2560x1440@240 saved=2560x1440@240 scaling=not-ours trace=cds=ok(0) now=2368x1332@240 picture=2368x1332>2560x1440/centred(2) stretched=- retries={retries}/3 -> re-applied"
                    ),
                    lines[3]
                );
            } else {
                assert!(
                    lines[2].ends_with("-> give-up (re-applied 3 times in the last 60 s: not re-applied)"),
                    "{}",
                    lines[2]
                );
            }
        }
        assert_eq!(
            vec!["Windows keeps resetting the resolution, so 2368 × 1332 for Counter-Strike 2 isn't set again for now. If the game is in exclusive fullscreen at 2560 × 1440, set it to 2368 × 1332 or to borderless.".to_string()],
            said()
        );
        display_changed(&mut e);
        assert!(said().is_empty(), "said once");
        assert_eq!(Some(NATIVE), desktop(&rig, SCREEN_1), "not fought any more");

        // The game set its own mode: left alone, and said.
        let (rig, mut e) = in_mode();
        edit_fake(&rig, "current=2368x1332@240", "current=1920x1080@240");
        display_changed(&mut e);
        assert!(rig.lines()[2].ends_with("-> game-own-mode (neither ours nor the saved mode: the game set its own, left alone)"));
        assert_eq!(
            vec!["Counter-Strike 2 set its own display mode (1920 × 1080), so the screen isn't at 2368 × 1332 while it shows. Display Switch leaves the game's mode alone: set the game to 2368 × 1332 or to borderless for the whole area.".to_string()],
            said()
        );
        assert_eq!(Some(m(1920, 1080, 240)), desktop(&rig, SCREEN_1));

        // The user changed the settings: let go of, the state file goes, nothing is put back.
        let (rig, mut e) = in_mode();
        edit_fake(
            &rig,
            "current=2368x1332@240 saved=2560x1440@240",
            "current=1920x1080@240 saved=1920x1080@240",
        );
        display_changed(&mut e);
        let lines = rig.lines();
        assert!(lines[2]
            .ends_with("-> user-changed (the saved mode itself changed: display settings were changed on purpose, our mode is let go of)"));
        assert_eq!(
            format!(
                r"mode-let-go game=cs2 display=\\.\DISPLAY1 ours={OURS} saved=1920x1080@240 was=2560x1440@240 -> no longer ours: nothing more is switched or put back for it but the NVIDIA scaling"
            ),
            lines[3]
        );
        assert_eq!(
            vec!["The display settings were changed while Counter-Strike 2 runs, so Display Switch has let go of 2368 × 1332. Restart the game to switch again.".to_string()],
            said()
        );
        assert_eq!((None, None), (res_state(&rig), live(&e).active));
        game_closes(&mut e, 4120);
        assert_eq!(NO_MODE, rig.lines()[4]);
        assert_eq!(Some(m(1920, 1080, 240)), desktop(&rig, SCREEN_1), "the user's mode stays");

        // The scan leaves a display change under a second old to the check.
        let (rig, mut e) = in_mode();
        edit_fake(&rig, "current=2368x1332@240", "current=2560x1440@240");
        e.posted(tray::DISPLAY_CHANGED, 32);
        rig.lines();
        e.last_chores = -1;
        e.on_timer(SCAN);
        assert!(rig.lines().is_empty(), "nothing decided mid-burst");
        assert_eq!(Some(NATIVE), desktop(&rig, SCREEN_1));
    }

    #[test]
    fn the_mode_follows_the_window_three_times_per_start() {
        let (rig, mut e) = profiled(AREA, &[LG_MODES, DELL_MODES], &[(4120, "cs2.exe", 0.1, Some(SCREEN_1))]);
        rig.lines();
        let mut moved = 0;
        for screen in [SCREEN_2, SCREEN_1, SCREEN_2, SCREEN_1] {
            for look in 0..2 {
                run(&[(4120, "cs2.exe", 5.0, Some(screen))]);
                e.last_chores = -1;
                e.on_timer(SCAN);
                let lines = rig.lines();
                let follow: Vec<&String> = lines.iter().filter(|l| l.starts_with("mode-follow")).collect();
                if moved == 3 {
                    // Said at the first look; the same decision isn't logged again.
                    let staying = format!(
                        r"mode-follow game=cs2 from=\\.\DISPLAY2 windowOn=\\.\DISPLAY1 ours={OURS} moves=3/3 -> the game's window is on another screen, but the resolution already followed it 3 times since the game started: staying"
                    );
                    assert_eq!(if look == 0 { vec![&staying] } else { vec![] }, follow);
                } else if look == 0 {
                    assert_eq!(1, follow.len(), "{lines:#?}");
                    assert!(follow[0].ends_with("the resolution follows if it is still there at the next look"));
                } else {
                    moved += 1;
                    assert!(follow.last().unwrap().ends_with("-> moved"), "{follow:?}");
                    assert_eq!(Some(COMP), desktop(&rig, screen), "move {moved}");
                }
            }
        }
        assert_eq!(
            (Some(NATIVE), Some(COMP)),
            (desktop(&rig, SCREEN_1), desktop(&rig, SCREEN_2)),
            "the fourth time it stays"
        );
        game_closes(&mut e, 4120);
        assert_eq!((Some(m(2560, 1440, 144)), None), (desktop(&rig, SCREEN_2), res_state(&rig)));
    }

    #[test]
    fn a_mode_left_by_a_killed_run_is_put_back_or_taken_over() {
        let left = LG_MODES.replace("inches=27", "inches=27 current=2368x1332@240 saved=2368x1332@240");
        // No game: put back at the start, by saving the mode recorded, since ours is what is saved.
        let rig = setup(&[CS2], &[&left]);
        fs::write(rig.dir.join("resolutions.txt"), AREA).unwrap();
        fs::write(rig.dir.join("resolution.state"), STATE_1).unwrap();
        run(&[]);
        let _e = Engine::start(rig.app);
        assert_eq!(
            vec![
                r#"recover-mode display=\\.\DISPLAY1 ours=2368x1332@240(game=?,scalingBack=-1) saved=2368x1332@240 recorded=2560x1440@240 back=2560x1440@240 backFrom="the mode resolution.state recorded (our temporary mode is what is saved in display settings)" inOurMode=yes -> the desktop is still in the mode a previous run set: taken over (a running profiled game adopts it, otherwise it is put back)"#,
                "startup-revert ours=2368x1332@240(game=?,scalingBack=-1) strayScaling=-1 -> no profiled game is running: putting back what a previous run left",
                r"revert display=\\.\DISPLAY1 ours=2368x1332@240(game=?,scalingBack=-1) current=2368x1332@240 saved=2368x1332@240 back=2560x1440@240 cds=ok(0) now=2560x1440@240 -> put back by saving 2560x1440@240 (our temporary mode had been saved in display settings)",
                RESTORE_1,
            ],
            rig.lines()[1..5]
        );
        assert_eq!((Some(NATIVE), None), (desktop(&rig, SCREEN_1), res_state(&rig)));

        // The game still runs: it adopts the mode, which goes back when it closes.
        let rig = setup(&[CS2], &[&left]);
        fs::write(rig.dir.join("resolutions.txt"), AREA).unwrap();
        fs::write(rig.dir.join("resolution.state"), STATE_1).unwrap();
        run(&[(4120, "cs2.exe", 600.0, None)]);
        let mut e = Engine::start(rig.app);
        let lines = rig.lines();
        assert_eq!(
            r"apply game=cs2 want=2368x1332@240 display=\\.\DISPLAY1 current=2368x1332@240 saved=2368x1332@240 ours=2368x1332@240(game=cs2,scalingBack=-1) inOurMode=yes matchesProfile=yes -> the mode a previous run left is this game's: taken over for it; the desktop is in it: nothing to set",
            lines.iter().find(|l| l.starts_with("apply")).unwrap()
        );
        assert!(!names(&lines).contains(&"startup-revert"), "a profiled game runs");
        assert_eq!(Some(STATE_1.to_string()), res_state(&rig));
        game_closes(&mut e, 4120);
        assert_eq!((Some(NATIVE), None), (desktop(&rig, SCREEN_1), res_state(&rig)));

        // The mode is gone (a reboot) or the file is broken: the app starts, nothing is switched.
        let broken: [&[u8]; 5] = [
            b"",
            b"\\\\.\\DISPLAY1|x|1|1",
            b"\\\\.\\DISPLAY9|2368|1332|240",
            &[b'|'; 3000],
            b"\xff\xfe\x00|2368|1332\n\x01",
        ];
        for (n, bytes) in broken.into_iter().enumerate() {
            let rig = setup(&[CS2], &[LG_MODES]);
            fs::write(rig.dir.join("resolution.state"), bytes).unwrap();
            run(&[]);
            let _e = Engine::start(rig.app);
            let lines = rig.lines();
            assert_eq!(
                vec!["start", "recover-mode", "startup-revert", "revert", "scan-rate"],
                names(&lines),
                "file {n}"
            );
            let outcome = if n == 2 {
                r"recover-mode display=\\.\DISPLAY9 stateMode=2368x1332@240 current=- scalingBack=-1 -> the mode a previous run set is gone: nothing left to put back"
            } else {
                "recover-mode -> resolution.state isn't readable as one: deleted, nothing taken over"
            };
            assert_eq!(outcome, lines[1], "file {n}");
            assert_eq!((None, Some(NATIVE)), (res_state(&rig), desktop(&rig, SCREEN_1)), "file {n}");
        }
    }

    #[test]
    fn pause_steam_recording_exit_and_unplugging_each_do_as_the_c_sharp_app() {
        // Pause puts the mode back at once; resume sets it again.
        let (rig, mut e) = in_mode();
        e.send(Command::SetPaused(true));
        assert_eq!(
            vec![
                format!("pause ours={OURS} hdrOwned=1 running=1 -> everything this app switched goes back now"),
                REVERT_1.to_string(),
                RESTORE_1.to_string(),
                OFF_1.to_string(),
            ],
            rig.lines()
        );
        assert_eq!((Some(NATIVE), None), (desktop(&rig, SCREEN_1), res_state(&rig)));
        e.send(Command::SetPaused(false));
        let lines = rig.lines();
        assert_eq!(vec!["resume", "hdr-on", "scaling-take", "apply", "picture", "hint"], names(&lines));
        assert_eq!(Some(COMP), desktop(&rig, SCREEN_1));

        // Exit puts it back.
        e.exit();
        assert_eq!(
            vec![
                format!("exit ours={OURS} hdrOwned=1 running=1 -> putting back whatever is still switched"),
                format!("settle hdrBack=yes modeBack=yes ours={OURS} running=0 hdrRunning=no profiledRunning=no strayScaling=-1"),
                REVERT_1.to_string(),
                RESTORE_1.to_string(),
                OFF_1.to_string(),
            ],
            rig.lines()
        );
        assert_eq!((Some(NATIVE), None), (desktop(&rig, SCREEN_1), res_state(&rig)));

        // A dying thread puts it back without the engine, once.
        let (rig, e) = in_mode();
        let app = rig.app;
        std::thread::spawn(move || put_back(app)).join().unwrap();
        assert_eq!(vec![REVERT_1, RESTORE_1, OFF_1], rig.lines());
        assert_eq!((Some(NATIVE), None), (desktop(&rig, SCREEN_1), res_state(&rig)));
        put_back(app);
        assert_eq!(vec![NO_MODE], rig.lines());
        drop(e);

        // Steam's Play: the mode is set before the game's process exists.
        let rig = setup(&[CS2], &[LG_MODES]);
        fs::write(rig.dir.join("resolutions.txt"), AREA).unwrap();
        install_steam(&rig);
        run(&[]);
        let mut e = Engine::start(rig.app);
        rig.lines();
        play(&mut e, 730);
        let lines = rig.lines();
        assert_eq!(
            vec![
                "steam-running",
                "launch",
                "hdr-on",
                "scaling-take",
                "apply",
                "picture",
                "steam-prelaunch"
            ],
            names(&lines)
        );
        assert_eq!(
            format!("steam-prelaunch exe=cs2 hdrSwitched=yes modeSwitched=yes ours={OURS} -> waiting up to 60 s for the game's process"),
            lines[6]
        );
        assert_eq!(Some(COMP), desktop(&rig, SCREEN_1));
        run(&[(4120, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        assert!(rig.lines().contains(&format!(r"apply game=cs2 want=2368x1332@240 display=\\.\DISPLAY1 current=2368x1332@240 saved=2560x1440@240 ours={OURS} inOurMode=yes matchesProfile=yes -> already held for this game; the desktop is in it: nothing to set")));

        // The recording hold switches HDR off and leaves the resolution as it is.
        let rig = setup(&[CS2], &[LG_MODES]);
        fs::write(rig.dir.join("resolutions.txt"), AREA).unwrap();
        rig.app.data.write_int("SdrWhileRecording", 1);
        run(&[(4120, "cs2.exe", 0.1, None)]);
        let mut e = Engine::start(rig.app);
        rig.lines();
        run(&[(4120, "cs2.exe", 3.0, None), (77, "obs64.exe", 0.1, None)]);
        e.last_chores = -1;
        e.on_timer(SCAN);
        assert_eq!(vec!["recorder", "hdr-off", "mode-check", "keep-mode"], names(&rig.lines()));
        assert_eq!((vec![false], Some(COMP)), (rig.hdr(), desktop(&rig, SCREEN_1)));

        // The display is unplugged mid-game: nothing to decide while it is gone, nothing to put back after.
        let (rig, mut e) = profiled(AREA, &[LG_MODES, DELL_MODES], &[(4120, "cs2.exe", 0.1, None)]);
        rig.lines();
        fs::write(rig.dir.join("displays.fake"), DELL_MODES).unwrap();
        display_changed(&mut e);
        assert!(rig.lines()[2].ends_with("-> wait (Windows gives no current mode: the display is off or gone)"));
        game_closes(&mut e, 4120);
        assert_eq!(
            format!(
                r"revert display=\\.\DISPLAY1 ours={OURS} current=- saved=- -> mode left alone (the desktop is no longer in our mode: changed elsewhere, not ours to put back)"
            ),
            rig.lines()[4]
        );
        assert_eq!(None, res_state(&rig));
    }

    #[test]
    fn resolutions_txt_is_saved_as_the_c_sharp_app_saves_it_and_applies_at_once() {
        let (rig, mut e) = profiled(
            "# mine\r\ncs2.exe 2368x1332@240   # CS2\r\n",
            &[LG_MODES],
            &[(4120, "cs2.exe", 0.1, None)],
        );
        rig.lines();
        let file = || fs::read_to_string(rig.dir.join("resolutions.txt")).unwrap();
        e.send(Command::SetArea {
            exe: "cs2".to_string(),
            mode: Some(m(1920, 1080, 240)),
        });
        assert_eq!(
            "\u{feff}# mine\r\ncs2.exe                             1920x1080@240    # Steam: Counter-Strike 2\r\n",
            file(),
            "a changed line rewritten in its place, with games.txt's name"
        );
        assert_eq!(
            vec![
                "profiles-changed",
                "revert",
                "scaling-restore",
                "scaling-take",
                "apply",
                "picture",
                "hint"
            ],
            names(&rig.lines())
        );
        assert_eq!(Some(m(1920, 1080, 240)), desktop(&rig, SCREEN_1), "applied at once");

        e.send(Command::SetStretch {
            exe: "cs2".to_string(),
            mode: Some(m(1776, 1080, 0)),
        });
        assert_eq!(
            "\u{feff}# mine\r\ncs2.exe                             1920x1080@240    stretch 1776x1080  # Steam: Counter-Strike 2\r\n",
            file()
        );
        e.send(Command::SetArea {
            exe: "cs2".to_string(),
            mode: None,
        });
        assert_eq!("\u{feff}# mine\r\n", file(), "switched off: the line goes, the note stays");
        assert_eq!(
            (Some(NATIVE), None),
            (desktop(&rig, SCREEN_1), res_state(&rig)),
            "and the mode goes back"
        );

        // Edited by hand while the game runs: applied once the watcher's wait is over.
        rig.lines();
        fs::write(rig.dir.join("resolutions.txt"), "cs2.exe 2368 × 1332 @ 240 Hz # by hand\r\n").unwrap();
        e.on_timer(RELOAD);
        assert!(names(&rig.lines()).contains(&"apply"));
        assert_eq!(Some(COMP), desktop(&rig, SCREEN_1));
    }

    #[test]
    fn the_snapshot_shows_the_harness_running_and_stretch_states() {
        let rig = setup(&HARNESS, &[LG_MODES]);
        fs::write(
            rig.dir.join("resolutions.txt"),
            "cs2.exe 2368x1332@240\r\nvalorant.exe 2368x1332@240 stretch 1776x1332\r\n",
        )
        .unwrap();
        run(&[]);
        let mut e = Engine::start(rig.app);
        let back = Some(NATIVE);
        // running: the C# sample's app.res for cs2, with NVIDIA's scaling taken (ScalingBack 2).
        e.res = Some(Held::new(SCREEN_1, r"\\?\DISPLAY#LG#1", COMP, back, None, "cs2", 2));
        assert_eq!(
            Some(contract::ActiveMode {
                display: SCREEN_1.to_string(),
                mode: COMP,
                area: None,
                back: NATIVE,
                scaling_taken: true,
                stretch_lost: false,
            }),
            live(&e).active,
            "running"
        );
        // stretch: valorant, 1776×1332 stretched over the area, scaling not taken (ScalingBack -1).
        let own = m(1776, 1332, 240);
        e.res = Some(Held::new(SCREEN_1, r"\\?\DISPLAY#LG#1", own, back, Some(COMP), "valorant", -1));
        assert_eq!(
            Some(contract::ActiveMode {
                display: SCREEN_1.to_string(),
                mode: own,
                area: Some(COMP),
                back: NATIVE,
                scaling_taken: false,
                stretch_lost: false,
            }),
            live(&e).active,
            "stretch"
        );
        let snap = e.snapshot();
        let row = |exe: &str| snap.games.iter().find(|g| g.exe == exe).unwrap().clone();
        assert_eq!(
            (Some(COMP), None, None, SCREEN_1.to_string()),
            (row("cs2").area, row("cs2").stretch, row("cs2").problem, row("cs2").display)
        );
        assert_eq!(
            (Some(COMP), Some(m(1776, 1332, 0))),
            (row("valorant").area, row("valorant").stretch)
        );
        assert_eq!((None, None), (row("bg3").area, row("bg3").stretch));
        assert_eq!(
            contract::Display {
                gdi: SCREEN_1.to_string(),
                name: "LG 27GR95QE".to_string(),
                primary: true,
                panel: Some(m(2560, 1440, 0)),
                current: Some(NATIVE),
                inches: 27.0,
                modes: [(2560, 1440), (2368, 1332), (1776, 1332), (1920, 1080)]
                    .into_iter()
                    .flat_map(|(w, h)| [m(w, h, 240), m(w, h, 144)])
                    .collect(),
                nvidia: false,
            },
            snap.displays[0],
            "largest first, each size at its rates"
        );
        e.res = None;
    }

    fn m(width: i32, height: i32, hz: i32) -> Mode {
        Mode { width, height, hz }
    }

    // ---- NVIDIA's scaling, on a made-up display with the setting (nvidia=) ----

    /// The LG with NVIDIA's scaling set to Full screen, and other words of displays.fake's fourth field.
    fn lg_nvidia(words: &str) -> String {
        LG_MODES.replace("hdr primary|", &format!("hdr primary {words}|"))
    }

    /// What the made-up display's NVIDIA setting reads now (-1: none).
    fn nvidia_now(rig: &Rig) -> i32 {
        crate::nvidia::scaling(&rig.app.data, SCREEN_1)
    }

    const OURS_2: &str = "2368x1332@240(game=cs2,scalingBack=2)";
    const TAKEN_2: &str = r"scaling-take display=\\.\DISPLAY1 before=full-screen(2) setAnswered=yes after=no-scaling(3) -> taken (No scaling until the game closes)";
    const PUT_BACK_2: &str =
        r"scaling-restore display=\\.\DISPLAY1 before=no-scaling(3) after=full-screen(2) -> put back to full-screen(2)";

    #[test]
    fn nvidias_scaling_is_no_scaling_while_the_game_runs_and_the_users_afterwards() {
        let (rig, mut e) = profiled(AREA, &[&lg_nvidia("nvidia=2")], &[(1, "explorer.exe", 900.0, None)]);
        assert!(e.snapshot().displays[0].nvidia, "an NVIDIA display: the flyout offers the setting");
        rig.lines();
        run(&[(1, "explorer.exe", 900.0, None), (4120, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        let lines = rig.lines();
        assert_eq!(
            vec![
                ON_1,
                TAKEN_2,
                &APPLY_1.replace("scalingBack=-1", "scalingBack=2"),
                &CENTRED_1.replace("nvidia=unreadable(-1)", "nvidia=no-scaling(3)"),
                &format!(r"tracked pid=4120 exe=cs2 hdrSwitched=yes modeSwitched=yes ours={OURS_2} hdr=\\.\DISPLAY1:on:ours"),
            ],
            lines[2..7].to_vec(),
            "HDR, then No scaling, then the mode"
        );
        assert_eq!(3, nvidia_now(&rig));
        assert_eq!(
            Some(STATE_1.replace("|-1|", "|2|")),
            res_state(&rig),
            "the setting to put back, for a crash"
        );
        let active = live(&e).active.unwrap();
        assert!(
            active.scaling_taken && !live(&e).scaling_stray,
            "Live shows No scaling as this app's"
        );

        game_closes(&mut e, 4120);
        assert_eq!(
            vec![
                format!("game-exit pid=4120 exe=cs2 running=0 hdrRunning=no profiledRunning=no ours={OURS_2}"),
                format!("grace-start seconds=3 for=SDR ours={OURS_2} hdrOwned=1 running=0"),
                "grace-fire afterSeconds=3".to_string(),
                format!("settle hdrBack=yes modeBack=yes ours={OURS_2} running=0 hdrRunning=no profiledRunning=no strayScaling=-1"),
                REVERT_1.replace("scalingBack=-1", "scalingBack=2"),
                PUT_BACK_2.to_string(),
                OFF_1.to_string(),
            ],
            rig.lines(),
            "the mode, then the scaling, then HDR"
        );
        assert_eq!((2, None), (nvidia_now(&rig), res_state(&rig)));
    }

    #[test]
    fn nvidias_scaling_refused_changed_or_unreadable_is_written_down_as_the_c_sharp_app_does() {
        // The driver refuses: said, and nothing to put back.
        let (rig, mut e) = profiled(AREA, &[&lg_nvidia("nvidia=2 refuse-nvidia")], &[]);
        rig.lines();
        run(&[(4120, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        let lines = rig.lines();
        assert_eq!(
            r"scaling-take display=\\.\DISPLAY1 before=full-screen(2) setAnswered=no after=full-screen(2) -> FAILED (the driver refused No scaling) – a game in exclusive fullscreen is scaled as full-screen(2)",
            lines[3]
        );
        assert_eq!(vec!["hdr-on", "scaling-take", "hint", "apply"], names(&lines[2..6]));
        assert!(lines[5].contains(" scalingBack=-1 "), "{}", lines[5]);
        let hint = "NVIDIA's scaling couldn't be set to No scaling: a game in exclusive fullscreen may fill the screen instead of staying in the middle. In NVIDIA Control Panel › Adjust desktop size and position, choose No scaling, or play in borderless mode.";
        assert_eq!(vec![hint.to_string()], said());
        assert_eq!(Some(hint), e.snapshot().games[0].problem.as_deref(), "and on the game's page");
        game_closes(&mut e, 4120);
        assert!(rig.lines().contains(&RESTORE_1.to_string()) && nvidia_now(&rig) == 2);

        // Someone else changed it meanwhile: theirs is kept.
        let (rig, mut e) = profiled(AREA, &[&lg_nvidia("nvidia=2")], &[(4120, "cs2.exe", 0.1, None)]);
        edit_fake(&rig, "nvidia=3", "nvidia=7");
        rig.lines();
        game_closes(&mut e, 4120);
        assert!(rig.lines().contains(&r"scaling-restore display=\\.\DISPLAY1 nvidia=balanced-no-scaling(7) back=full-screen(2) -> left alone (it reads as another setting than the No scaling this app set: changed elsewhere, that one is kept)".to_string()));
        assert_eq!((7, None), (nvidia_now(&rig), res_state(&rig)));

        // Unreadable when it is to go back: kept, in resolution.state too, and put back once it can be read again.
        let (rig, mut e) = profiled(AREA, &[&lg_nvidia("nvidia=2")], &[(4120, "cs2.exe", 0.1, None)]);
        edit_fake(&rig, " nvidia=3", "");
        rig.lines();
        game_closes(&mut e, 4120);
        assert!(rig.lines().contains(&r"scaling-restore display=\\.\DISPLAY1 nvidia=unreadable(-1) back=full-screen(2) current=2560x1440@240 saved=2560x1440@240 -> deferred (the setting can't be read right now, which doesn't mean it was changed): full-screen(2) is kept and tried again at the next display change or grace period".to_string()));
        assert_eq!(Some(r"\\.\DISPLAY1|0|0|0|2|0|0|\\?\DISPLAY#LG#1".to_string()), res_state(&rig));
        assert!(live(&e).scaling_stray, "Live: a No scaling still to put back");
        edit_fake(&rig, "hdr primary|", "hdr primary nvidia=3|");
        e.posted(tray::DISPLAY_CHANGED, 32);
        e.on_timer(MODE_CHECK);
        let lines = rig.lines();
        assert!(lines.contains(&PUT_BACK_2.to_string()), "{lines:#?}");
        assert_eq!((2, None, false), (nvidia_now(&rig), res_state(&rig), live(&e).scaling_stray));
    }

    #[test]
    fn a_scaling_setting_left_by_a_killed_run_is_put_back_at_the_next_start() {
        // Killed after the mode was gone: a scaling-only record.
        let rig = setup(&[CS2], &[&lg_nvidia("nvidia=3")]);
        fs::write(rig.dir.join("resolution.state"), r"\\.\DISPLAY1|0|0|0|2|0|0|\\?\DISPLAY#LG#1").unwrap();
        run(&[]);
        let _e = Engine::start(rig.app);
        assert_eq!(
            vec![
                r"recover-mode display=\\.\DISPLAY1 stateMode=- current=2560x1440@240 scalingBack=2 -> a scaling-only record: its NVIDIA scaling is still to put back".to_string(),
                "startup-revert ours=- strayScaling=2 -> no profiled game is running: putting back what a previous run left".to_string(),
                NO_MODE.to_string(),
                r"scaling-stray display=\\.\DISPLAY1 back=full-screen(2) -> putting back a scaling setting left from earlier".to_string(),
                PUT_BACK_2.to_string(),
            ],
            rig.lines()[1..6].to_vec()
        );
        assert_eq!((2, None), (nvidia_now(&rig), res_state(&rig)));

        // Killed mid-game: the mode and the scaling both go back.
        let rig = setup(
            &[CS2],
            &[&lg_nvidia("nvidia=3").replace("panel=", "current=2368x1332@240 saved=2560x1440@240 panel=")],
        );
        fs::write(rig.dir.join("resolution.state"), STATE_1.replace("|-1|", "|2|")).unwrap();
        run(&[]);
        let _e = Engine::start(rig.app);
        let lines = rig.lines();
        assert_eq!(
            vec!["start", "recover-mode", "startup-revert", "revert", "scaling-restore", "scan-rate"],
            names(&lines)
        );
        assert_eq!(PUT_BACK_2, lines[4]);
        assert_eq!(
            (2, Some(NATIVE), None),
            (nvidia_now(&rig), desktop(&rig, SCREEN_1), res_state(&rig))
        );
    }

    // ---- SDR brightness, on a made-up display with a level (sdr=) ----

    /// The LG at Windows' level 20 (2000, 160 nits).
    const LG_SDR: &str = r"\\.\DISPLAY1|\\?\DISPLAY#LG#1|LG 27GR95QE|hdr primary sdr=2000";
    const DELL_SDR: &str = r"\\.\DISPLAY2|\\?\DISPLAY#DEL#2|Dell U2723QE|hdr sdr=2500";
    const BRIGHT_STATE: &str = r"\\?\DISPLAY#LG#1|2000|3000";

    /// An engine with brightness.txt as given, cs2 listed, and these programs running at the start.
    fn lit(levels: &str, displays: &[&str], programs: &[(u32, &'static str, f64, Option<&'static str>)]) -> (Rig, Engine) {
        let rig = setup(&[CS2], displays);
        fs::write(rig.dir.join("brightness.txt"), levels).unwrap();
        run(programs);
        let engine = Engine::start(rig.app);
        (rig, engine)
    }

    /// Each made-up display's SDR white level now.
    fn sdr(rig: &Rig) -> Vec<i32> {
        hdr::all(&rig.app.data).iter().map(|d| hdr::sdr_white(&rig.app.data, d)).collect()
    }

    fn bright_state(rig: &Rig) -> Option<String> {
        fs::read_to_string(rig.dir.join("brightness.state")).ok()
    }

    /// cs2 with its own level 40, running since the start with HDR on.
    fn lit_game() -> (Rig, Engine) {
        let (rig, e) = lit("cs2.exe 40\r\n", &[LG_SDR], &[(4120, "cs2.exe", 0.1, None)]);
        assert_eq!((vec![3000], Some(BRIGHT_STATE.to_string())), (sdr(&rig), bright_state(&rig)));
        rig.lines();
        (rig, e)
    }

    #[test]
    fn a_game_with_its_own_level_gets_it_with_hdr_and_the_one_from_before_when_it_closes() {
        let (rig, mut e) = lit("cs2.exe 40\r\n", &[LG_SDR], &[(1, "explorer.exe", 900.0, None)]);
        let shown = e.snapshot();
        assert_eq!(
            (Some(40), Some(20), None),
            (shown.games[0].brightness, shown.windows_sdr_level, shown.live.brightness)
        );
        rig.lines();

        run(&[(1, "explorer.exe", 900.0, None), (4120, "cs2.exe", 0.1, None)]);
        e.on_timer(SCAN);
        assert_eq!(
            vec!["scan-detected", "launch", "hdr-on", "tracked", "grace-skip", "scan-rate"],
            names(&rig.lines()),
            "no lines of its own, as in the C# app"
        );
        assert_eq!(vec![3000], sdr(&rig), "40 is 3000, 240 nits");
        assert_eq!(
            Some(BRIGHT_STATE.to_string()),
            bright_state(&rig),
            "the display's id, the level before, the level set"
        );
        assert_eq!(Some((r"\\?\DISPLAY#LG#1".to_string(), 2000, 3000)), *rig.app.bright.lock().unwrap());
        let shown = e.snapshot();
        assert_eq!(
            (Some(40), false, Some(20)),
            (shown.live.brightness, shown.live.brightness_left, shown.windows_sdr_level),
            "Live: the game's level; Windows' own is the one from before"
        );

        // It closes: the level goes back at once (the C#'s UpdateTray after the exit), HDR after the wait.
        run(&[(1, "explorer.exe", 900.0, None)]);
        e.posted(tray::EXITED, 4120);
        assert_eq!((vec![2000], None, vec![true]), (sdr(&rig), bright_state(&rig), rig.hdr()));
        assert!(rig.app.bright.lock().unwrap().is_none() && live(&e).brightness.is_none());
        e.on_timer(GRACE);
        assert_eq!((vec![2000], vec![false]), (sdr(&rig), rig.hdr()));

        // A level the display can't read: nothing is set or written.
        let (rig, _e) = lit("cs2.exe 40\r\n", &[LG], &[(4120, "cs2.exe", 0.1, None)]);
        assert_eq!((vec![-1], None, vec![true]), (sdr(&rig), bright_state(&rig), rig.hdr()));
    }

    #[test]
    fn the_user_moving_the_slider_mid_game_takes_it_over() {
        let (rig, mut e) = lit_game();
        // Back at the level from before is not the user's: the game's again with the next change of state.
        edit_fake(&rig, "sdr=3000", "sdr=2000");
        e.update_tray();
        assert_eq!((vec![3000], Some(BRIGHT_STATE.to_string())), (sdr(&rig), bright_state(&rig)));

        edit_fake(&rig, "sdr=3000", "sdr=3500");
        e.update_tray();
        assert_eq!((vec![3500], None), (sdr(&rig), bright_state(&rig)), "left as the user set it");
        assert_eq!((None, true), (live(&e).brightness, live(&e).brightness_left));
        assert!(rig.app.bright.lock().unwrap().is_none(), "nothing for a dying thread to put back");
        e.update_tray();
        assert_eq!(vec![3500], sdr(&rig), "and not set again during the game");

        game_closes(&mut e, 4120);
        assert_eq!((vec![3500], false), (sdr(&rig), live(&e).brightness_left), "nor put back after it");
    }

    #[test]
    fn a_level_from_the_flyout_or_the_file_is_saved_and_applied_at_once() {
        let (rig, mut e) = lit("", &[LG_SDR], &[(4120, "cs2.exe", 0.1, None)]);
        let file = rig.dir.join("brightness.txt");
        let header = brightness::HEADER.join("\r\n");
        // An empty file stays as it is until a level is set; a missing one is written with its header.
        assert_eq!("", crate::testkit::text_of(&file));
        let (blank, _e2) = lit("", &[LG_SDR], &[]);
        fs::remove_file(blank.dir.join("brightness.txt")).unwrap();
        let _e2 = Engine::start(blank.app);
        assert_eq!(
            format!("\u{feff}{header}\r\n"),
            crate::testkit::text_of(&blank.dir.join("brightness.txt"))
        );

        e.send(Command::SetBrightness {
            exe: "cs2".to_string(),
            level: Some(60),
        });
        assert_eq!(
            "\u{feff}cs2.exe                             60    # Steam: Counter-Strike 2\r\n",
            crate::testkit::text_of(&file),
            "the C# app's line: the exe padded to 35, the level, the note from games.txt"
        );
        assert_eq!(
            (vec![4000], Some(r"\\?\DISPLAY#LG#1|2000|4000".to_string())),
            (sdr(&rig), bright_state(&rig))
        );
        assert_eq!(Some(60), e.snapshot().games[0].brightness);

        e.send(Command::SetBrightness {
            exe: "cs2".to_string(),
            level: Some(250),
        });
        assert_eq!(vec![6000], sdr(&rig), "at most 100");
        e.send(Command::SetBrightness {
            exe: "cs2".to_string(),
            level: None,
        });
        assert_eq!(
            ("\u{feff}".to_string(), vec![2000], None),
            (crate::testkit::text_of(&file), sdr(&rig), bright_state(&rig))
        );

        // An edit of the file applies once it has been read again, as the C# app's does.
        fs::write(&file, "# mine\r\nCS2.exe 70 %\r\n").unwrap();
        e.posted(tray::FILES_CHANGED, 0);
        e.on_timer(RELOAD);
        assert_eq!((vec![4500], Some(70)), (sdr(&rig), live(&e).brightness));
        e.send(Command::SetBrightness {
            exe: "cs2".to_string(),
            level: Some(70),
        });
        assert_eq!(
            "\u{feff}# mine\r\nCS2.exe 70 %\r\n",
            crate::testkit::text_of(&file),
            "unchanged: kept as written"
        );
    }

    #[test]
    fn a_level_left_by_a_killed_run_is_put_back_or_taken_over() {
        // No game runs: the level from before, at once.
        let rig = setup(&[CS2], &[&LG_SDR.replace("2000", "3000")]);
        fs::write(rig.dir.join("brightness.txt"), "cs2.exe 40\r\n").unwrap();
        fs::write(rig.dir.join("brightness.state"), BRIGHT_STATE).unwrap();
        run(&[]);
        let _e = Engine::start(rig.app);
        assert_eq!((vec![2000], None), (sdr(&rig), bright_state(&rig)));
        assert_eq!(
            vec!["start", "startup-revert", "revert", "scan-rate"],
            names(&rig.lines()),
            "nothing to say"
        );

        // The game still runs, with the HDR the killed run switched on: put back, then the game's again.
        let rig = setup(&[CS2], &[&LG_SDR.replace("primary sdr=2000", "on primary sdr=3000")]);
        fs::write(rig.dir.join("brightness.txt"), "cs2.exe 40\r\n").unwrap();
        fs::write(rig.dir.join("hdr.state"), "\\\\?\\DISPLAY#LG#1\r\n").unwrap();
        fs::write(rig.dir.join("brightness.state"), BRIGHT_STATE).unwrap();
        run(&[(4120, "cs2.exe", 30.0, None)]);
        let _e = Engine::start(rig.app);
        assert_eq!((vec![3000], Some(BRIGHT_STATE.to_string())), (sdr(&rig), bright_state(&rig)));

        // The user changed it since, or the display is gone: nothing to put back. An older version's key finds its
        // display in the same boot. A file that isn't one never stops the app.
        // (brightness.state, the display's level now, its level after the start)
        let cases: [(&[u8], i32, i32); 7] = [
            (b"\\\\?\\DISPLAY#LG#1|2000|3000", 3300, 3300),
            (b"\\\\?\\DISPLAY#GONE#9|2000|3000", 3000, 3000),
            (b"0:0:1|2000|3000", 3000, 2000),
            (b"", 3000, 3000),
            (b"garbage", 3000, 3000),
            (b"\\\\?\\DISPLAY#LG#1|-1|3000", 3000, 3000),
            (b"\xff\xfe|2000|\x01", 3000, 3000),
        ];
        for (n, (bytes, now, after)) in cases.into_iter().enumerate() {
            let rig = setup(&[CS2], &[&LG_SDR.replace("2000", &now.to_string())]);
            fs::write(rig.dir.join("brightness.state"), bytes).unwrap();
            run(&[]);
            let _e = Engine::start(rig.app);
            assert_eq!((vec![after], None), (sdr(&rig), bright_state(&rig)), "case {n}");
            assert_eq!(
                vec!["start", "startup-revert", "revert", "scan-rate"],
                names(&rig.lines()),
                "case {n}"
            );
        }
    }

    #[test]
    fn pause_the_recording_hold_exit_and_a_dying_thread_put_the_level_back() {
        // Pause: back at once; resume: the game's again.
        let (rig, mut e) = lit_game();
        e.send(Command::SetPaused(true));
        assert_eq!((vec![2000], None, vec![false]), (sdr(&rig), bright_state(&rig), rig.hdr()));
        e.send(Command::SetPaused(false));
        assert_eq!((vec![3000], vec![true]), (sdr(&rig), rig.hdr()));

        // Exit: back.
        e.exit();
        assert_eq!((vec![2000], None), (sdr(&rig), bright_state(&rig)));

        // A dying thread puts it back without the engine, before HDR.
        let (rig, e) = lit_game();
        let app = rig.app;
        std::thread::spawn(move || put_back(app)).join().unwrap();
        assert_eq!((vec![2000], None, vec![false]), (sdr(&rig), bright_state(&rig), rig.hdr()));
        drop(e);

        // A recorder holds HDR off: the level goes back first; when it closes, HDR and the level come back.
        let rig = setup(&[CS2], &[LG_SDR]);
        fs::write(rig.dir.join("brightness.txt"), "cs2.exe 40\r\n").unwrap();
        rig.app.data.write_int("SdrWhileRecording", 1);
        run(&[GAME]);
        let mut e = Engine::start(rig.app);
        assert_eq!(vec![3000], sdr(&rig));
        run(&[GAME, OBS]);
        e.on_timer(SCAN);
        assert_eq!((vec![2000], None, vec![false]), (sdr(&rig), bright_state(&rig), rig.hdr()));
        assert!(live(&e).brightness.is_none(), "Live: Windows' level while held");
        run(&[GAME]);
        e.on_timer(SCAN);
        assert_eq!((vec![3000], vec![true]), (sdr(&rig), rig.hdr()));

        // HDR that was on before the game: the level is set all the same, and goes back when the game closes.
        let (rig, mut e) = lit("cs2.exe 40\r\n", &[&LG_SDR.replace("hdr primary", "hdr on primary")], &[GAME]);
        assert_eq!((vec![3000], 0), (sdr(&rig), e.owned.len()));
        game_closes(&mut e, 4120);
        assert_eq!((vec![2000], vec![true]), (sdr(&rig), rig.hdr()), "the level back, HDR left on");
    }

    #[test]
    fn the_level_follows_the_game_to_another_screen() {
        let (rig, mut e) = lit("cs2.exe 40\r\n", &[LG_SDR, DELL_SDR], &[GAME]);
        assert_eq!(vec![3000, 2500], sdr(&rig));
        run(&[(4120, "cs2.exe", 3.0, Some(D2))]);
        e.last_chores = -1;
        e.on_timer(SCAN);
        assert_eq!((vec![false, true], vec![2000, 3000]), (rig.hdr(), sdr(&rig)));
        assert_eq!(Some(r"\\?\DISPLAY#DEL#2|2500|3000".to_string()), bright_state(&rig));
        game_closes(&mut e, 4120);
        assert_eq!((vec![2000, 2500], None), (sdr(&rig), bright_state(&rig)));
    }

    use crate::contract::UpdateStep;
    use crate::ui::layout::tests::{keys, lay, WORK};
    use crate::ui::layout::View;
    use crate::ui::live::{Tab, TABS};
    use crate::ui::sample;
    use crate::updater::Version;
    use std::path::Path;

    // ---- the join: the flyout's snapshot from the real engine, every command, the update ----

    /// The harness's display: the LG with its modes, a level Windows' slider is at (20) and NVIDIA's scaling at Full
    /// screen. For the stretch, at No scaling already: the C# app takes the scaling for a stretch too, and the
    /// harness's stretch shows it not taken (ScalingBack -1), which is what a driver already at No scaling gives.
    fn harness_lg(state: &str) -> String {
        let nvidia = if state == "stretch" { 3 } else { 2 };
        LG_MODES.replace("hdr primary|", &format!("hdr primary sdr=2000 nvidia={nvidia}|"))
    }

    /// The engine in one of the sample's six states (ui/sample.rs), with the harness's lists, areas, levels, Start
    /// with Windows on and version 1.9.0 offered.
    fn harness_engine(state: &str) -> (Rig, Engine) {
        let rig = setup(&HARNESS, &[&harness_lg(state)]);
        fs::write(
            rig.dir.join("resolutions.txt"),
            "cs2.exe 2368x1332\r\nvalorant.exe 2368x1332 stretch 1776x1332\r\nr5apex.exe 2304x1296@240\r\nstardewvalley.exe 1920x1080\r\n",
        )
        .unwrap();
        fs::write(
            rig.dir.join("brightness.txt"),
            "cs2.exe 40\r\ncyberpunk2077.exe 60\r\nforzahorizon5.exe 30\r\n",
        )
        .unwrap();
        rig.app
            .data
            .set_start_with_windows(true, Path::new(r"C:\Apps\HdrSwitch.exe"))
            .unwrap();
        if state == "recording" {
            rig.app.data.write_int("SdrWhileRecording", 1);
        }
        let game = match state {
            "stretch" => vec![(4120, "valorant.exe", 0.1, Some(D1))],
            "idle" => vec![],
            _ => vec![(4120, "cs2.exe", 0.1, Some(D1))],
        };
        let mut programs = game.clone();
        if state == "recording" {
            programs.push(OBS);
        }
        programs.push((9, "discord.exe", 50.0, Some(D1)));
        run(&programs);
        let mut e = Engine::start(rig.app);
        e.updates.found = Some(offered(Version(1, 9, 0)));
        match state {
            "paused" => e.send(Command::SetPaused(true)),
            "grace" => {
                run(&[(9, "discord.exe", 50.0, Some(D1))]);
                e.posted(tray::EXITED, 4120);
            }
            _ => {}
        }
        (rig, e)
    }

    fn offered(version: Version) -> updater::Release {
        updater::Release {
            version,
            exe_url: "https://example.invalid/HdrSwitch.exe".to_string(),
            sums_url: "https://example.invalid/SHA256SUMS.txt".to_string(),
            sig_url: "https://example.invalid/SHA256SUMS.txt.sig".to_string(),
        }
    }

    /// What the flyout reads, by shape: which options are set, which lists are filled, which texts are not empty.
    fn shape(s: &Snapshot) -> Vec<(&'static str, bool)> {
        let (live, app, d) = (&s.live, &s.app, s.displays.first());
        let games = |f: fn(&contract::Game) -> bool| s.games.iter().any(f);
        let active = live.active.as_ref();
        vec![
            (
                "app texts",
                [&app.version, &app.hotkey_text, &app.data_dir, &app.games_file]
                    .iter()
                    .all(|t| !t.is_empty()),
            ),
            (
                "app files",
                [&app.resolutions_file, &app.brightness_file, &app.switch_log_file]
                    .iter()
                    .all(|t| !t.is_empty()),
            ),
            ("hotkey", app.hotkey_registered),
            ("delay", s.settings.delay_secs > 0),
            ("sdr while recording", s.settings.sdr_while_recording),
            ("start with windows", s.settings.start_with_windows),
            ("paused", live.paused),
            ("hdr supported", live.hdr_supported),
            ("hdr on", live.hdr_on),
            ("hdr ours", live.hdr_ours),
            ("game", live.game.is_some()),
            ("screen", live.screen.as_ref().is_some_and(|t| !t.is_empty())),
            ("grace", live.grace_left_ms.is_some()),
            ("brightness", live.brightness.is_some()),
            ("brightness left", live.brightness_left),
            ("active", active.is_some()),
            ("active stretched", active.is_some_and(|a| a.area.is_some())),
            ("active scaling", active.is_some_and(|a| a.scaling_taken)),
            (
                "active texts",
                active.is_none_or(|a| !a.display.is_empty() && a.back.width > 0 && a.mode.width > 0),
            ),
            ("scaling stray", live.scaling_stray),
            ("recorder", live.recorder.as_ref().is_some_and(|t| !t.is_empty())),
            ("steam starting", live.steam_starting),
            ("games", s.games.len() == 10),
            (
                "game texts",
                s.games
                    .iter()
                    .all(|g| !g.exe.is_empty() && !g.name.is_empty() && !g.display.is_empty()),
            ),
            ("labels", games(|g| !g.label.is_empty())),
            ("never", games(|g| !g.hdr)),
            ("running", games(|g| g.running)),
            ("levels", games(|g| g.brightness.is_some())),
            ("areas", games(|g| g.area.is_some())),
            ("stretches", games(|g| g.stretch.is_some())),
            ("problems", games(|g| g.problem.is_some())),
            ("displays", s.displays.len() == 1),
            (
                "display texts",
                d.is_some_and(|d| !d.gdi.is_empty() && !d.name.is_empty() && d.primary),
            ),
            ("panel", d.is_some_and(|d| d.panel.is_some())),
            ("current", d.is_some_and(|d| d.current.is_some())),
            ("inches", d.is_some_and(|d| d.inches > 0.0)),
            ("modes", d.is_some_and(|d| !d.modes.is_empty())),
            ("nvidia", d.is_some_and(|d| d.nvidia)),
            ("scanning", s.scanning),
            (
                "update",
                s.update.as_ref().is_some_and(|u| !u.version.is_empty() && u.note.is_none()),
            ),
            ("notice", s.notice.is_some()),
            ("windows level", s.windows_sdr_level.is_some()),
        ]
    }

    /// Every view of the flyout that a state shows: the three tabs, and the page of the game Live is about.
    fn views(s: &Snapshot) -> Vec<View> {
        let mut views: Vec<View> = TABS.map(|tab| View { tab, ..View::default() }).to_vec();
        views.push(View {
            tab: Tab::Games,
            page: Some(s.live.game.clone().unwrap_or("cs2".to_string())),
            ..View::default()
        });
        views
    }

    fn check_join(state: &str) {
        let (_rig, e) = harness_engine(state);
        let real = e.snapshot();
        let made_up = sample::sample(state);
        assert_eq!(shape(&made_up), shape(&real), "{state}: the snapshot's shape");
        for view in views(&made_up) {
            let (want, got) = (lay(&made_up, &view, 1.0, WORK), lay(&real, &view, 1.0, WORK));
            assert_eq!(keys(&want), keys(&got), "{state}: the items of {view:?}");
        }
    }

    #[test]
    fn the_engine_gives_the_flyout_what_the_sample_running_has() {
        check_join("running");
    }

    #[test]
    fn the_engine_gives_the_flyout_what_the_sample_stretch_has() {
        check_join("stretch");
    }

    #[test]
    fn the_engine_gives_the_flyout_what_the_sample_grace_has() {
        check_join("grace");
    }

    #[test]
    fn the_engine_gives_the_flyout_what_the_sample_recording_has() {
        check_join("recording");
    }

    #[test]
    fn the_engine_gives_the_flyout_what_the_sample_paused_has() {
        check_join("paused");
    }

    #[test]
    fn the_engine_gives_the_flyout_what_the_sample_idle_has() {
        check_join("idle");
    }

    // ---- every command, as the flyout sends it: through host(), done before send returns ----

    /// The engine started as the app starts it (engine::start), with cs2 listed and running on the LG with its modes.
    fn hosted() -> Rig {
        let rig = setup(&[CS2], &[&harness_lg("running")]);
        run(&[(4120, "cs2.exe", 0.1, Some(D1)), (9, "discord.exe", 50.0, Some(D1))]);
        start(rig.app);
        rig.lines();
        rig
    }

    fn snap() -> Snapshot {
        (host().snapshot)()
    }

    fn send(command: Command) {
        (host().send)(command);
    }

    fn cs2_row() -> contract::Game {
        snap().games.into_iter().find(|g| g.exe == "cs2").unwrap()
    }

    #[test]
    fn set_paused_puts_hdr_back_and_resumes() {
        let rig = hosted();
        send(Command::SetPaused(true));
        assert_eq!(vec![false], rig.hdr(), "HDR back");
        assert!(snap().live.paused && !snap().live.hdr_on);
        assert!(names(&rig.lines()).contains(&"pause"), "a pause line in display.log");
        send(Command::SetPaused(false));
        assert_eq!(vec![true], rig.hdr());
        assert!(!snap().live.paused && snap().live.hdr_ours);
        assert!(names(&rig.lines()).contains(&"resume"));
    }

    #[test]
    fn set_sdr_while_recording_is_saved_in_the_registry() {
        let rig = hosted();
        send(Command::SetSdrWhileRecording(true));
        assert_eq!(Some(1), rig.app.data.read_int("SdrWhileRecording"));
        assert!(snap().settings.sdr_while_recording);
        send(Command::SetSdrWhileRecording(false));
        assert_eq!(Some(0), rig.app.data.read_int("SdrWhileRecording"));
        assert!(!snap().settings.sdr_while_recording);
    }

    #[test]
    fn set_delay_is_saved_in_the_registry() {
        let rig = hosted();
        send(Command::SetDelay(10));
        assert_eq!((Some(10), 10), (rig.app.data.read_int("SdrDelay"), snap().settings.delay_secs));
    }

    #[test]
    fn set_start_with_windows_writes_the_run_key_as_the_c_sharp_app() {
        let rig = hosted();
        let value = || crate::data::registry::read_text(crate::data::Hive::User, crate::data::RUN_KEY, "HDR Switch Test");
        assert!(!snap().settings.start_with_windows);
        send(Command::SetStartWithWindows(true));
        let exe = std::env::current_exe().unwrap();
        assert_eq!(Some(format!("\"{}\"", exe.display())), value(), "the exe's path in quotes");
        assert!(snap().settings.start_with_windows);
        assert_eq!(
            None,
            crate::data::registry::read_text(crate::data::Hive::User, crate::data::RUN_KEY, "HDR Switch"),
            "never the real one"
        );
        send(Command::SetStartWithWindows(false));
        assert_eq!(None, value(), "the value goes");
        assert!(!snap().settings.start_with_windows);
        send(Command::SetStartWithWindows(false));
        assert!(!rig.dir.join("error.log").exists(), "off twice is no error");
    }

    #[test]
    fn scan_for_games_shows_and_ends() {
        let rig = hosted();
        steam_games(&rig, &[(1145350, "Hades II", "Hades2.exe")]);
        send(Command::ScanForGames);
        assert!(snap().scanning, "the flyout shows it");
        with(|e| e.posted(tray::SCANNED, 0));
        assert!(!snap().scanning);
        assert!(crate::testkit::text_of(&rig.dir.join("games.txt")).contains("hades2.exe"));
        assert!(snap().games.iter().any(|g| g.exe == "hades2" && g.label == "Steam: Hades II"));
        assert_eq!(1, said().len(), "and says what it found");
    }

    #[test]
    fn set_game_hdr_adds_a_program_and_moves_a_game_to_never() {
        let rig = hosted();
        send(Command::SetGameHdr {
            exe: "discord".to_string(),
            on: true,
        });
        let file = crate::testkit::text_of(&rig.dir.join("games.txt"));
        assert!(file.contains("discord.exe"), "{file}");
        let shown = snap();
        let discord = shown.games.iter().find(|g| g.exe == "discord").unwrap();
        assert!(discord.hdr && discord.running && discord.label == "added by hand");
        send(Command::SetGameHdr {
            exe: "cs2".to_string(),
            on: false,
        });
        let file = crate::testkit::text_of(&rig.dir.join("games.txt"));
        assert!(file.contains("# Never switch HDR for these:\r\n-cs2.exe "), "{file}");
        assert!(!cs2_row().hdr);
        assert_eq!(Some("discord"), snap().live.game.as_deref(), "Live is about the game with HDR now");
    }

    #[test]
    fn set_brightness_writes_brightness_txt_and_sets_the_level() {
        let rig = hosted();
        send(Command::SetBrightness {
            exe: "cs2".to_string(),
            level: Some(45),
        });
        assert!(crate::testkit::text_of(&rig.dir.join("brightness.txt"))
            .ends_with("\r\ncs2.exe                             45    # Steam: Counter-Strike 2\r\n"));
        assert_eq!(
            (Some(45), Some(45)),
            (cs2_row().brightness, snap().live.brightness),
            "and set at once"
        );
        send(Command::SetBrightness {
            exe: "cs2".to_string(),
            level: None,
        });
        assert!(!crate::testkit::text_of(&rig.dir.join("brightness.txt")).contains("cs2.exe"));
        assert_eq!((None, None), (cs2_row().brightness, snap().live.brightness));
    }

    #[test]
    fn set_area_and_set_stretch_write_resolutions_txt_and_switch() {
        let rig = hosted();
        let file = || crate::testkit::text_of(&rig.dir.join("resolutions.txt"));
        send(Command::SetArea {
            exe: "cs2".to_string(),
            mode: Some(COMP),
        });
        assert!(
            file().contains("cs2.exe                             2368x1332@240    # Steam: Counter-Strike 2\r\n"),
            "{}",
            file()
        );
        assert_eq!((Some(COMP), Some(COMP)), (cs2_row().area, snap().live.active.map(|a| a.mode)));
        let own = Mode {
            width: 1776,
            height: 1332,
            hz: 0,
        };
        send(Command::SetStretch {
            exe: "cs2".to_string(),
            mode: Some(own),
        });
        assert!(file().contains("2368x1332@240    stretch 1776x1332  # Steam"), "{}", file());
        assert_eq!(Some(own), cs2_row().stretch);
        assert!(snap().live.active.is_some_and(|a| a.area.is_some()), "stretched over the area");
        send(Command::SetStretch {
            exe: "cs2".to_string(),
            mode: None,
        });
        assert_eq!(None, cs2_row().stretch);
        send(Command::SetArea {
            exe: "cs2".to_string(),
            mode: None,
        });
        assert!(!file().contains("cs2.exe"));
        assert_eq!((None, None), (cs2_row().area, snap().live.active));
        assert_eq!(Some(NATIVE), desktop(&rig, SCREEN_1), "the mode back");
    }

    #[test]
    fn exit_puts_everything_back_in_the_c_sharp_order() {
        let rig = hosted();
        send(Command::Exit);
        let lines = rig.lines();
        assert_eq!(Some(&"exit"), names(&lines).first(), "the exit line first: {lines:?}");
        assert_eq!((vec![false], None), (rig.hdr(), rig.state()), "HDR back, nothing left to put back");
        assert!(TIMERS.with_borrow(|timers| timers.is_empty()), "every timer stopped");
        assert!(crate::tray::sim::REMOVED.get(), "the icon gone");
        send(Command::Exit);
        assert!(rig.lines().is_empty(), "once only");
    }

    #[test]
    fn a_panic_in_the_engines_work_is_its_own_and_the_engine_carries_on() {
        let rig = hosted();
        assert_eq!(None, crate::carry_on(|| with(|_| panic!("a test's panic"))));
        send(Command::SetPaused(true));
        assert!(snap().live.paused, "the engine is free again");
        assert_eq!(vec![false], rig.hdr());
    }

    // ---- the update, through the real call sites, with a stand-in signer and server ----
    //
    // As updater.rs's own checks do elsewhere than Windows: a stand-in hash (FNV-1a) for SHA256, and a "signature"
    // that is that hash of the file, so what is fetched, compared and refused is the app's own code. The "server" is a
    // table of addresses, each check under an address of its own.

    static SERVED: Mutex<Vec<(String, Vec<u8>)>> = Mutex::new(Vec::new());

    fn stand_in_hash(data: &[u8]) -> String {
        let h = data.iter().fold(14_695_981_039_346_656_037u64, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(1_099_511_628_211)
        });
        format!("{h:016x}")
    }

    fn stand_in_sign(data: &[u8]) -> String {
        format!("signed {}", stand_in_hash(data))
    }

    fn stand_in_verify(data: &[u8], sig: &str) -> bool {
        sig == stand_in_sign(data)
    }

    fn stand_in_get(url: &str, _limit: usize) -> Result<Vec<u8>, String> {
        let served = SERVED.lock().unwrap();
        let found = served.iter().find(|(at, _)| at == url);
        found.map(|(_, bytes)| bytes.clone()).ok_or_else(|| format!("nothing at {url}"))
    }

    /// A release served under an address of its own: tagged `tag`, its checksum file built as `built`, the exe
    /// `exe` with the checksum of `summed`, signed or not. The running version is 1.6.1, its exe in the data folder.
    fn release(rig: &Rig, tag: &str, built: &str, exe: &[u8], summed: &[u8], signed: bool) -> updater::Net {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let base = format!("https://release{}.test/", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let sums = format!("# version {built}\n{}  HdrSwitch.exe\n", stand_in_hash(summed));
        let sig = if signed {
            stand_in_sign(sums.as_bytes())
        } else {
            "signed by someone else".to_string()
        };
        let asset = |name: &str| format!(r#"{{"name": "{name}", "browser_download_url": "{base}{name}"}}"#);
        let json = format!(
            r#"{{"tag_name": "v{tag}", "assets": [{}, {}, {}]}}"#,
            asset("HdrSwitch.exe"),
            asset("SHA256SUMS.txt"),
            asset("SHA256SUMS.txt.sig")
        );
        let mut served = SERVED.lock().unwrap();
        for (name, bytes) in [
            ("releases/latest", json.into_bytes()),
            ("HdrSwitch.exe", exe.to_vec()),
            ("SHA256SUMS.txt", sums.into_bytes()),
            ("SHA256SUMS.txt.sig", sig.into_bytes()),
        ] {
            served.push((format!("{base}{name}"), bytes));
        }
        fs::write(rig.dir.join("HdrSwitch.exe"), b"the running version").unwrap();
        updater::Net {
            latest: vec![format!("{base}releases/latest")],
            downloads: vec![base],
            get: stand_in_get,
            verify: stand_in_verify,
            sha256: stand_in_hash,
            current: Version(1, 6, 1),
            exe: rig.dir.join("HdrSwitch.exe"),
        }
    }

    const NEW: &[u8] = b"version 1.7.0";

    /// The engine as the app starts it, with nothing running and this release to find.
    fn updatable(tag: &str, built: &str, exe: &[u8], summed: &[u8], signed: bool) -> Rig {
        let rig = setup(&[CS2], &[LG]);
        run(&[]);
        start(rig.app);
        let net = release(&rig, tag, built, exe, summed, signed);
        with(|e| e.updates.net = Some(net));
        rig
    }

    /// The update timer ticks, and the check's thread is heard from.
    fn look_for_update() {
        with(|e| e.on_timer(UPDATE_CHECK));
        assert_eq!(Some(update::DAILY_MS), timer(UPDATE_CHECK), "the next look in a day");
        with(|e| e.posted(tray::UPDATE_CHECKED, 0));
    }

    fn step() -> Option<(UpdateStep, Option<String>)> {
        snap().update.map(|u| (u.step, u.note))
    }

    /// The download's thread is heard from: "Verifying" as it gets there, then done.
    fn downloaded() {
        with(|e| e.posted(tray::UPDATE_VERIFYING, 0));
        assert_eq!(Some((UpdateStep::Verifying, None)), step());
        with(|e| e.posted(tray::UPDATE_DOWNLOADED, 0));
    }

    fn error_log(rig: &Rig) -> String {
        crate::testkit::text_of(&rig.dir.join("error.log"))
    }

    #[test]
    fn an_update_goes_from_the_check_to_the_swap() {
        let rig = updatable("1.7.0", "1.7.0", NEW, NEW, true);
        assert_eq!(None, timer(UPDATE_CHECK), "a build without a version never looks by itself");
        look_for_update();
        assert_eq!(vec!["Version 1.7.0 is available. Click the tray icon to update."], said());
        assert_eq!(Some((UpdateStep::Ready, None)), step(), "the flyout offers it");
        assert_eq!("1.7.0", snap().update.unwrap().version);
        with(|e| e.posted(tray::UPDATE_CHECKED, 0));
        look_for_update();
        assert!(said().is_empty(), "found once: no more looks");

        send(Command::InstallUpdate);
        assert_eq!(Some((UpdateStep::Downloading, None)), step());
        send(Command::InstallUpdate);
        downloaded();
        assert_eq!(Some((UpdateStep::Restarting, None)), step(), "nothing holds it back");
        assert_eq!(Some(updater::STEP_MS as u32), timer(RESTART), "Restarting has its moment");
        with(|e| e.on_timer(RESTART));
        assert_eq!(NEW, fs::read(rig.dir.join("HdrSwitch.exe")).unwrap().as_slice(), "swapped");
        assert_eq!(
            b"the running version".as_slice(),
            fs::read(rig.dir.join("HdrSwitch.old.exe")).unwrap().as_slice()
        );
        // Here the new "exe" can't start: the C# app's path for a new version that didn't start.
        assert_eq!(vec!["Updated to 1.7.0 – restart Display Switch to finish."], said());
        assert!(error_log(&rig).contains("Update: starting the new version"), "{}", error_log(&rig));
        assert_eq!((None, None), (snap().update, timer(RESTART)));
        look_for_update();
        assert!(said().is_empty(), "installed: no more looks");
        assert!(!crate::tray::sim::CLOSED.get(), "and this copy carries on");
    }

    #[test]
    fn an_update_waits_for_the_game_the_countdown_and_steam() {
        let rig = setup(&[CS2], &[LG]);
        install_steam(&rig);
        run(&[(4120, "cs2.exe", 0.1, None)]);
        start(rig.app);
        let net = release(&rig, "1.7.0", "1.7.0", NEW, NEW, true);
        with(|e| e.updates.net = Some(net));
        look_for_update();
        said();
        send(Command::InstallUpdate);
        downloaded();
        let waits = Some((
            UpdateStep::AfterTheGame,
            Some("Downloaded and checked. It installs once the game has closed and the display is back.".to_string()),
        ));
        assert_eq!(waits, step(), "a game runs");
        assert_eq!(None, timer(RESTART));

        run(&[]);
        with(|e| e.posted(tray::EXITED, 4120));
        let chores = || {
            with(|e| {
                e.last_chores = -1;
                e.on_timer(SCAN);
            })
        };
        chores();
        assert_eq!(waits, step(), "the countdown runs");
        with(|e| play(e, 730));
        with(|e| e.on_timer(GRACE));
        chores();
        assert!(snap().live.steam_starting);
        assert_eq!(waits, step(), "Steam is starting a game");
        with(|e| e.on_timer(STEAM));
        assert!(!snap().live.steam_starting);
        chores();
        assert_eq!(
            Some(UpdateStep::Restarting),
            step().map(|s| s.0),
            "from the scan's chores, once nothing holds it"
        );

        // A game in Restarting's moment: it waits again.
        run(&[(4121, "cs2.exe", 0.1, None)]);
        with(|e| e.on_timer(SCAN));
        with(|e| e.on_timer(RESTART));
        assert_eq!(waits, step());
        assert_eq!(
            b"the running version".as_slice(),
            fs::read(rig.dir.join("HdrSwitch.exe")).unwrap().as_slice()
        );
    }

    #[test]
    fn a_release_signed_by_another_key_is_not_offered() {
        let rig = updatable("1.7.0", "1.7.0", NEW, NEW, false);
        look_for_update();
        assert_eq!((None, true), (snap().update, said().is_empty()));
        assert!(
            error_log(&rig).contains("Update to 1.7.0 not offered: the release's signature doesn't match"),
            "{}",
            error_log(&rig)
        );
    }

    #[test]
    fn a_release_built_as_another_version_is_not_offered() {
        let rig = updatable("1.7.0", "1.6.0", NEW, NEW, true);
        look_for_update();
        assert_eq!(None, snap().update);
        assert!(error_log(&rig).contains("Update to 1.7.0 not offered: the release is tagged 1.7.0 but was built as 1.6.0"));
        // Tagged older than this copy: nothing to offer, and nothing to say (the C# app's Parse gives up first).
        let rig = updatable("1.6.0", "1.6.0", NEW, NEW, true);
        look_for_update();
        assert_eq!((None, true), (snap().update, said().is_empty()));
        assert!(!rig.dir.join("error.log").exists());
    }

    #[test]
    fn a_download_that_doesnt_match_its_checksum_fails_and_changes_nothing() {
        let rig = updatable("1.7.0", "1.7.0", b"something else", NEW, true);
        look_for_update();
        said();
        send(Command::InstallUpdate);
        downloaded();
        let why = "the download doesn't match its checksum – nothing was changed.";
        assert_eq!(Some((UpdateStep::Failed, None)), step(), "the button says so for a moment");
        assert_eq!(vec![format!("Update failed: {why}")], said());
        assert_eq!(Some(updater::FAILED_MS as u32), timer(FAILED_BACK));
        with(|e| e.on_timer(FAILED_BACK));
        assert_eq!(
            Some((UpdateStep::Ready, Some(format!("Update failed: {why}")))),
            step(),
            "then the reason underneath"
        );
        assert_eq!(
            b"the running version".as_slice(),
            fs::read(rig.dir.join("HdrSwitch.exe")).unwrap().as_slice()
        );
        assert!(!rig.dir.join("HdrSwitch.old.exe").exists());

        // The button again: the reason goes while it tries.
        send(Command::InstallUpdate);
        assert_eq!(Some((UpdateStep::Downloading, None)), step());
        downloaded();
        with(|e| e.on_timer(FAILED_BACK));
    }
}
