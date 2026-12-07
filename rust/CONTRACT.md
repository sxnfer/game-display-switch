# The contract between the engine and the flyout

The engine (game detection, HDR, resolution, NVIDIA scaling, brightness, recording hold, pause, settings, files, the
tray icon and notifications) and the flyout (the panel: Live, Games, Settings) are built by two tracks at once. They
share only what is on this page, which lives in `rust/src/contract.rs`. A change here goes through the lead
orchestrator, who tells both tracks.

In the C# app the flyout is part of the same class as the engine and reads its fields directly; `Flyout.cs`,
`FlyoutGames.cs` and `FlyoutModel.cs` say where. Here the flyout reads one plain value, a `Snapshot`, and sends
`Command`s. Both sides run on the one UI thread, as in C#, so every call below is an ordinary function call that
returns before the next line runs. There is no channel, no trait and no callback object.

## Who calls whom

```rust
// The engine gives the flyout these three functions (plain `fn` pointers to free functions) when it starts it.
pub struct Host {
    /// Everything the flyout shows, read afresh. Called when the flyout opens, after every command it sends, and on
    /// `ui::sync()`. May ask Windows and the driver (display modes, HDR state), as the C# flyout does on each rebuild.
    pub snapshot: fn() -> Snapshot,
    /// Does it, completely, before returning (files saved, displays switched), as the C# click handlers do
    /// (`app.SetPaused(..); Rebuild();`). The flyout then calls `snapshot` and rebuilds from the real state.
    pub send: fn(Command),
    /// The programs that have a window right now (`WindowedApps()`), for "add a program". Exes without `.exe`, sorted.
    pub programs: fn() -> Vec<String>,
}

// The flyout gives the engine these (free functions in `ui`, state in a thread-local).
pub fn ui::start(host: Host);                 // once, at start-up; creates nothing visible
pub fn ui::toggle();                          // the tray icon was clicked (either button), or `--open`
pub fn ui::sync();                            // something changed: rebuild if the flyout is showing, else nothing
pub fn ui::stop();                            // on exit
pub fn ui::render(args: &[String]) -> i32;    // `--render-flyout`: draws made-up state to a PNG; never touches Host
```

- The engine calls `ui::sync()` wherever the C# engine calls `flyout.Sync()` (the end of `UpdateTray`, each update
  step, a merged scan). It carries nothing; the flyout calls `snapshot`.
- The tray icon's window calls `ui::toggle()` on a click of either button, on `--open` (half a second after the
  start, as the C# app) and, in a test run, on the registered message `HdrSwitch.TestToggle`.
- The tray icon, its tooltip, Windows notifications, the "already running" box, the pause hotkey: the engine's.
- The flyout's window, drawing, input, keyboard, accessibility, animation, theme, where it sits on screen, opening
  Notepad, Explorer or the switch log (it gets the paths in `AppInfo` and looks at the log file itself), and trimming
  the working set after it hides: the flyout's.
- Shared helpers both sides may call: `guard::log`, `switchlog`, and the plain functions in `contract.rs`.

## The data (`rust/src/contract.rs`, verbatim)

