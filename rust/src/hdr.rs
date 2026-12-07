//! Windows HDR, per display: which displays there are, which can do HDR and have it on, and switching it. Also the
//! plain rules around it: which display a game's HDR belongs on, what hdr.state holds, and how often a switch that
//! Windows refuses is tried again.
//!
//! In a test run (HDRSWITCH_DATA set) a file `displays.fake` in the data folder stands in for the real displays, so
//! the whole switch can be watched on a PC without an HDR screen; elsewhere than Windows it is the only displays
//! there are. A line of it: `\\.\DISPLAY1|\\?\DISPLAY#FAKE#1|Fake HDR|hdr on primary sdr=3000 nvidia=2` (GDI name,
//! device path, the monitor's name, then any of: hdr = can do HDR, on, primary, refuse = Windows refuses to switch
//! it, sdr=N = its SDR white level in Windows' raw unit (1000 is 80 nits; without it the level can't be read or set),
//! nvidia=N = NVIDIA's scaling setting (2 Full screen, 3 No scaling; without it, or with anything but a number, there
//! is no NVIDIA driver for it), refuse-nvidia = the driver refuses to change that setting), and optionally a fifth
//! field: the display's modes, for the competitive resolution (described in resolution.rs). A display without one has
//! no modes in a test run: a test run never sets a real display's mode. The app writes a level or setting it changes
//! back to the line; a script plays "the user moved the slider" or "changed the setting" by writing another number.

use std::collections::HashMap;

use crate::data::Data;
use crate::games::ignore_case;
use crate::guard;

/// A switch Windows refuses is tried this many times.
pub const HDR_TRIES: i32 = 3;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Display {
    /// The adapter (the high and low half of its LUID) and the target on it. For this boot only: the adapter's
    /// LUID changes with every start of Windows.
    pub adapter: (i32, u32),
    pub target: u32,
    /// \\.\DISPLAY1
    pub gdi: String,
    /// HDR can be turned on.
    pub supported: bool,
    /// HDR is on.
    pub on: bool,
    /// The monitor's device path (\\?\DISPLAY#DEL41B8#…#{…}), which names the monitor and the port it is on. Empty
    /// until `names` has read it, or when it can't be read.
    pub path: String,
}

impl Display {
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.adapter.0, self.adapter.1, self.target)
    }

    /// The same display, in this boot.
    pub fn same(&self, other: &Display) -> bool {
        self.adapter == other.adapter && self.target == other.target
    }

    /// Who the display is across reboots, for the app's .state files: its device path. The GDI name if the path
    /// can't be read; that one can change between boots, but is the best there is then.
    pub fn id(&self) -> String {
        match (self.path.is_empty(), self.gdi.is_empty()) {
            (false, _) => self.path.clone(),
            (true, false) => self.gdi.clone(),
            (true, true) => self.key(),
        }
    }

    /// This is the display named: by its id, its GDI name, or its key (a .state file from an older version, read in
    /// the same boot).
    pub fn is(&self, id_or_name: &str) -> bool {
        let named = ignore_case(id_or_name);
        !id_or_name.is_empty() && (ignore_case(&self.id()) == named || ignore_case(&self.gdi) == named || self.key() == id_or_name)
    }
}

/// The display HDR goes on when a game has no screen of its own yet: the main one if it can do HDR, otherwise the
/// first one that can.
pub fn primary<'a>(all: &'a [Display], primary_gdi: &str) -> Option<&'a Display> {
    let mut capable = all.iter().filter(|d| d.supported);
    capable.clone().find(|d| d.gdi == primary_gdi).or_else(|| capable.next())
}

/// Which displays to switch, given the screens the HDR games' windows are on (None: no window yet): (on, off). A
/// screen with a game that can do HDR gets it. One this app switched (owned) goes back only when every game's
/// screen is known, so HDR never goes off under a game that is still starting.
pub fn plan_screens(game_screens: &[Option<String>], all: &[Display], owned: &[Display]) -> (Vec<Display>, Vec<Display>) {
    let mut wanted: Vec<&Display> = Vec::new();
    let mut unsure = false;
    for screen in game_screens {
        match screen.as_ref().and_then(|gdi| all.iter().find(|d| d.gdi == *gdi)) {
            Some(d) if d.supported => wanted.push(d),
            _ => unsure = true, // no window yet, or on a screen without HDR: leave HDR where it is for that game
        }
    }
    if wanted.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let is_wanted = |d: &Display| wanted.iter().any(|w| w.same(d));
    let on = all.iter().filter(|d| is_wanted(d) && !d.on).cloned().collect();
    if unsure {
        return (on, Vec::new());
    }
    let ours = |d: &Display| owned.iter().any(|o| o.same(d));
    (on, all.iter().filter(|d| !is_wanted(d) && d.on && ours(d)).cloned().collect())
}

// ---- hdr.state ----
//
// Which displays this app switched to HDR is kept in hdr.state, one display per line (its id, which stays the same
// across reboots). Written after HDR went on and after it went off, so a crash in between errs towards not owning:
// HDR it can't be sure it switched is never switched off.

/// hdr.state: one display id per line, each once.
pub fn format_hdr_state<'a>(ids: impl IntoIterator<Item = &'a str>) -> String {
    let lines: Vec<&str> = ids.into_iter().collect();
    parse_hdr_state(&lines.join("\n")).iter().map(|id| format!("{id}\r\n")).collect()
}

/// The display ids in hdr.state, each once, in order. Blank lines, notes (#) and lines no display could have as its
/// id (control characters, far too long) are skipped; an id that matches no display now is simply never matched.
// Why: .NET's Trim() takes Unicode white space off both ends, as str::trim does; its Length counts UTF-16 units.
pub fn parse_hdr_state(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let id = raw.trim();
        let no_id = id.is_empty() || id.encode_utf16().count() > 512 || id.starts_with('#') || id.chars().any(char::is_control);
        if !no_id && !ids.iter().any(|seen| ignore_case(seen) == ignore_case(id)) {
            ids.push(id.to_string());
        }
    }
    ids
}

// ---- switches Windows refuses ----

/// Counts refusals per key ("on|game|display", "off|display"), against a budget. Keys ignore case.
pub struct Tries {
    failed: HashMap<Vec<u16>, i32>,
    budget: i32,
}

impl Tries {
    pub fn new(budget: i32) -> Tries {
        Tries {
            failed: HashMap::new(),
            budget,
        }
    }

