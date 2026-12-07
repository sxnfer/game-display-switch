//! The contract between the engine and the flyout (rust/CONTRACT.md): the one value the flyout reads, the commands
//! it sends, and the plain functions both sides share. A change here goes through the lead orchestrator.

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
    pub version: String,         // `Updater.CurrentText`
    pub hotkey_text: String,     // "Ctrl+Alt+H"
    pub hotkey_registered: bool, // false: another program has it
    pub data_dir: String,        // the data folder, as shown and opened
    pub games_file: String,
    pub resolutions_file: String,
    pub brightness_file: String,
    pub switch_log_file: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub delay_secs: i32, // one of `DELAY_CHOICES`, or what the registry holds
    pub sdr_while_recording: bool,
    pub start_with_windows: bool,
}

/// The waits the Settings tab offers (`TrayApp.DelayChoices`).
pub const DELAY_CHOICES: [i32; 4] = [3, 10, 30, 60];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    pub paused: bool,
    pub hdr_supported: bool, // some display can do HDR
    pub hdr_on: bool,        // some display has HDR on
    pub hdr_ours: bool,      // this app turned a display's HDR on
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
    pub exe: String,   // the key, as in games.txt after `Proc.Normalize`: "cs2"
    pub name: String,  // `DisplayName`: "Counter-Strike 2", or the exe name
    pub label: String, // `LabelOf`: "Steam: Counter-Strike 2", "added by hand", or ""
    pub hdr: bool,     // on the HDR list. false: never, or it only has an area
    pub running: bool,
    pub brightness: Option<i32>, // its own SDR level, 0..=100
    pub area: Option<Mode>,      // its competitive area (the profile)
    pub stretch: Option<Mode>,   // its stretch, only when it fits the area (`StretchOf`)
    pub problem: Option<String>, // the latest notice about this game's own switch (`ProblemOf`)
    pub display: String,         // GDI name of the display its resolution goes on (`TargetGdiFor`)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Display {
    pub gdi: String,  // `\\.\DISPLAY1`
    pub name: String, // `Hdr.FriendlyName`: "LG 27GR95QE"
    pub primary: bool,
    pub panel: Option<Mode>,   // the panel's native size (`Resolution.Read`: TargetW × TargetH); hz unused
    pub current: Option<Mode>, // the desktop mode now (`Resolution.Current`)
    pub inches: f64,           // the diagonal from the EDID; 0: unknown
    pub modes: Vec<Mode>,      // every size at every rate it offers (`Resolution.Modes`)
    pub nvidia: bool,          // an NVIDIA driver runs it (`Nvidia.Scaling(gdi) >= 0`)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String, // "1.9.0"
    pub step: UpdateStep,
    pub note: Option<String>, // `UpdateNote`: "Update failed: …", or the downloaded-and-checked line
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateStep {
    Ready, // offered: the button says Update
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
    SetGameHdr {
        exe: String,
        on: bool,
    },
    /// `None`: use Windows' level.
    SetBrightness {
        exe: String,
        level: Option<i32>,
    },
    /// `SetProfile`. `None`: off.
    SetArea {
        exe: String,
        mode: Option<Mode>,
    },
    /// `SetStretch`. `None`: off.
    SetStretch {
        exe: String,
        mode: Option<Mode>,
    },
}

/// The GPU's scaler only enlarges, so a stretched resolution has to lie inside the area and not be the area
/// (`TrayApp.Fits`).
pub fn fits(own: Mode, area: Mode) -> bool {
    own.width <= area.width && own.height <= area.height && (own.width < area.width || own.height < area.height)
}

/// The wanted rate if the size has it, else one Hz above or below it, else 0 (`Fallback.Near`).
pub fn near(wanted: i32, rates: &[i32]) -> i32 {
    if wanted <= 0 {
        return 0;
    }
    [wanted, wanted.wrapping_add(1), wanted - 1]
        .into_iter()
        .find(|rate| rates.contains(rate))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(width: i32, height: i32) -> Mode {
        Mode { width, height, hz: 0 }
    }

    #[test]
    fn a_stretch_lies_inside_its_area_and_is_not_the_area() {
        let area = size(2368, 1332);
        assert!(fits(size(1776, 1332), area), "narrower, as high: the scaler enlarges it");
        assert!(fits(size(2368, 1080), area), "as wide, lower");
        assert!(fits(size(1280, 960), area), "smaller both ways");
        assert!(!fits(area, area), "the area itself is nothing to stretch");
        assert!(
            !fits(size(2560, 1332), area) && !fits(size(1776, 1440), area),
            "wider or higher: the scaler only enlarges"
        );
        assert!(
            fits(
                Mode {
                    hz: 240,
                    ..size(1776, 1332)
                },
                Mode { hz: 60, ..area }
            ),
            "the rates play no part"
        );
    }

    #[test]
    fn a_rate_is_the_wanted_one_or_one_hz_off() {
        assert_eq!(240, near(240, &[60, 144, 240]), "the wanted rate if the size has it");
        assert_eq!(240, near(239, &[60, 240]), "else one Hz above");
        assert_eq!(239, near(240, &[60, 239]), "or one below");
        assert_eq!(240, near(240, &[239, 240, 241]), "the wanted one before its neighbours");
        assert_eq!(241, near(240, &[239, 241]), "the one above before the one below");
        assert_eq!(0, near(240, &[60, 144, 238]), "two off is not near");
        assert_eq!(0, near(240, &[]), "no rates, no rate");
        assert_eq!(0, near(0, &[0, 1, 60]), "no rate wanted: none");
        assert_eq!(0, near(-1, &[-1, 0]), "nor a negative one");
    }
}