```rust
/// A display mode. `hz` 0: no rate given (a profile without `@`), meaning the desktop's current rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Mode {
    pub width: i32,
    pub height: i32,
    pub hz: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub app: AppInfo,
    pub settings: Settings,
    pub live: Live,
    /// The library: every exe on the HDR list, on the never list, or with a competitive area. Unsorted.
    pub games: Vec<Game>,
    /// Every connected display.
    pub displays: Vec<Display>,
    /// A game scan is under way.
    pub scanning: bool,
    /// A newer release, once one was found.
    pub update: Option<Update>,
    /// The latest setup hint (`TrayApp.notice`).
    pub notice: Option<String>,
    /// Windows' own SDR content brightness, 0..=100, by `ReadWindowsLevel`'s rule; `None`: unknown.
    pub windows_sdr_level: Option<i32>,
}

/// Fixed for the run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppInfo {
    pub version: String,          // `Updater.CurrentText`
    pub hotkey_text: String,      // "Ctrl+Alt+H"
    pub hotkey_registered: bool,  // false: another program has it
    pub data_dir: String,         // the data folder, as shown and opened
    pub games_file: String,
    pub resolutions_file: String,
    pub brightness_file: String,
    pub switch_log_file: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub delay_secs: i32,          // one of `DELAY_CHOICES`, or what the registry holds
    pub sdr_while_recording: bool,
    pub start_with_windows: bool,
}

/// The waits the Settings tab offers (`TrayApp.DelayChoices`).
pub const DELAY_CHOICES: [i32; 4] = [3, 10, 30, 60];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    pub paused: bool,
    pub hdr_supported: bool,        // some display can do HDR
    pub hdr_on: bool,               // some display has HDR on
    pub hdr_ours: bool,             // this app turned a display's HDR on
    /// The exe of the running game Live is about: the first one on the HDR list, else the first with an area, else
    /// the first (the choice `Flyout.Snapshot()` makes). `None`: no followed game runs.
    pub game: Option<String>,
    /// The monitor in play: the one whose HDR is ours, else the one the competitive mode is on.
    pub screen: Option<String>,
    /// The countdown back to SDR or the saved mode: milliseconds left when this snapshot was made. `None`: not
    /// counting. The flyout counts down from the moment it got the snapshot.
    pub grace_left_ms: Option<i32>,
    pub brightness: Option<i32>,    // the SDR level this app set, 0..=100
    pub brightness_left: bool,      // the user moved Windows' slider during the game: left alone
    pub active: Option<ActiveMode>, // the competitive mode set right now
    pub scaling_stray: bool,        // an NVIDIA "No scaling" from before is still to be put back
    pub recorder: Option<String>,   // the shown name of the recorder that runs ("OBS Studio")
    /// Steam's Play was pressed for a game on the lists, and its process is yet to appear (up to a minute): an
    /// update waits, as while a game runs (`UpdateMustWait`).
    pub steam_starting: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActiveMode {
    pub display: String,     // GDI name: `Display.gdi`
    pub mode: Mode,          // the desktop mode set
    pub area: Option<Mode>,  // `Some`: `mode` is stretched over this area. `None`: `mode` is the area, shown 1:1
    pub back: Mode,          // the saved mode it returns to
    pub scaling_taken: bool, // this app set NVIDIA's scaling to No scaling for it
    pub stretch_lost: bool,  // a stretch was replaced since (`StretchLost()`)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Game {
    pub exe: String,             // the key, as in games.txt after `Proc.Normalize`: "cs2"
    pub name: String,            // `DisplayName`: "Counter-Strike 2", or the exe name
    pub label: String,           // `LabelOf`: "Steam: Counter-Strike 2", "added by hand", or ""
    pub hdr: bool,               // on the HDR list. false: never, or it only has an area
    pub running: bool,
    pub brightness: Option<i32>, // its own SDR level, 0..=100
    pub area: Option<Mode>,      // its competitive area (the profile)
    pub stretch: Option<Mode>,   // its stretch, only when it fits the area (`StretchOf`)
    pub problem: Option<String>, // the latest notice about this game's own switch (`ProblemOf`)
    pub display: String,         // GDI name of the display its resolution goes on (`TargetGdiFor`)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Display {
    pub gdi: String,           // `\\.\DISPLAY1`
    pub name: String,          // `Hdr.FriendlyName`: "LG 27GR95QE"
    pub primary: bool,
    pub panel: Option<Mode>,   // the panel's native size (`Resolution.Read`: TargetW × TargetH); hz unused
    pub current: Option<Mode>, // the desktop mode now (`Resolution.Current`)
    pub inches: f64,           // the diagonal from the EDID; 0: unknown
    pub modes: Vec<Mode>,      // every size at every rate it offers (`Resolution.Modes`)
    pub nvidia: bool,          // an NVIDIA driver runs it (`Nvidia.Scaling(gdi) >= 0`)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,      // "1.9.0"
    pub step: UpdateStep,
    pub note: Option<String>, // `UpdateNote`: "Update failed: …", or the downloaded-and-checked line
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateStep {
    Ready,        // offered: the button says Update
    Downloading,
    Verifying,
    Restarting,
    AfterTheGame, // downloaded and checked; waits for the game
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    SetPaused(bool),
    SetSdrWhileRecording(bool),
    SetDelay(i32),
    SetStartWithWindows(bool),
    /// Look for games again, in the background (`ScanInBackground(true)`); `ui::sync()` follows when it is done.
    ScanForGames,
    InstallUpdate,
    Exit,
    /// `Add` (on) or `Remove` (never) for a game in the library; `Add` also for a program picked from the list.
    SetGameHdr { exe: String, on: bool },
    /// `None`: use Windows' level.
    SetBrightness { exe: String, level: Option<i32> },
    /// `SetProfile`. `None`: off.
    SetArea { exe: String, mode: Option<Mode> },
    /// `SetStretch`. `None`: off.
    SetStretch { exe: String, mode: Option<Mode> },
}

/// The GPU's scaler only enlarges, so a stretched resolution has to lie inside the area and not be the area
/// (`TrayApp.Fits`).
pub fn fits(own: Mode, area: Mode) -> bool { /* ported with its checks */ }

/// The wanted rate if the size has it, else one Hz above or below it, else 0 (`Fallback.Near`).
pub fn near(wanted: i32, rates: &[i32]) -> i32 { /* ported with its checks */ }
```

Everything else the C# flyout computes stays computed in the flyout from these values: the tab to open on
(`OpeningTab(live.game.is_some(), paused || grace_left_ms.is_some() || recorder.is_some(), last)`), `LiveLayers`,
`LiveStatus`, `GameRecipe`, `GameCards`, `SizeRows`, `SetupHint` (whether a size is offered comes from
`Display.modes` with `near`), `AreaPreview`, the countdown text.

## Rules

1. `snapshot()` never changes anything and never fails: what cannot be read is `None`, empty or `false`.
2. After `send(cmd)` returns, `snapshot()` shows the result of `cmd`. A command that cannot be carried out (a
   read-only file, a refused switch) leaves the old state, and the reason is in `error.log` or a notice.
3. Exes are compared as `games.txt` holds them (`Proc.Normalize`: lower case, no `.exe`).
4. Sizes and rates are `i32` everywhere, as in C#, so the ported checks keep their numbers.
5. The fixture the flyout is built against is the made-up state of the C# render harness (`TrayApp.RenderFlyout`,
   `Flyout.Sample`): `ui::sample(state) -> Snapshot` for `running`, `stretch`, `grace`, `recording`, `paused` and idle.
   The engine side is checked against the same values: a unit test builds the engine state the harness describes and
   compares `snapshot()` with it field by field at the join.