    pub fn count(&self, key: &str) -> i32 {
        self.failed.get(&ignore_case(key)).copied().unwrap_or(0)
    }

    /// Another try is allowed.
    pub fn may(&self, key: &str) -> bool {
        self.count(key) < self.budget
    }

    /// A try failed. Returns how many have now.
    pub fn fail(&mut self, key: &str) -> i32 {
        let n = self.count(key) + 1;
        self.failed.insert(ignore_case(key), n);
        n
    }

    pub fn clear(&mut self, key: &str) {
        self.failed.remove(&ignore_case(key));
    }

    pub fn clear_prefix(&mut self, prefix: &str) {
        let prefix = ignore_case(prefix);
        self.failed.retain(|key, _| !key.starts_with(&prefix));
    }

    /// Some key with this prefix has failed and may be tried again.
    pub fn any_left(&self, prefix: &str) -> bool {
        let prefix = ignore_case(prefix);
        self.failed.iter().any(|(key, &n)| n < self.budget && key.starts_with(&prefix))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Off {
    /// Windows switched it to SDR: no longer ours.
    Done,
    /// Refused, but the display is gone or its HDR is off already: nothing left to switch, no longer ours.
    Gone,
    /// Refused, HDR still on: stays ours, the scan tries again.
    Retry,
    /// Refused HDR_TRIES times: stays ours, the scan stops; tried again when something next sends it back.
    Rest,
}

/// What a try at switching one of our displays back to SDR comes to. failures: refusals so far, this one included.
pub fn after_off(ok: bool, still_on: bool, failures: i32) -> Off {
    match (ok, still_on) {
        (true, _) => Off::Done,
        (false, false) => Off::Gone,
        (false, true) if failures >= HDR_TRIES => Off::Rest,
        (false, true) => Off::Retry,
    }
}

// ---- the displays themselves ----

/// Every connected display.
pub fn all(data: &Data) -> Vec<Display> {
    match fake(data) {
        Some(fakes) => fakes.into_iter().map(|f| f.display).collect(),
        None => win::all(),
    }
}

/// Switches a display's HDR. False if Windows refused.
pub fn set(data: &Data, display: &Display, on: bool) -> bool {
    let Some(mut fakes) = fake(data) else {
        return win::set(display, on);
    };
    match fakes.iter_mut().find(|f| f.display.same(display) && !f.refuse) {
        Some(f) => f.display.on = on,
        None => return false,
    }
    write_fakes(data, &fakes)
}

fn write_fakes(data: &Data, fakes: &[Fake]) -> bool {
    let lines: Vec<String> = fakes.iter().map(Fake::line).collect();
    std::fs::write(data.dir.join(FAKE_FILE), lines.join("\r\n")).is_ok()
}

/// A made-up display's modes field ("" if it has none, or there is no such display), if made-up displays stand in for
/// the real ones.
pub fn fake_modes(data: &Data, gdi: &str) -> Option<String> {
    let fakes = fake(data)?;
    Some(
        fakes
            .into_iter()
            .find(|f| f.display.gdi == gdi)
            .map(|f| f.modes)
            .unwrap_or_default(),
    )
}

/// Writes a made-up display's modes field back.
pub fn write_fake_modes(data: &Data, gdi: &str, modes: &str) {
    let Some(mut fakes) = fake(data) else { return };
    if let Some(f) = fakes.iter_mut().find(|f| f.display.gdi == gdi) {
        f.modes = modes.to_string();
        write_fakes(data, &fakes);
    }
}

/// The display's SDR white level, Windows' "SDR content brightness", in its raw unit (1000 = 80 nits), or -1.
pub fn sdr_white(data: &Data, display: &Display) -> i32 {
    match fake(data) {
        Some(fakes) => fakes.iter().find(|f| f.display.same(display)).map_or(-1, |f| f.sdr),
        None => win::sdr_white(display),
    }
}

/// Sets the SDR white level, as Windows' own slider does. False if Windows refused.
pub fn set_sdr_white(data: &Data, display: &Display, level: i32) -> bool {
    let Some(mut fakes) = fake(data) else {
        return win::set_sdr_white(display, level);
    };
    match fakes.iter_mut().find(|f| f.display.same(display) && f.sdr >= 0) {
        Some(f) => f.sdr = level,
        None => return false,
    }
    write_fakes(data, &fakes)
}

/// The made-up display's NVIDIA scaling setting (-1: none, or no such display), if made-up displays stand in for the
/// real ones.
pub fn fake_scaling(data: &Data, gdi: &str) -> Option<i32> {
    Some(fake(data)?.iter().find(|f| f.display.gdi == gdi).map_or(-1, |f| f.nvidia))
}

/// Sets the made-up display's NVIDIA scaling setting, if made-up displays stand in for the real ones: false for one
/// without the setting, or one that refuses it.
pub fn set_fake_scaling(data: &Data, gdi: &str, scaling: i32) -> Option<bool> {
    let mut fakes = fake(data)?;
    match fakes.iter_mut().find(|f| f.display.gdi == gdi && f.nvidia >= 0 && !f.refuse_nvidia) {
        Some(f) => f.nvidia = scaling,
        None => return Some(false),
    }
    Some(write_fakes(data, &fakes))
}

/// The display with its device path read, so a .state file's id finds it (the C#'s Display.Id reads it on demand).
pub fn identified(data: &Data, mut display: Display) -> Display {
    if display.path.is_empty() {
        display.path = names(data, &display).1;
    }
    display
}

/// The main display's GDI name (.NET's Screen.PrimaryScreen.DeviceName).
pub fn primary_gdi(data: &Data) -> String {
    match fake(data) {
        Some(fakes) => fakes.into_iter().find(|f| f.primary).map(|f| f.display.gdi).unwrap_or_default(),
        None => win::primary_gdi(),
    }
}

/// The monitor's own name ("LG 27GR95QE", from its EDID; None if it can't be read) and its device path ("" then).
pub fn names(data: &Data, display: &Display) -> (Option<String>, String) {
    match fake(data) {
        Some(fakes) => match fakes.into_iter().find(|f| f.display.same(display)) {
            Some(f) => (Some(f.name).filter(|name| !name.is_empty()), f.display.path),
            None => (None, String::new()),
        },
        None => win::names(display),
    }
}

const FAKE_FILE: &str = "displays.fake";

struct Fake {
    display: Display,
    name: String,
    primary: bool,
    refuse: bool,
    modes: String,
    /// The SDR white level, and NVIDIA's scaling setting; -1: none.
    sdr: i32,
    nvidia: i32,
    refuse_nvidia: bool,
}

impl Fake {
    fn line(&self) -> String {
        let flags = [
            (self.display.supported, "hdr"),
            (self.display.on, "on"),
            (self.primary, "primary"),
            (self.refuse, "refuse"),
            (self.refuse_nvidia, "refuse-nvidia"),
        ];
        let mut flags: Vec<String> = flags.iter().filter(|(set, _)| *set).map(|(_, word)| word.to_string()).collect();
        flags.extend((self.sdr >= 0).then(|| format!("sdr={}", self.sdr)));
        flags.extend((self.nvidia >= 0).then(|| format!("nvidia={}", self.nvidia)));
        let line = format!("{}|{}|{}|{}", self.display.gdi, self.display.path, self.name, flags.join(" "));
        if self.modes.is_empty() {
            line
        } else {
            format!("{line}|{}", self.modes)
        }
    }
}

/// The made-up displays, if they stand in for the real ones: never in a real run on Windows; always elsewhere.
fn fake(data: &Data) -> Option<Vec<Fake>> {
    if cfg!(windows) && !data.test {
        return None;
    }
    let Ok(lines) = guard::read_lines(&data.dir.join(FAKE_FILE)) else {
        return (!cfg!(windows)).then(Vec::new);
    };
    let fake = |line: &String| {
        let fields: Vec<&str> = line.split('|').collect();
        let (gdi, path, name, flags, modes) = match fields[..] {
            [gdi, path, name, flags] => (gdi, path, name, flags, ""),
            [gdi, path, name, flags, modes] => (gdi, path, name, flags, modes),
            _ => return None,
        };
        let has = |flag: &str| flags.split_whitespace().any(|word| word == flag);
        let number = |key: &str| {
            let mut values = flags.split_whitespace().filter_map(|word| word.strip_prefix(key));
            values.find_map(|n| n.parse::<i32>().ok()).filter(|n| *n >= 0).unwrap_or(-1)
        };
        Some(Fake {
            display: Display {
                adapter: (0, 0),
                target: 0,
                gdi: gdi.to_string(),
                supported: has("hdr"),
                on: has("on"),
                path: path.to_string(),
            },
            name: name.to_string(),
            primary: has("primary"),
            refuse: has("refuse"),
            modes: modes.trim().to_string(),
            sdr: number("sdr="),
            nvidia: number("nvidia="),
            refuse_nvidia: has("refuse-nvidia"),
        })
    };
    let mut fakes: Vec<Fake> = lines.iter().filter_map(fake).collect();
    // Numbered among themselves: a display is the same one after the file is written again without its notes.
    for (at, fake) in fakes.iter_mut().enumerate() {
        fake.display.target = at as u32 + 1;
    }
    Some(fakes)
}

/// Elsewhere than Windows there are only the made-up displays, so these are never reached.
#[cfg(not(windows))]
mod win {
    use super::Display;

    pub fn all() -> Vec<Display> {
        Vec::new()
    }

    pub fn set(_: &Display, _: bool) -> bool {
        false
    }

    pub fn primary_gdi() -> String {
        String::new()
    }

    pub fn names(_: &Display) -> (Option<String>, String) {
        (None, String::new())
    }

    pub fn sdr_white(_: &Display) -> i32 {
        -1
    }

    pub fn set_sdr_white(_: &Display, _: i32) -> bool {
        false
    }
}

/// The Windows display configuration API.
#[cfg(windows)]
mod win {
    use super::Display;
    use windows::Win32::Devices::Display::{
        DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
        DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
        DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
        DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
        DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
    };
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LUID, POINT};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY};

    // The device info types the `windows` crate has no names for yet (wingdi.h, Windows 11 24H2).
    const GET_ADVANCED_COLOR_INFO: i32 = 9;
    const SET_ADVANCED_COLOR_STATE: i32 = 10;
    const GET_ADVANCED_COLOR_INFO_2: i32 = 15;
    const SET_HDR_STATE: i32 = 16;
    const SET_SDR_WHITE_LEVEL: i32 = 0xFFFF_FFEE_u32 as i32;

    /// What Windows' SDR content brightness slider sends: the header, the level, and whether it is the final one.
    #[repr(C)]
    struct SetWhite {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        level: u32,
        last: u8,
    }

    /// DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2; without `active` it is DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO.
    #[repr(C)]
    #[derive(Default)]
    struct Colour {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        value: u32,
        encoding: u32,
        bits: u32,
        active: u32,
    }

    /// DISPLAYCONFIG_SET_HDR_STATE and DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE: the header and one bit.
    #[repr(C)]
    struct State {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        value: u32,
    }

    fn header(kind: i32, size: usize, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
        DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(kind),
            size: size as u32,
            adapterId: adapter,
            id,
        }
    }

    fn luid(display: &Display) -> LUID {
        LUID {
            HighPart: display.adapter.0,
            LowPart: display.adapter.1,
        }
    }

    /// Text in a fixed array, up to its NUL.
    fn text(units: &[u16]) -> String {
        String::from_utf16_lossy(&units[..units.iter().position(|&c| c == 0).unwrap_or(units.len())])
    }

    pub fn all() -> Vec<Display> {
        for _ in 0..3 {
            let (mut path_count, mut mode_count) = (0u32, 0u32);
            // SAFETY: both counts are plain numbers for Windows to fill in.
            if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) } != ERROR_SUCCESS {
                break;
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count.max(1) as usize];
            // SAFETY: each array is as long as the count passed with it, and both outlive the call.
            let read = unsafe {
                QueryDisplayConfig(
                    QDC_ONLY_ACTIVE_PATHS,
                    &mut path_count,
                    paths.as_mut_ptr(),
                    &mut mode_count,
                    modes.as_mut_ptr(),
                    None,
                )
            };
            if read == ERROR_INSUFFICIENT_BUFFER {
                continue; // a display was added meanwhile
            }
            if read != ERROR_SUCCESS {
                break;
            }
            paths.truncate(path_count as usize);
            return paths.iter().map(display).collect();
        }
        Vec::new()
    }

    fn display(path: &DISPLAYCONFIG_PATH_INFO) -> Display {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME.0,
                size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(),
                path.sourceInfo.adapterId,
                path.sourceInfo.id,
            ),
            ..Default::default()
        };
        // SAFETY: the packet starts with its header, which gives its own size, and lives for the call.
        let named = unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } == 0;
        let mut display = Display {
            adapter: (path.targetInfo.adapterId.HighPart, path.targetInfo.adapterId.LowPart),
            target: path.targetInfo.id,
            gdi: if named { text(&source.viewGdiDeviceName) } else { String::new() },
            ..Default::default()
        };
        read(&mut display);
        display
    }

    /// Whether the display can do HDR and has it on.
    fn read(display: &mut Display) {
        // Windows 11 24H2 and later answer the second version of the question; older ones only the first.
        let mut colour = Colour {
            header: header(GET_ADVANCED_COLOR_INFO_2, size_of::<Colour>(), luid(display), display.target),
            ..Default::default()
        };
        // SAFETY: as in `display`: a whole packet, its size in its header.
        if unsafe { DisplayConfigGetDeviceInfo(&mut colour.header) } == 0 {
            display.supported = colour.value & 0x10 != 0; // highDynamicRangeSupported
            display.on = colour.active == 2; // DISPLAYCONFIG_ADVANCED_COLOR_MODE_HDR
            return;
        }
        colour.header = header(
            GET_ADVANCED_COLOR_INFO,
            size_of::<Colour>() - size_of::<u32>(),
            luid(display),
            display.target,
        );
        // SAFETY: the same packet without its last field, as its header now says.
        if unsafe { DisplayConfigGetDeviceInfo(&mut colour.header) } == 0 {
            display.supported = colour.value & 0x1 != 0 && colour.value & 0x8 == 0; // supported and not force-disabled
            display.on = colour.value & 0x2 != 0;
        }
    }

    pub fn set(display: &Display, on: bool) -> bool {
        // Windows 11 24H2+: SET_HDR_STATE. Older Windows: SET_ADVANCED_COLOR_STATE.
        [SET_HDR_STATE, SET_ADVANCED_COLOR_STATE].into_iter().any(|kind| {
            let state = State {
                header: header(kind, size_of::<State>(), luid(display), display.target),
                value: on.into(),
            };
            // SAFETY: a whole packet, its size in its header, alive for the call.
            unsafe { DisplayConfigSetDeviceInfo(&state.header) == 0 }
        })
    }

    pub fn sdr_white(display: &Display) -> i32 {
        let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL.0,
                size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(),
                luid(display),
                display.target,
            ),
            SDRWhiteLevel: 0,
        };
        // SAFETY: a whole packet, its size in its header, alive for the call.
        if unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0 {
            white.SDRWhiteLevel as i32 // Why: the C# casts the unsigned level to int the same way
        } else {
            -1
        }
    }

    /// Not in Windows' documentation: device info type 0xFFFFFFEE is what the Settings slider itself uses (as do
    /// tools such as Twinkle Tray), with `last` meaning the value is kept, not a preview.
    pub fn set_sdr_white(display: &Display, level: i32) -> bool {
        let white = SetWhite {
            header: header(SET_SDR_WHITE_LEVEL, size_of::<SetWhite>(), luid(display), display.target),
            level: level as u32,
            last: 1,
        };
        // SAFETY: a whole packet, its size in its header, alive for the call.
        unsafe { DisplayConfigSetDeviceInfo(&white.header) == 0 }
    }

    pub fn primary_gdi() -> String {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the origin is always on the main display; `info` says its own size and is the longer form of
        // the struct GetMonitorInfoW takes.
        let found = unsafe {
            let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool()
        };
        if found {
            text(&info.szDevice)
        } else {
            String::new()
        }
    }

    pub fn names(display: &Display) -> (Option<String>, String) {
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME.0,
                size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(),
                luid(display),
                display.target,
            ),
            ..Default::default()
        };
        // SAFETY: a whole packet, its size in its header, alive for the call.
        if unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } != 0 {
            return (None, String::new());
        }
        let name = text(&target.monitorFriendlyDeviceName).trim().to_string();
        (
            Some(name).filter(|name| !name.is_empty()),
            text(&target.monitorDevicePath).trim().to_string(),
        )
    }

    #[test]
    fn target_name_struct_size() {
        assert_eq!(
            420,
            size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(),
            "DISPLAYCONFIG_TARGET_DEVICE_NAME is 420 bytes, as in the Windows SDK"
        );
        assert_eq!(
            (36, 24, 28, 24),
            (
                size_of::<Colour>(),
                size_of::<State>(),
                size_of::<SetWhite>(),
                size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>()
            ),
            "the packets written out here, as .NET lays them out"
        );
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::prop::{self, Gen};
    use crate::testkit::TempDir;

    const PATH_A: &str = r"\\?\DISPLAY#DEL41B8#5&2b9f1c3&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
    const PATH_B: &str = r"\\?\DISPLAY#GSM5B7F#5&2b9f1c3&0&UID4353#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";

    pub fn screen(id: u32, hdr: bool, on: bool) -> Display {
        Display {
            target: id,
            gdi: format!(r"\\.\DISPLAY{id}"),
            supported: hdr,
            on,
            ..Default::default()
        }
    }

    fn keys(list: &[Display]) -> String {
        list.iter().map(|d| &d.gdi[4..]).collect::<Vec<_>>().join(",")
    }

    fn on(screens: &[Option<&str>]) -> Vec<Option<String>> {
        screens.iter().map(|s| s.map(str::to_string)).collect()
    }

    // ---- crash recovery ----

    #[test]
    fn hdr_state_round_trip() {
        let text = format_hdr_state([PATH_A, PATH_B]);
        assert_eq!(format!("{PATH_A}\r\n{PATH_B}\r\n"), text, "one id per line");
        assert_eq!(vec![PATH_A, PATH_B], parse_hdr_state(&text), "read back as written");
        assert_eq!(
            vec![PATH_A],
            parse_hdr_state(&format_hdr_state([PATH_A, PATH_A.to_lowercase().as_str()])),
            "each display once"
        );
        assert_eq!(
            vec![r"\\.\DISPLAY1"],
            parse_hdr_state(&format_hdr_state([r"\\.\DISPLAY1"])),
            "a GDI name, the id when the path can't be read"
        );
    }

    #[test]
    fn hdr_state_empty_and_garbage() {
        assert_eq!(0, parse_hdr_state("").len(), "an empty file owns nothing");
        assert_eq!(0, parse_hdr_state("\r\n  \r\n").len(), "blank lines own nothing");
        assert_eq!(
            "",
            format_hdr_state([]),
            "nothing owned: an empty text (the file is deleted instead)"
        );
        let ids = parse_hdr_state(&format!(
            "# note\r\n  {PATH_A}  \r\nbad\u{1}line\r\n{}\r\n{PATH_B}",
            "x".repeat(600)
        ));
        assert_eq!(
            vec![PATH_A, PATH_B],
            ids,
            "notes, control characters and overlong lines are skipped, spaces trimmed"
        );
    }

    /// Only a display listed in hdr.state is taken back after a crash: HDR turned on elsewhere isn't.
    #[test]
    fn hdr_state_only_listed_displays() {
        let listed = Display {
            path: PATH_A.to_string(),
            ..screen(1, true, true)
        };
        let users = Display {
            path: PATH_B.to_string(),
            ..screen(2, true, true)
        };
        let ids = parse_hdr_state(&format_hdr_state([PATH_A]));
        assert!(
            ids.iter().any(|id| listed.is(id)),
            "the display this app switched is found again by its id"
        );
        assert!(!ids.iter().any(|id| users.is(id)), "a display it didn't switch is not");
        let old_key = Display {
            target: 7,
            supported: true,
            on: true,
            path: PATH_A.to_string(),
            ..Default::default()
        };
        assert!(
            old_key.is(&old_key.key()) && !old_key.is(""),
            "by its key within the same boot; never by nothing"
        );
        assert_eq!(r"\\.\DISPLAY3", screen(3, true, true).id(), "without a path the GDI name is the id");
        assert_eq!(
            "0:0:7",
            Display {
                target: 7,
                ..Default::default()
            }
            .id(),
            "and without either, the key"
        );
        assert!(listed.is(&PATH_A.to_uppercase()) && listed.is(r"\\.\display1"), "names ignore case");
    }

    const ID_CHARS: &str = r"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\\??##&&{}-.:_  ";
    const JUNK: &str = "||-+0123456789  x#\r\n\t\u{1}:\\.?";

    /// What names a display in a state file: its device path, its GDI name, or an older version's key.
    pub(crate) fn display_id(g: &mut Gen) -> String {
        match g.int(0, 3) {
            0 => format!(r"\\.\DISPLAY{}", g.int(1, 9)),
            1 => {
                let (maker, port, uid) = (
                    g.text("ABCDEFGHIJ0123456789", 7, 7),
                    g.text("0123456789abcdef", 1, 8),
                    g.int(0, 99999),
                );
                format!(r"\\?\DISPLAY#{maker}#5&{port}&0&UID{uid}#{{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}}")
            }
            2 => {
                let (high, low, target) = (g.int(0, 3), g.int(1, 99999), g.int(0, 99999));
                format!("{high}:{low}:{target}")
            }
            _ => {
                let s = g.text(ID_CHARS, 1, 40).trim().to_string();
                if s.is_empty() || s.starts_with('#') {
                    format!("D{s}")
                } else {
                    s
                }
            }
        }
    }

    /// A state file that something went wrong with: cut short, a character lost or added, or nothing like one.
    /// Everything in it is ASCII, so a place in it is the same in bytes as in .NET's characters.
    pub(crate) fn damaged(g: &mut Gen, good: &str) -> String {
        if g.one_in(6) {
            return g.text(JUNK, 0, 30);
        }
        let mut s = good.to_string();
        for _ in 0..g.int(1, 4) {
            let at = g.int(0, s.len() as i64) as usize;
            let junk = g.text(JUNK, 1, 1);
            match g.int(0, 6) {
                0 if at < s.len() => drop(s.remove(at)),
                6 => {
                    if let Some(bar) = s[at..].find('|') {
                        s.insert(at + bar + 1, '-'); // a number below nothing
                    }
                }
                1 => s.insert_str(at, &junk),
                2 => s.truncate(at),
                3 => {
                    s += &g.pick(&[
                        "|".to_string(),
                        "|9".to_string(),
                        "\r\n".to_string(),
                        "|x".to_string(),
                        format!("\n{good}"),
                        "|-1".to_string(),
                    ])
                }
                4 if at < s.len() => s.replace_range(at..at + 1, &junk),
                5 => s.insert_str(at, &"y".repeat(g.pick(&[1, 500, 520]))),
                _ => {}
            }
        }
        s
    }

    // After a kill mid-game the next start found HDR on and didn't know it was its own. The displays it switched
    // are kept in hdr.state: whatever was owned is read back exactly, each display once, in order. (4271c60)
    #[test]
    fn prop_safe_hdr_state_round_trip() {
        prop::for_all(
            "the displays written to hdr.state are the ones read back",
            0,
            |g| {
                let mut ids: Vec<Option<String>> = g.list(0, 6, display_id).into_iter().map(Some).collect();
                // One display listed twice, spelled differently, or not at all.
                for _ in 0..g.sized(0, 3) {
                    if ids.is_empty() {
                        break;
                    }
                    let again = g.pick(&ids).unwrap_or_default();
                    let at = g.int(0, ids.len() as i64) as usize;
                    let spelled = g.pick(&[Some(again.clone()), Some(again.to_uppercase()), Some(again.to_lowercase()), None]);
                    ids.insert(at, spelled);
                }
                ids
            },
            |ids| {
                let mut want: Vec<&str> = Vec::new();
                for id in ids.iter().flatten().filter(|id| !id.is_empty()) {
                    if !want.iter().any(|w| ignore_case(w) == ignore_case(id)) {
                        want.push(id);
                    }
                }
                let text = format_hdr_state(ids.iter().flatten().map(String::as_str));
                let got = parse_hdr_state(&text);
                if got != want {
                    return Some(format!("read back {got:?} from {text:?}"));
                }
                (want.is_empty() && !text.is_empty()).then(|| format!("nothing owned, yet the text is {text:?}"))
            },
        );
    }

    // A display hdr.state doesn't list is never taken for the app's own: HDR the user turned on must not be turned
    // off. So a damaged file yields only displays that stand in it, line for line, and never panics. (4271c60)
    #[test]
    fn prop_safe_hdr_state_never_invents_a_display() {
        let no_id = |id: &str| id.is_empty() || id.encode_utf16().count() > 512 || id.starts_with('#') || id.chars().any(char::is_control);
        prop::for_all(
            "a damaged hdr.state gives only displays it lists",
            0,
            |g| {
                let ids = g.list(0, 4, display_id);
                damaged(g, &format_hdr_state(ids.iter().map(String::as_str)))
            },
            |text| {
                let got = parse_hdr_state(text);
                let listed: Vec<&str> = text.split('\n').map(str::trim).collect();
                for id in &got {
                    if !listed.contains(&id.as_str()) {
                        return Some(format!("a display the file doesn't list: {id:?}"));
                    }
                    if no_id(id) {
                        return Some(format!("no display has this id: {id:?}"));
                    }
                }
                let has = |id: &str| got.iter().any(|g| ignore_case(g) == ignore_case(id));
                if got
                    .iter()
                    .enumerate()
                    .any(|(i, id)| got[..i].iter().any(|g| ignore_case(g) == ignore_case(id)))
                {
                    return Some("a display twice".to_string());
                }
                if let Some(dropped) = listed.iter().find(|l| !no_id(l) && !has(l)) {
                    return Some(format!("a listed display was dropped: {dropped:?}"));
                }
                (parse_hdr_state(&format_hdr_state(got.iter().map(String::as_str))) != got)
                    .then(|| "written again, it reads back differently".to_string())
            },
        );
    }

    // ---- HDR on the game's screen ----

    #[test]
    fn game_screen_moves() {
        // HDR came on on the main screen (1) while the game started; its window is on screen 2.
        let all = [screen(1, true, true), screen(2, true, false)];
        let (on, off) = plan_screens(&on(&[Some(r"\\.\DISPLAY2")]), &all, &all[..1]);
        assert_eq!("DISPLAY2", keys(&on), "the game's screen gets HDR");
        assert_eq!("DISPLAY1", keys(&off), "the main screen goes back to SDR");
    }

    #[test]
    fn game_screen_leaves_others_alone() {
        let all = [screen(1, true, true), screen(2, true, false)];
        let (_, off) = plan_screens(&on(&[Some(r"\\.\DISPLAY2")]), &all, &[]);
        assert_eq!("", keys(&off), "HDR this app didn't turn on stays on");

        let (on_, off) = plan_screens(&on(&[Some(r"\\.\DISPLAY2"), None]), &all, &all[..1]);
        assert_eq!("DISPLAY2", keys(&on_), "a game with a window moves");
        assert_eq!("", keys(&off), "but nothing goes off while another game has no window yet");

        let (on_, off) = plan_screens(&on(&[None]), &all, &all[..1]);
        assert!(on_.is_empty() && off.is_empty(), "no window yet: nothing changes");

        let sdr_only = [screen(1, true, true), screen(2, false, false)];
        let (on_, off) = plan_screens(&on(&[Some(r"\\.\DISPLAY2")]), &sdr_only, &sdr_only[..1]);
        assert!(on_.is_empty() && off.is_empty(), "a game on a screen without HDR changes nothing");
    }

    #[test]
    fn two_games_two_screens() {
        let all = [screen(1, true, true), screen(2, true, false)];
        let (on, off) = plan_screens(&on(&[Some(r"\\.\DISPLAY1"), Some(r"\\.\DISPLAY2")]), &all, &all[..1]);
        assert_eq!("DISPLAY2", keys(&on), "the second screen comes on as well");
        assert_eq!("", keys(&off), "the first stays on for the other game");
    }

    #[test]
    fn hdr_goes_on_the_main_display_if_it_can_else_the_first_that_can() {
        let all = [screen(1, false, false), screen(2, true, false), screen(3, true, false)];
        assert_eq!(Some(&all[2]), primary(&all, r"\\.\DISPLAY3"), "the main display");
        assert_eq!(
            Some(&all[1]),
            primary(&all, r"\\.\DISPLAY1"),
            "the main one can't: the first that can"
        );
        assert_eq!(None, primary(&all[..1], r"\\.\DISPLAY1"), "no display that can do HDR");
        assert_eq!(None, primary(&[], ""), "no displays at all");
    }

    /// The displays, the screens the HDR games' windows are on (None: no window yet), the displays this app switched.
    type Arrangement = (Vec<Display>, Vec<Option<String>>, Vec<Display>);

    fn arrangement(g: &mut Gen) -> Arrangement {
        let n = g.int(1, 4);
        let mut all: Vec<Display> = Vec::new();
        for i in 1..=n as u32 {
            let (supported, on) = (!g.one_in(4), g.bool());
            all.push(screen(i, supported, on && supported));
        }
        let games = g.list(1, 4, |g| {
            if g.one_in(5) {
                None
            } else if g.one_in(12) {
                Some(r"\\.\DISPLAY9".to_string())
            } else {
                Some(format!(r"\\.\DISPLAY{}", g.int(1, n)))
            }
        });
        let owned = all.iter().filter(|_| g.bool()).cloned().collect();
        (all, games, owned)
    }

    // HDR went on the main display for every game, and a screen was switched off under a game that was still
    // starting (c0999c1). For any displays, games and windows: a display this app did not switch is never switched
    // off; nothing goes off while any running game's screen isn't known, nor on a screen a game is on; and HDR
    // comes on only on a screen that can do it, hasn't got it and has a game's window, on every such screen.
    #[test]
    fn prop_sw_only_our_own_hdr_goes_off() {
        prop::for_all(
            "HDR goes off only on a display this app switched, with no game on it, once every game's screen is known; it comes on exactly where a game is",
            0,
            arrangement,
            |(all, games, owned)| {
                let (on, off) = plan_screens(games, all, owned);
                let game_on = |d: &Display| games.contains(&Some(d.gdi.clone()));
                let ours = |d: &Display| owned.iter().any(|o| o.same(d));
                let all_known = games.iter().all(|s| s.as_ref().is_some_and(|s| all.iter().any(|d| d.gdi == *s && d.supported)));
                for d in &off {
                    let wrong = if !ours(d) {
                        "this app didn't switch it"
                    } else if !d.on {
                        "its HDR isn't on"
                    } else if game_on(d) {
                        "a game is on it"
                    } else if !all_known {
                        "a game's screen isn't known"
                    } else {
                        continue;
                    };
                    return Some(format!("{} goes off, but {wrong}", d.gdi));
                }
                if let Some(d) = on.iter().find(|d| !d.supported || d.on || !game_on(d)) {
                    return Some(format!("{} comes on, but it can't do HDR, has it already or no game is on it", d.gdi));
                }
                for d in all {
                    if d.supported && !d.on && game_on(d) && !on.contains(d) {
                        return Some(format!("{} has a game's window, and HDR doesn't come on", d.gdi));
                    }
                    if all_known && d.on && ours(d) && !game_on(d) && !off.contains(d) {
                        return Some(format!(
                            "{} is ours, no game is on it and every game's screen is known, but it stays on",
                            d.gdi
                        ));
                    }
                }
                None
            },
        );
    }

    // ---- switches Windows refuses ----

    #[test]
    fn hdr_tries_have_a_budget() {
        let mut t = Tries::new(HDR_TRIES);
        let key = "on|cs2|1:2:3";
        assert!(t.may(key), "never tried: allowed");
        assert_eq!(1, t.fail(key), "first refusal");
        assert!(t.may(key), "one refusal: again");
        assert_eq!(2, t.fail(key), "second refusal");
        assert!(t.may(key), "two refusals: once more");
        assert_eq!(3, t.fail(key), "third refusal");
        assert!(!t.may(key), "three refusals: no more");
        assert!(t.may("on|cs2|9:9:9"), "another screen has its own budget");
        assert!(t.may("on|valorant|1:2:3"), "another game has its own budget");
        assert!(t.may("ON|CS2|9:9:9") && !t.may("ON|CS2|1:2:3"), "keys ignore case");
        for _ in 0..3 {
            t.fail("on|cs2x|1:2:3");
        }
        t.clear_prefix("on|cs2|");
        assert!(t.may(key), "the game was started again: its tries come back");
        assert!(!t.may("on|cs2x|1:2:3"), "… and only its own");
        t.fail(key);
        t.clear(key);
        assert_eq!(0, t.count(key), "a success clears the count");
    }

    #[test]
    fn hdr_tries_know_what_is_left_for_the_scan() {
        let mut t = Tries::new(3);
        assert!(!t.any_left("off|"), "nothing failed: nothing for the scan to retry");
        t.fail("off|1:2:3");
        assert!(t.any_left("off|"), "one refusal: the scan retries");
        assert!(!t.any_left("on|"), "other keys aren't its business");
        t.fail("off|1:2:3");
        t.fail("off|1:2:3");
        assert!(!t.any_left("off|"), "three refusals: the scan stops");
        t.fail("off|4:5:6");
        assert!(t.any_left("off|"), "another display still has tries");
    }

    #[test]
    fn hdr_stays_ours_until_it_is_really_off() {
        assert_eq!(Off::Done, after_off(true, false, 0), "Windows switched it: no longer ours");
        assert_eq!(Off::Done, after_off(true, true, 2), "a success is a success, whatever came before");
        assert_eq!(Off::Retry, after_off(false, true, 1), "refused, HDR still on: ours, tried again");
        assert_eq!(Off::Retry, after_off(false, true, 2), "refused twice: once more");
        assert_eq!(
            Off::Rest,
            after_off(false, true, HDR_TRIES),
            "refused three times: ours, the scan stops"
        );
        assert_eq!(
            Off::Gone,
            after_off(false, false, 0),
            "refused, but the display is gone or HDR is off: nothing left to own"
        );
    }

    // HDR that Windows refused to switch was tried every second for ever, or not again at all (4feec3b). Refusals
    // are counted per game and screen against a budget of three: for any order of refusals, successes and new
    // starts, a key is tried while it has fewer than three refusals and no longer, a success or a new start of that
    // game gives back only its own tries, and the scan knows whether anything is left for it.
    #[test]
    fn prop_sw_tries_never_pass_their_budget() {
        const KEYS: [&str; 8] = [
            "on|cs2|1",
            "ON|CS2|1",
            "on|cs2|2",
            "on|cs2x|1",
            "on|valorant|1",
            "off|1",
            "off|2",
            "OFF|2",
        ];
        const PREFIXES: [&str; 4] = ["on|cs2|", "on|valorant|", "off|", "on|"];
        prop::for_all(
            "refusals are counted per key up to three; a success or a new start gives back only that key's or that game's",
            0,
            |g| g.list(1, 80, |g| (g.pick(&[0, 0, 0, 0, 1, 2]), g.int(0, 7) as usize, g.int(0, 3) as usize)),
            |ops| {
                let mut t = Tries::new(HDR_TRIES);
                let mut count: HashMap<String, i32> = HashMap::new();
                for (step, &(op, key, prefix)) in ops.iter().enumerate() {
                    let (step, key, prefix) = (step + 1, KEYS[key], PREFIXES[prefix]);
                    let low = key.to_lowercase();
                    match op {
                        // As every caller does: tried only while it may be, and a refusal is counted.
                        0 if !t.may(key) => continue,
                        0 => {
                            let n = count.entry(low).or_insert(0);
                            *n += 1;
                            if t.fail(key) != *n {
                                return Some(format!("step {step}: refusal {n} of {key} was counted as another number"));
                            }
                        }
                        1 => {
                            t.clear(key);
                            count.remove(&low);
                        }
                        _ => {
                            t.clear_prefix(prefix);
                            count.retain(|k, _| !k.starts_with(prefix));
                        }
                    }
                    for k in KEYS {
                        let n = count.get(&k.to_lowercase()).copied().unwrap_or(0);
                        if t.count(k) != n || n > HDR_TRIES || t.may(k) != (n < HDR_TRIES) {
                            return Some(format!(
                                "step {step}: {k} has {} refusals (expected {n}) and may be tried: {}",
                                t.count(k),
                                t.may(k)
                            ));
                        }
                    }
                    for p in PREFIXES {
                        let left = count.iter().any(|(k, &n)| k.starts_with(p) && n < HDR_TRIES);
                        if t.any_left(p) != left {
                            return Some(format!(
                                "step {step}: the scan is told the wrong thing about what is left under {p}"
                            ));
                        }
                    }
                }
                None
            },
        );
    }

    // A display that Windows refused to switch back to SDR was dropped as if it had been switched, and HDR stayed
    // on for good (4feec3b). The tries are carried out here as the engine's to_sdr does. For any run of answers from
    // Windows: a display whose HDR is still on is never let go of; the scan tries it at most three times after each
    // attempt that had a reason of its own; and it is let go of exactly when it is switched, or has nothing left to
    // switch.
    #[test]
    fn prop_sw_hdr_stays_ours_until_it_is_off() {
        const KEY: &str = "off|0:0:1";
        prop::for_all(
            "a display Windows won't switch to SDR stays ours, and the scan retries it three times at most per reason",
            0,
            // One attempt: by the scan or for a reason of its own, whether Windows switched it, whether HDR is still on if not.
            |g| g.list(1, 40, |g| (g.pick(&[1, 1, 1, 0]) == 1, g.one_in(8), !g.one_in(10))),
            |attempts| {
                let mut t = Tries::new(HDR_TRIES);
                let mut refused = 0;
                for (step, &(from_scan, ok, on_if_refused)) in attempts.iter().enumerate() {
                    let (step, still_on) = (step + 1, !ok && on_if_refused);
                    if from_scan && !t.may(KEY) {
                        if refused < HDR_TRIES {
                            return Some(format!("step {step}: the scan stopped after {refused} refusals"));
                        }
                        if t.any_left("off|") {
                            return Some(format!("step {step}: the scan is told there is something left to retry"));
                        }
                        continue;
                    }
                    if !from_scan {
                        t.clear(KEY);
                        refused = 0;
                    }
                    let n = if ok || !still_on { 0 } else { t.fail(KEY) };
                    let outcome = after_off(ok, still_on, n);
                    if ok {
                        return (outcome != Off::Done).then(|| format!("step {step}: switched, but {outcome:?}"));
                    }
                    if !still_on {
                        return (outcome != Off::Gone).then(|| format!("step {step}: nothing left to switch, but {outcome:?}"));
                    }
                    refused += 1;
                    if refused > HDR_TRIES {
                        return Some(format!(
                            "step {step}: refused {refused} times since the last reason of its own, and still tried"
                        ));
                    }
                    if outcome != if refused >= HDR_TRIES { Off::Rest } else { Off::Retry } {
                        return Some(format!("step {step}: refused {refused} times with HDR still on, but {outcome:?}"));
                    }
                    if t.may(KEY) != (outcome == Off::Retry) {
                        return Some(format!(
                            "step {step}: {outcome:?}, but the scan's next try is allowed: {}",
                            t.may(KEY)
                        ));
                    }
                }
                None
            },
        );
    }

    // ---- the made-up displays ----

    #[test]
    fn a_made_up_displays_sdr_level_and_nvidia_setting_are_read_and_written_back() {
        let dir = TempDir::new();
        let data = crate::data::locate(Some(dir.join("").into_os_string()));
        let lines = [
            r"\\.\DISPLAY1|\\?\DISPLAY#LG#1|LG|hdr primary sdr=2000 nvidia=2|modes=2560x1440@240",
            r"\\.\DISPLAY2|\\?\DISPLAY#X#2|X|hdr nvidia=3 refuse-nvidia",
            r"\\.\DISPLAY3|\\?\DISPLAY#Y#3|Y|hdr nvidia=x sdr=-5",
        ];
        std::fs::write(dir.join(FAKE_FILE), lines.join("\r\n")).unwrap();
        let d = all(&data);
        let (one, two, three) = (r"\\.\DISPLAY1", r"\\.\DISPLAY2", r"\\.\DISPLAY3");
        assert_eq!(
            (2000, -1, -1),
            (sdr_white(&data, &d[0]), sdr_white(&data, &d[1]), sdr_white(&data, &d[2])),
            "a level; none; anything but a level is none"
        );
        assert_eq!(
            (Some(2), Some(3), Some(-1), Some(-1)),
            (
                fake_scaling(&data, one),
                fake_scaling(&data, two),
                fake_scaling(&data, three),
                fake_scaling(&data, r"\\.\DISPLAY9")
            ),
            "a setting; a setting; no NVIDIA driver; no such display"
        );
        assert!(
            set_sdr_white(&data, &d[0], 3000) && !set_sdr_white(&data, &d[1], 3000),
            "set where there is a level"
        );
        assert_eq!(
            (Some(true), Some(false), Some(false)),
            (
                set_fake_scaling(&data, one, 3),
                set_fake_scaling(&data, two, 2),
                set_fake_scaling(&data, three, 3)
            ),
            "taken; refused; no driver"
        );
        assert!(set(&data, &d[0], true), "and HDR switched on the same line");
        let text = std::fs::read_to_string(dir.join(FAKE_FILE)).unwrap();
        assert_eq!(
            vec![
                r"\\.\DISPLAY1|\\?\DISPLAY#LG#1|LG|hdr on primary sdr=3000 nvidia=3|modes=2560x1440@240",
                r"\\.\DISPLAY2|\\?\DISPLAY#X#2|X|hdr refuse-nvidia nvidia=3",
                r"\\.\DISPLAY3|\\?\DISPLAY#Y#3|Y|hdr",
            ],
            text.split("\r\n").collect::<Vec<_>>(),
            "every word written back with what the app changed"
        );
    }

    #[test]
    fn made_up_displays_stand_in_for_real_ones_only_in_a_test_run() {
        let dir = TempDir::new();
        let data = crate::data::locate(Some(dir.join("").into_os_string()));
        if !cfg!(windows) {
            assert!(all(&data).is_empty(), "no file: no displays");
        }
        std::fs::write(
            dir.join(FAKE_FILE),
            "# two screens\r\n\\\\.\\DISPLAY1|\\\\?\\DISPLAY#FAKE#1|Fake HDR|hdr primary\r\n\\\\.\\DISPLAY2|||hdr on refuse\r\n",
        )
        .unwrap();
        let displays = all(&data);
        assert_eq!(2, displays.len(), "a line that is no display is passed over");
        assert_eq!(
            (r"\\.\DISPLAY1", true, false, r"\\?\DISPLAY#FAKE#1"),
            (
                displays[0].gdi.as_str(),
                displays[0].supported,
                displays[0].on,
                displays[0].path.as_str()
            )
        );
        assert!(!displays[0].same(&displays[1]), "each is a display of its own");
        assert_eq!(r"\\.\DISPLAY1", primary_gdi(&data));
        assert_eq!(
            (Some("Fake HDR".to_string()), r"\\?\DISPLAY#FAKE#1".to_string()),
            names(&data, &displays[0])
        );
        assert_eq!(
            (None, String::new()),
            names(&data, &displays[1]),
            "a monitor without a name or a path"
        );

        assert!(set(&data, &displays[0], true), "switched");
        assert!(
            all(&data)[0].on && all(&data)[1].on,
            "and it shows, also to the next copy of the app"
        );
        assert!(!set(&data, &displays[1], false), "a display that refuses");
        assert!(all(&data)[1].on, "stays as it is");
        assert!(set(&data, &displays[0], false) && !all(&data)[0].on, "and back");

        let real = crate::data::Data { test: false, ..data };
        if cfg!(windows) {
            assert!(fake(&real).is_none(), "a real run never looks at the file");
        }
    }
}
