//! The game scan: finds the user's games by itself, where the launchers put them (Steam, Epic, GOG, Ubisoft Connect,
//! the EA app, Battle.net, Riot, Rockstar, the Xbox app) and in game folders on every drive, and takes each game's
//! largest exe for the game. Launchers, tools, redistributables and crash handlers are left out, and so are DOSBox and
//! ScummVM, which GOG runs every DOS and adventure classic through. It runs on a thread of its own; what it finds is
//! merged into games.txt by the engine. Every source takes the places it reads as arguments, so the checks can point
//! it at folders and registry keys of their own.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::data::{self, registry, Hive};
use crate::games::{ignore_case, lower, normalize};
use crate::guard::Guard;
use crate::steam;

/// A game the scan found: its exe as games.txt holds it ("cs2"), and its note there ("Steam: Counter-Strike 2").
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub label: String,
}

/// The folders on every drive that hold one game each.
const DRIVE_ROOTS: [&str; 14] = [
    "Games",
    "XboxGames",
    "GOG Games",
    "Epic Games",
    r"Program Files\Epic Games",
    r"Program Files (x86)\GOG Galaxy\Games",
    r"Program Files\EA Games",
    r"Program Files (x86)\Origin Games",
    r"Program Files (x86)\Ubisoft\Ubisoft Game Launcher\games",
    r"Program Files\Rockstar Games",
    r"SteamLibrary\steamapps\common",
    r"Program Files (x86)\Steam\steamapps\common",
    r"Program Files\Steam\steamapps\common",
    "Riot Games",
];

const GOG_KEY: &str = r"SOFTWARE\WOW6432Node\GOG.com\Games";
const UBISOFT_KEY: &str = r"SOFTWARE\WOW6432Node\Ubisoft\Launch\Installs";
const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

/// Where the scan looks on this PC. The registry keys are fixed (data.rs keeps the checks' own apart).
pub struct Roots {
    /// Steam's folder.
    pub steam: Option<PathBuf>,
    /// %ProgramData%: Epic's manifests are under it.
    pub program_data: Option<PathBuf>,
    /// The roots of the fixed drives that are ready ("C:\").
    pub drives: Vec<PathBuf>,
}

impl Roots {
    /// This PC's, with Steam's folder as the caller read it. Asking for the drives can wait on a disk that is
    /// spinning up, so this runs on the scan's own thread.
    pub fn of_this_pc(steam: Option<PathBuf>) -> Roots {
        Roots {
            steam,
            program_data: data::program_data(),
            drives: fixed_drives(),
        }
    }
}

/// Every game found, launchers' exes first, then each game folder's main exe, each exe once. Never panics on
/// anything it reads: a place that can't be read skips only itself and is written to error.log.
pub fn scan(roots: &Roots, guard: &Guard) -> Vec<Found> {
    let (mut folders, mut exes) = (Folders::default(), Exes::default());
    if let Some(steam) = &roots.steam {
        steam_libraries(&steam::libraries(steam, guard), &mut folders, guard);
    }
    if let Some(program_data) = &roots.program_data {
        let manifests = ["Epic", "EpicGamesLauncher", "Data", "Manifests"]
            .iter()
            .fold(program_data.clone(), |p, part| p.join(part));
        if let Err(why) = epic(&manifests, &mut folders, &mut exes, guard) {
            skipped(guard, "Epic", &why);
        }
    }
    gog(Hive::Machine, GOG_KEY, &mut folders, &mut exes);
    ubisoft(Hive::Machine, UBISOFT_KEY, &mut folders, guard);
    let uninstall = [
        (Hive::Machine, UNINSTALL_KEY),
        (Hive::Machine32, UNINSTALL_KEY),
        (Hive::User, UNINSTALL_KEY),
    ];
    installed(&uninstall, &mut folders);
    xbox(&roots.drives, &mut folders, guard);
    drives(&roots.drives, &mut folders, guard);
    found(&exes, &folders)
}

fn found(exes: &Exes, folders: &Folders) -> Vec<Found> {
    let (mut found, mut seen) = (Vec::new(), HashSet::new());
    let mut add = |exe: &str, label: &str| {
        let Some(name) = normalize(exe) else { return };
        if !skipped_exe(&name) && seen.insert(name.clone()) {
            found.push(Found {
                name,
                label: label.to_string(),
            });
        }
    };
    for (_, exe, label) in &exes.0 {
        add(exe, label);
    }
    let games: Vec<(&str, &str)> = folders.games().collect();
    let paths: Vec<PathBuf> = games.iter().map(|(path, _)| PathBuf::from(path)).collect();
    for (exe, (_, label)) in main_exes(&paths).iter().zip(&games) {
        if let Some(exe) = exe {
            add(&exe.to_string_lossy(), label);
        }
    }
    found
}

// ---- the filter ----

/// "wallpaper_engine" → "wallpaper engine": _ and - as spaces, runs of white space as one, none at the ends.
fn plain(s: &str) -> String {
    s.replace(['_', '-'], " ")
        .split(char::is_whitespace)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

// Why: the C# app's \d is a Unicode decimal digit; Rust has no test for exactly that class, is_numeric is the nearest.
fn digit(c: char) -> bool {
    c.is_numeric()
}

// Why: .NET's \w and \b go by letters, digits and _.
fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A tool that would turn HDR on whenever it is in front, by its plain name or label. "UE 5.4" is an Unreal Engine
/// install (Epic's UE_5.4 folder).
fn is_tool(plain: &str) -> bool {
    const TOOLS: [&str; 13] = [
        "redistributable",
        "proton",
        "steamlinuxruntime",
        "steam linuxruntime",
        "steamlinux runtime",
        "steam linux runtime",
        "steamworks",
        "steamvr",
        "wallpaper engine",
        "lossless scaling",
        "soundpad",
        "unreal engine",
        "steam controller configs",
    ];
    let s = lower(plain);
    TOOLS.iter().any(|tool| s.contains(tool)) || s.strip_prefix("ue ").is_some_and(|rest| rest.starts_with(digit))
}

/// True for a tool or a launcher rather than a game, from its label ("Steam: Wallpaper Engine"), its folder's name
/// ("wallpaper_engine") and the name of the folder that one is in ("Rockstar Games"). Every source's folders go
/// through here (Folders::add), so a folder that one pass knows as a tool isn't added by another under another name.
// Launchers that install into the same folders as their games and start with Windows: Riot Games\Riot Client,
// Rockstar Games\Social Club. A folder called Launcher only counts under Rockstar Games and Epic Games.
pub fn not_a_game(label: &str, folder: &str, parent: &str) -> bool {
    let (l, f) = (plain(label), plain(folder));
    let bare = match l.find(": ") {
        // Without the launcher's "Steam: ". Why ten: the C# app looks within the first ten UTF-16 units.
        Some(colon) if (1..10).contains(&l[..colon].encode_utf16().count()) => &l[colon + 2..],
        _ => &l,
    };
    let launcher_dir = |s: &str| matches!(lower(s).as_str(), "riot client" | "social club");
    let launcher_of = matches!(lower(&plain(parent)).as_str(), "rockstar games" | "epic games");
    is_tool(&l) || is_tool(&f) || launcher_dir(bare) || launcher_dir(&f) || (ignore_case(&f) == ignore_case("Launcher") && launcher_of)
}

/// The C# app's patterns match one line: `.` never takes a line break, and `$` also allows one at the very end.
fn one_line(name: &str) -> Option<String> {
    let name = name.strip_suffix('\n').unwrap_or(name);
    (!name.contains('\n')).then(|| lower(name))
}

/// True for an exe (its name without .exe) that is never taken as a game: a setup, a crash reporter, a launcher, …
/// DOSBox and ScummVM: GOG runs every DOS and adventure classic through its own copy of one of them, so the process
/// (all this app sees of a running game) is the same for all of them and can't be told apart.
pub fn skipped_exe(name: &str) -> bool {
    const IS: [&str; 16] = [
        "dxsetup",
        "eac",
        "eaclauncher",
        "quicksfv",
        "resourcecompiler",
        "steam",
        "epicgameslauncher",
        "galaxyclient",
        "upc",
        "ubisoftconnect",
        "eadesktop",
        "origin",
        "rockstarservice",
        "launcher",
        "gamelaunchhelper",
        "scummvm",
    ];
    const STARTS: [&str; 10] = [
        "unins", "setup", "be_", "dotnet", "vc_", "7z", "python", "vconsole", "hlmv", "dosbox",
    ];
    const HAS: [&str; 19] = [
        "install",
        "redist",
        "crash",
        "report",
        "easyanticheat",
        "battleye",
        "update",
        "helper",
        "cef",
        "browser",
        "touchup",
        "cleanup",
        "activation",
        "benchmark",
        "server",
        "editor",
        "diagnostic",
        "dump",
        "register",
    ];
    let Some(s) = one_line(name) else { return false };
    let prereq = s
        .strip_prefix("ue")
        .and_then(|rest| rest.strip_prefix(digit))
        .is_some_and(|rest| rest.starts_with("prereq"));
    IS.contains(&s.as_str())
        || STARTS.iter().any(|start| s.starts_with(start))
        || HAS.iter().any(|part| s.contains(part))
        || ["viewer", "tool", "tools"].iter().any(|end| s.ends_with(end))
        || prereq
}

/// True for a folder inside a game's folder that is never looked in for the game: redistributables, movies, …
pub fn skipped_dir(name: &str) -> bool {
    const IS: [&str; 32] = [
        "commonredist",
        "_commonredist",
        "redist",
        "_redist",
        "redistributable",
        "redistributables",
        "directx",
        "vcredist",
        "support",
        "installer",
        "installers",
        "__installer",
        "thirdparty",
        "easyanticheat",
        "battleye",
        "crashpad",
        "paks",
        "movie",
        "movies",
        "video",
        "videos",
        "audio",
        "sound",
        "sounds",
        "localization",
        "shader",
        "shaders",
        "__overlay",
        "tools",
        "mod",
        "mods",
        ".git",
    ];
    let Some(s) = one_line(name) else { return false };
    IS.contains(&s.as_str()) || s.starts_with("dotnet") || s.starts_with("prereq")
}

/// "EA: Battlefield 6" for a game the EA app, Battle.net, Riot or Rockstar installed, or None: not one of those, or
/// the launcher itself (they register under the same publishers).
pub fn installed_label(publisher: Option<&str>, name: Option<&str>) -> Option<String> {
    const PUBLISHERS: [(&str, &str); 4] = [
        ("Electronic Arts", "EA"),
        ("Blizzard Entertainment", "Battle.net"),
        ("Riot Games", "Riot"),
        ("Rockstar Games", "Rockstar"),
    ];
    const LAUNCHERS: [&str; 11] = [
        "ea app",
        "ea desktop",
        "origin",
        "battle.net",
        "blizzard battle.net",
        "riot client",
        "rockstar games launcher",
        "rockstar games social club",
        "social club",
        "vanguard",
        "riot vanguard",
    ];
    let publisher = publisher.filter(|p| !p.is_empty())?;
    let name = name.filter(|n| !n.is_empty())?.trim();
    let lowered = lower(name);
    if LAUNCHERS
        .iter()
        .any(|app| lowered.strip_prefix(app).is_some_and(|rest| !rest.starts_with(word_char)))
    {
        return None;
    }
    let (_, prefix) = PUBLISHERS.iter().find(|(who, _)| contains_ignore_case(publisher, who))?;
    Some(format!("{prefix}: {name}"))
}

/// .NET's IndexOf(.., OrdinalIgnoreCase) >= 0.
fn contains_ignore_case(text: &str, part: &str) -> bool {
    let (text, part) = (ignore_case(text), ignore_case(part));
    part.is_empty() || text.windows(part.len()).any(|w| w == part)
}

// ---- the readers ----

/// The value of a key in one of Epic's JSON manifests, with its escapes undone. Read as the C# app reads it, with
/// the pattern "key"\s*:\s*"((?:[^"\\]|\\.)*)" rather than a parser: the first such key with a text value counts.
pub fn json(text: &str, key: &str) -> Option<String> {
    let quoted = format!("\"{key}\"");
    let mut from = 0;
    while let Some(found) = text[from..].find(&quoted) {
        let at = from + found;
        if let Some(raw) = json_value(&text[at + quoted.len()..]) {
            // Why: an escape .NET's Regex.Unescape refuses leaves the value as it is written.
            return Some(unescape(raw).unwrap_or_else(|| raw.to_string()));
        }
        from = at + 1; // the quote is one byte
    }
    None
}

/// The written value after a key: `: "…"`, up to the quote that ends it. None if what follows is no text value.
fn json_value(rest: &str) -> Option<&str> {
    let rest = rest.trim_start_matches(char::is_whitespace).strip_prefix(':')?;
    let rest = rest.trim_start_matches(char::is_whitespace).strip_prefix('"')?;
    let mut chars = rest.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some(&rest[..at]),
            // Why: the pattern's `.` after a backslash takes anything but a line break.
            '\\' if matches!(chars.next(), None | Some((_, '\n'))) => return None,
            _ => {}
        }
    }
    None
}

/// .NET's Regex.Unescape. None where it would refuse the text (an escape it doesn't know).
fn unescape(s: &str) -> Option<String> {
    let mut units: Vec<u16> = Vec::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            units.extend(c.encode_utf16(&mut [0; 2]).iter());
            continue;
        }
        let c = chars.next()?;
        let mut hex = |digits: usize| -> Option<u32> { (0..digits).try_fold(0, |n, _| Some(n * 16 + chars.next()?.to_digit(16)?)) };
        let unit = match c {
            '0'..='7' => {
                // Up to three octal digits; above 255 the high bits go, as in Perl.
                let mut n = c as u32 - '0' as u32;
                for _ in 0..2 {
                    match chars.peek().and_then(|d| d.to_digit(8)) {
                        Some(d) => {
                            n = n * 8 + d;
                            chars.next();
                        }
                        None => break,
                    }
                }
                n & 0xFF
            }
            'x' => hex(2)?,
            'u' => hex(4)?,
            'a' => 7,
            'b' => 8,
            'e' => 0x1B,
            'f' => 0x0C,
            'n' => 0x0A,
            'r' => 0x0D,
            't' => 0x09,
            'v' => 0x0B,
            'c' => {
                let control = (chars.next()?.to_ascii_uppercase() as u32).wrapping_sub('@' as u32);
                (control < 32).then_some(control)?
            }
            c if word_char(c) => return None,
            c => {
                units.extend(c.encode_utf16(&mut [0; 2]).iter());
                continue;
            }
        };
        units.push(unit as u16);
    }
    Some(String::from_utf16_lossy(&units))
}

/// The folders in an Xbox app .GamingRoot file: "RGBX", a count, then UTF-16 paths each ending in a 0.
pub fn gaming_roots(data: &[u8]) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    if data.len() < 8 || &data[..4] != b"RGBX" {
        return list;
    }
    let units: Vec<u16> = data[8..].as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    for part in String::from_utf16_lossy(&units).split('\0') {
        let p = part.trim();
        if !p.is_empty() && !bad_chars(p) && !list.iter().any(|known| known == p) {
            list.push(p.to_string());
        }
    }
    list
}

// ---- paths, as .NET Framework reads them ----

/// What .NET Framework's Path.Combine, GetFileName and GetFullPath say of a path with " < > | or a control character.
pub const ILLEGAL: &str = "Illegal characters in path.";

pub fn bad_chars(path: &str) -> bool {
    path.contains(|c: char| matches!(c, '"' | '<' | '>' | '|') || u32::from(c) < 32)
}

/// Why .NET's GetFullPath refuses a path, or None.
fn refused(path: &str) -> Option<&'static str> {
    if path.trim().is_empty() {
        Some("The path is not of a legal form.")
    } else if bad_chars(path) {
        Some(ILLEGAL)
    } else if path.encode_utf16().enumerate().any(|(at, c)| c == u16::from(b':') && at != 1) {
        Some("The given path's format is not supported.")
    } else {
        None
    }
}

/// The name after the last \, / or : (.NET's Path.GetFileName).
fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/', ':']).next().unwrap_or(path)
}

/// The name of the folder a full path is in ("" at a drive's root).
fn parent_name(path: &str) -> &str {
    match path.rfind(['\\', '/']) {
        Some(at) => file_name(&path[..at]),
        None => "",
    }
}

/// What .NET says of an error it met reading a file (`file`) or listing a folder, without its type's name.
pub fn dotnet(e: &io::Error, path: &Path, file: bool) -> String {
    let p = path.display();
    match (e.raw_os_error(), e.kind()) {
        (Some(32), _) if cfg!(windows) => {
            format!("The process cannot access the file '{p}' because it is being used by another process.")
        }
        (_, io::ErrorKind::PermissionDenied) => format!("Access to the path '{p}' is denied."),
        // Why: Windows says 3 for a folder that isn't there, 2 for a file; .NET words them as here.
        (code, io::ErrorKind::NotFound) if file && (code != Some(3) || !cfg!(windows)) => format!("Could not find file '{p}'."),
        (_, io::ErrorKind::NotFound) => format!("Could not find a part of the path '{p}'."),
        _ => e.to_string(),
    }
}

/// One step of the scan was skipped (a locked manifest, a library on a drive that is gone): error.log says which,
/// with .NET's words for why but not its exception's type.
pub fn skipped(guard: &Guard, what: &str, why: &str) {
    guard.log(&format!("Game scan skipped {what}: {why}"));
}

/// A folder's entries: its folders (`folders`) or its files, as full paths. An error stops the listing, as
/// .NET's Directory.GetFiles and GetDirectories throw.
fn list(dir: &Path, folders: bool) -> Result<Vec<PathBuf>, String> {
    if let Some(why) = refused(&dir.to_string_lossy()) {
        return Err(why.to_string());
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| dotnet(&e, dir, false))? {
        let entry = entry.map_err(|e| dotnet(&e, dir, false))?;
        if entry.metadata().is_ok_and(|m| is_folder(&m)) == folders {
            found.push(entry.path());
        }
    }
    Ok(found)
}

/// A folder, as .NET's listing says: also a link or junction to one, which is not followed to ask.
#[cfg(windows)]
fn is_folder(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY.0 != 0
}

#[cfg(not(windows))]
fn is_folder(meta: &fs::Metadata) -> bool {
    meta.is_dir()
}

/// The full path (.NET's GetFullPath), or None where .NET refuses the path.
fn full_path(path: &str) -> Option<String> {
    if refused(path).is_some() {
        return None;
    }
    std::path::absolute(path).ok().map(|p| p.to_string_lossy().into_owned())
}

// ---- what the sources find ----

/// The game folders found so far, in the order found, each once whatever its case. A tool or a launcher is kept
/// with no label, so a later pass that goes by folder names can't add it again.
#[derive(Default)]
pub struct Folders {
    list: Vec<(String, Option<String>)>,
    at: HashMap<Vec<u16>, usize>,
}

impl Folders {
    /// Adds a game's folder, unless it is a tool or a launcher (not_a_game): false for such a folder. A folder that
    /// isn't there is not added, and neither is a path .NET refuses; both are still no tool (true).
    pub fn add(&mut self, path: &str, label: &str) -> bool {
        let Some(full) = full_path(path) else { return true };
        let path = full.trim_end_matches(['\\', '/']);
        let key = ignore_case(path);
        if let Some(&at) = self.at.get(&key) {
            return self.list[at].1.is_some();
        }
        let game = !not_a_game(label, file_name(path), parent_name(path));
        if !game || Path::new(path).is_dir() {
            self.at.insert(key, self.list.len());
            self.list.push((path.to_string(), game.then(|| label.to_string())));
        }
        game
    }

    /// The games' folders and labels, in the order found.
    fn games(&self) -> impl Iterator<Item = (&str, &str)> {
        self.list
            .iter()
            .filter_map(|(path, label)| Some((path.as_str(), label.as_deref()?)))
    }

    /// For the checks: Some(None) for a folder kept out, None for one never seen.
    #[cfg(test)]
    pub fn label(&self, path: &Path) -> Option<Option<&str>> {
        let path = full_path(&path.to_string_lossy())?;
        let at = self.at.get(&ignore_case(path.trim_end_matches(['\\', '/'])))?;
        Some(self.list[*at].1.as_deref())
    }
}

/// Exes a launcher names, with their labels: the key is the exe whatever its case, and a later label replaces an
/// earlier one in the same place.
#[derive(Default)]
struct Exes(Vec<(Vec<u16>, String, String)>);

impl Exes {
    fn set(&mut self, exe: &str, label: &str) {
        let key = ignore_case(exe);
        match self.0.iter_mut().find(|(known, ..)| *known == key) {
            Some(known) => known.2 = label.to_string(),
            None => self.0.push((key, exe.to_string(), label.to_string())),
        }
    }
}

// ---- the sources ----

/// The games in these steamapps folders. A library or a manifest that can't be read skips only itself.
pub fn steam_libraries(libraries: &[PathBuf], folders: &mut Folders, guard: &Guard) {
    for apps in libraries {
        let manifests = match list(apps, false) {
            Ok(files) => files,
            Err(why) => {
                skipped(guard, &format!("Steam library {}", apps.display()), &why);
                continue;
            }
        };
        let manifest = |file: &&PathBuf| {
            let name = lower(&file.file_name().unwrap_or_default().to_string_lossy());
            name.starts_with("appmanifest_") && name.ends_with(".acf")
        };
        for acf in manifests.iter().filter(manifest) {
            if let Err(why) = steam_game(apps, acf, folders) {
                skipped(guard, &acf.display().to_string(), &why);
            }
        }
    }
}

fn steam_game(apps: &Path, acf: &Path, folders: &mut Folders) -> Result<(), String> {
    let text = steam::read(acf).map_err(|e| dotnet(&e, acf, true))?;
    let Some(dir) = steam::vdf(&text, "installdir") else {
        return Ok(());
    };
    if bad_chars(&dir) {
        return Err(ILLEGAL.to_string());
    }
    let label = format!("Steam: {}", steam::vdf(&text, "name").unwrap_or_else(|| dir.clone()));
    folders.add(&apps.join("common").join(&dir).to_string_lossy(), &label);
    Ok(())
}

/// Epic's games: a JSON manifest (.item) for each, in its own folder under %ProgramData%.
fn epic(dir: &Path, folders: &mut Folders, exes: &mut Exes, guard: &Guard) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    for item in list(dir, false)? {
        if !lower(&item.to_string_lossy()).ends_with(".item") {
            continue;
        }
        if let Err(why) = epic_game(&item, folders, exes) {
            skipped(guard, &item.display().to_string(), &why);
        }
    }
    Ok(())
}

fn epic_game(item: &Path, folders: &mut Folders, exes: &mut Exes) -> Result<(), String> {
    let text = steam::read(item).map_err(|e| dotnet(&e, item, true))?;
    let (Some(location), exe) = (json(&text, "InstallLocation"), json(&text, "LaunchExecutable")) else {
        return Ok(());
    };
    if !contains_ignore_case(&text, "\"games\"") {
        return Ok(()); // AppCategories: games only
    }
    let name = match json(&text, "DisplayName") {
        Some(name) => name,
        None if bad_chars(&location) => return Err(ILLEGAL.to_string()),
        None => file_name(&location).to_string(),
    };
    let label = format!("Epic: {name}");
    let exe = exe.filter(|exe| !exe.is_empty());
    if let Some(exe) = exe.filter(|_| folders.add(&location, &label)) {
        if bad_chars(&location) || bad_chars(&exe) {
            return Err(ILLEGAL.to_string());
        }
        exes.set(&Path::new(&location).join(exe).to_string_lossy(), &label);
    }
    Ok(())
}

/// GOG Galaxy's games, from its registry key: each with its folder and the exe GOG starts.
fn gog(hive: Hive, key: &str, folders: &mut Folders, exes: &mut Exes) {
    for id in registry::subkeys(hive, key).unwrap_or_default() {
        let at = format!(r"{key}\{id}");
        let text = |name: &str| registry::read_text(hive, &at, name);
        if text("dependsOn").is_some_and(|depends| !depends.is_empty()) {
            continue; // a DLC: the same folder as its game
        }
        let label = format!("GOG: {}", text("gameName").unwrap_or_else(|| id.clone()));
        let game = match text("path") {
            Some(path) => folders.add(&path, &label),
            None => !not_a_game(&label, "", ""),
        };
        if let Some(exe) = text("exe").filter(|_| game) {
            exes.set(&exe, &label);
        }
    }
}

/// Ubisoft Connect's games, from its registry key: a folder each, named after it.
pub fn ubisoft(hive: Hive, key: &str, folders: &mut Folders, guard: &Guard) {
    for id in registry::subkeys(hive, key).unwrap_or_default() {
        let Some(path) = registry::read_text(hive, &format!(r"{key}\{id}"), "InstallDir") else {
            continue;
        };
        let trimmed = path.trim_end_matches(['\\', '/']);
        if bad_chars(trimmed) {
            skipped(guard, &format!("Ubisoft game {id}"), ILLEGAL);
        } else {
            folders.add(&path, &format!("Ubisoft: {}", file_name(trimmed)));
        }
    }
}

/// Games the EA app, Battle.net, Riot and Rockstar installed, from Windows' list of installed apps.
pub fn installed(keys: &[(Hive, &str)], folders: &mut Folders) {
    for &(hive, key) in keys {
        for id in registry::subkeys(hive, key).unwrap_or_default() {
            let at = format!(r"{key}\{id}");
            let text = |name: &str| registry::read_text(hive, &at, name);
            let label = installed_label(text("Publisher").as_deref(), text("DisplayName").as_deref());
            if let (Some(label), Some(path)) = (label, text("InstallLocation").filter(|p| !p.is_empty())) {
                folders.add(path.trim().trim_matches('"'), &label);
            }
        }
    }
}

/// The Xbox app's game folders. Each drive it installs to has a .GamingRoot file at its root naming the folder
/// ("XboxGames" unless it was changed); every game is a folder in it, with the game itself under Content.
pub fn xbox(drives: &[PathBuf], folders: &mut Folders, guard: &Guard) {
    for drive in drives {
        let file = drive.join(".GamingRoot");
        if !file.is_file() {
            continue;
        }
        let data = match fs::read(&file) {
            Ok(data) => data,
            Err(e) => {
                skipped(guard, &format!("Xbox games on {}", drive.display()), &dotnet(&e, &file, true));
                continue;
            }
        };
        for root in gaming_roots(&data) {
            let dir = drive.join(root.trim_start_matches(['\\', '/']));
            if !dir.is_dir() {
                continue;
            }
            match list(&dir, true) {
                Ok(games) => {
                    for game in games {
                        let content = game.join("Content");
                        let label = format!("Xbox: {}", file_name(&game.to_string_lossy()));
                        let folder = if content.is_dir() { content } else { game };
                        folders.add(&folder.to_string_lossy(), &label);
                    }
                }
                Err(why) => skipped(guard, &format!("Xbox folder {root} on {}", drive.display()), &why),
            }
        }
    }
}

/// The game folders on every drive (DRIVE_ROOTS), each game by its folder's name.
pub fn drives(drives: &[PathBuf], folders: &mut Folders, guard: &Guard) {
    for drive in drives {
        for root in DRIVE_ROOTS {
            let dir = root.split('\\').fold(drive.clone(), |path, part| path.join(part));
            if !dir.is_dir() {
                continue;
            }
            if let Err(why) = subfolders(&dir, folders) {
                skipped(guard, &dir.display().to_string(), &why);
            }
        }
    }
}

/// Each folder in dir as a game, by its folder's name; but not a tool or a launcher (Folders::add).
pub fn subfolders(dir: &Path, folders: &mut Folders) -> Result<(), String> {
    for game in list(dir, true)? {
        let path = game.to_string_lossy();
        folders.add(&path, file_name(&path));
    }
    Ok(())
}

// ---- a game's exe ----

/// The largest exe in a game folder (5 levels deep), skipping installers, redistributables and helpers. Each folder
/// is listed once: the listing already says what is a folder and how large each file is.
pub fn main_exe(folder: &Path) -> Option<PathBuf> {
    let (mut best, mut best_size) = (None, 0);
    let mut stack = vec![(folder.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let mut below: Vec<OsString> = Vec::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            // What was listed before a folder stopped being readable still counts, as its exes do.
            for entry in entries.map_while(Result::ok) {
                let Ok(meta) = entry.metadata() else { continue };
                let name = entry.file_name();
                let text = name.to_string_lossy();
                if is_folder(&meta) {
                    if depth < 5 && !skipped_dir(&text) {
                        below.push(name.clone());
                    }
                    continue;
                }
                let exe = text.len() > 4 && text.is_char_boundary(text.len() - 4) && text[text.len() - 4..].eq_ignore_ascii_case(".exe");
                if exe && !skipped_exe(&text[..text.len() - 4]) && meta.len() > best_size {
                    best = Some(dir.join(&name));
                    best_size = meta.len();
                }
            }
        }
        stack.extend(below.into_iter().map(|name| (dir.join(name), depth + 1)));
    }
    best
}

/// main_exe for each folder, in the folders' order. Looking through a game's folder is nearly all of a scan's time,
/// and one game's folder has nothing to do with the next, so up to four are looked through at once, at the scan's
/// own (below normal) priority.
pub fn main_exes(folders: &[PathBuf]) -> Vec<Option<PathBuf>> {
    let next = AtomicUsize::new(0);
    let results: Vec<Mutex<Option<PathBuf>>> = folders.iter().map(|_| Mutex::default()).collect();
    let work = || loop {
        let at = next.fetch_add(1, Ordering::Relaxed);
        let Some(folder) = folders.get(at) else { return };
        *results[at].lock().unwrap_or_else(PoisonError::into_inner) = main_exe(folder);
    };
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let others = 4.min(cpus).min(folders.len()).saturating_sub(1);
    std::thread::scope(|scope| {
        for _ in 0..others {
            let thread = std::thread::Builder::new().name("Game scan".to_string());
            // A thread that can't be had leaves its share to the others.
            let _ = thread.spawn_scoped(scope, || {
                below_normal();
                work();
            });
        }
        work(); // the scan's own thread takes its share
    });
    results
        .into_iter()
        .map(|r| r.into_inner().unwrap_or_else(PoisonError::into_inner))
        .collect()
}

// ---- Windows ----

/// The calling thread gives way to everything else the PC does, as the C# app's scan threads do.
#[cfg(windows)]
pub fn below_normal() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: the calling thread's own pseudo handle, which needs no closing.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

#[cfg(not(windows))]
pub fn below_normal() {}

/// Hands back to Windows the memory a scan touched, as the C# app does once it has merged what a scan found.
#[cfg(windows)]
pub fn trim() {
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    // SAFETY: this process's own pseudo handle; -1 for both sizes means "as little as you like".
    let _ = unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

#[cfg(not(windows))]
pub fn trim() {}

/// The fixed drives that are ready, A to Z, as .NET's DriveInfo lists them ("C:\").
// Why the root's existence: what DriveInfo.IsReady asks of a fixed drive.
#[cfg(windows)]
fn fixed_drives() -> Vec<PathBuf> {
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: no arguments; a bit per drive letter.
    let letters = unsafe { GetLogicalDrives() };
    let roots = (0..26u8)
        .filter(|i| letters & (1 << i) != 0)
        .map(|i| format!("{}:\\", char::from(b'A' + i)));
    // SAFETY: a NUL-ended root path that lives for the call.
    let fixed = |root: &String| unsafe { GetDriveTypeW(&HSTRING::from(root.as_str())) } == DRIVE_FIXED;
    roots
        .filter(|root| fixed(root) && Path::new(root).is_dir())
        .map(PathBuf::from)
        .collect()
}

/// Elsewhere there are no drive letters: the checks hand the sources folders of their own.
#[cfg(not(windows))]
fn fixed_drives() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop::{self, Gen, DIGITS, LOWER};
    use crate::testkit::{text_of, TempDir};

    fn guard_in(dir: &TempDir) -> Guard {
        Guard::new(dir.join("error.log"))
    }

    /// A made-up exe of this many bytes.
    fn exe(path: &Path, size: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0u8; size]).unwrap();
    }

    fn folders_in(dir: &Path, names: &[&str]) {
        for name in names {
            fs::create_dir_all(dir.join(name)).unwrap();
        }
    }

    /// The label a folder under dir has: Some(None) for one kept out as a tool or launcher, None for one not seen.
    fn label_in<'a>(folders: &'a Folders, dir: &Path, name: &str) -> Option<Option<&'a str>> {
        folders.label(&dir.join(name))
    }

    fn manifest(id: i64, name: Option<&str>, install_dir: Option<&str>) -> String {
        let name = name.map(|n| format!("\t\"name\"\t\t\"{n}\"\n")).unwrap_or_default();
        let dir = install_dir.map(|d| format!("\t\"installdir\"\t\t\"{d}\"\n")).unwrap_or_default();
        format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n{name}{dir}}}\n")
    }

    // ---- the filter ----

    #[test]
    fn scan_filter_rejects_tools_and_launchers() {
        assert!(
            not_a_game("wallpaper_engine", "wallpaper_engine", "common"),
            "Wallpaper Engine's Steam folder"
        );
        assert!(
            not_a_game("Steam: Wallpaper Engine", "wallpaper_engine", "common"),
            "Wallpaper Engine by its Steam name"
        );
        assert!(not_a_game("Steamworks Shared", "Steamworks Shared", "common"), "Steamworks Shared");
        assert!(
            not_a_game("SteamLinuxRuntime_sniper", "SteamLinuxRuntime_sniper", "common"),
            "Steam Linux Runtime's folder"
        );
        assert!(not_a_game("UE_5.4", "UE_5.4", "Epic Games"), "an Unreal Engine install");
        assert!(not_a_game("Riot Client", "Riot Client", "Riot Games"), "Riot Client");
        assert!(not_a_game("Social Club", "Social Club", "Rockstar Games"), "Rockstar's Social Club");
        assert!(not_a_game("Launcher", "Launcher", "Rockstar Games"), "Rockstar's launcher");
        assert!(not_a_game("Launcher", "Launcher", "Epic Games"), "Epic's launcher");
        assert!(not_a_game("Xbox: Riot Client", "Content", "Riot Client"), "a launcher by its label");
    }

    #[test]
    fn scan_filter_keeps_games() {
        for game in [
            "Counter-Strike Global Offensive",
            "Cyberpunk 2077",
            "VALORANT",
            "League of Legends",
            "GTAV",
            "Red Dead Redemption 2",
            "Grand Theft Auto V",
            "Riot Games",
            "Launcher Of Doom",
        ] {
            assert!(!not_a_game(game, game, "common"), "{game} is a game");
        }
        assert!(
            !not_a_game("Steam: Counter-Strike 2", "Counter-Strike Global Offensive", "common"),
            "a Steam game by its name"
        );
        assert!(
            !not_a_game("Launcher", "Launcher", "Games"),
            "a folder called Launcher elsewhere is left to the scan"
        );
        assert!(!not_a_game("", "", ""), "nothing to go by");
    }

    #[test]
    fn scan_skips_shared_emulators() {
        // GOG runs each DOS / adventure classic through its own copy of DOSBox or ScummVM: one process name for all.
        for exe in ["dosbox", "DOSBox", "dosbox-x", "scummvm"] {
            assert!(skipped_exe(exe), "{exe} is not taken as a game");
        }
        for exe in ["Cyberpunk2077", "cs2", "GTA5", "RDR2", "VALORANT"] {
            assert!(!skipped_exe(exe), "{exe} is a game");
        }
    }

    #[test]
    fn installed_app_labels() {
        let label = |publisher: Option<&str>, name: &str| installed_label(publisher, Some(name));
        assert_eq!(
            Some("EA: Battlefield 6".into()),
            label(Some("Electronic Arts"), "Battlefield 6"),
            "an EA app game"
        );
        assert_eq!(
            Some("Battle.net: Diablo IV".into()),
            label(Some("Blizzard Entertainment"), "Diablo IV"),
            "a Battle.net game"
        );
        assert_eq!(
            Some("Riot: VALORANT".into()),
            label(Some("Riot Games, Inc"), "VALORANT"),
            "a Riot game"
        );
        assert_eq!(
            Some("Rockstar: Grand Theft Auto V".into()),
            label(Some("Rockstar Games"), "Grand Theft Auto V "),
            "a Rockstar game"
        );
        for [publisher, launcher] in [
            ["Electronic Arts", "EA app"],
            ["Blizzard Entertainment", "Battle.net"],
            ["Riot Games, Inc", "Riot Vanguard"],
            ["Riot Games, Inc", "Riot Client"],
            ["Rockstar Games", "Rockstar Games Launcher"],
        ] {
            assert_eq!(None, label(Some(publisher), launcher), "{launcher} is a launcher, not a game");
        }
        assert_eq!(None, label(Some("Microsoft Corporation"), "Microsoft Edge"), "another publisher");
        assert_eq!(None, label(None, "Something"), "no publisher");
    }

    // ---- checks of this port's own: how the C# app's patterns read the edge cases ----

    #[test]
    fn the_skip_lists_read_as_the_csharp_patterns_do() {
        for exe in [
            "unins000",
            "UnityCrashHandler64",
            "ue4prereqsetup_x64",
            "eac",
            "EACLauncher",
            "be_service",
            "hlmv",
            "steam\n",
            "MapEditor",
            "modtools",
            "ModTool",
            "ImageViewer",
            "7za",
        ] {
            assert!(skipped_exe(exe), "{exe:?} is skipped");
        }
        for exe in [
            "eacx",
            "ue4",
            "uexprereq",
            "steamx",
            "toolsx",
            "game\nsetup",
            "launcher2",
            "viewers",
        ] {
            assert!(!skipped_exe(exe), "{exe:?} is not");
        }
        for dir in ["_CommonRedist", "Movies", "sound", "dotnet48", "Prereqs", ".git", "MODS"] {
            assert!(skipped_dir(dir), "{dir:?} is never looked in");
        }
        for dir in ["Binaries", "modsx", "redist2", "toolset"] {
            assert!(!skipped_dir(dir), "{dir:?} is looked in");
        }
        assert!(not_a_game("", "UE 5", ""), "UE and a digit");
        assert!(!not_a_game("", "UE five", ""), "UE and no digit");
        assert!(
            !not_a_game("Steam: Launcher", "app 1", "Rockstar Games"),
            "a label alone doesn't make a launcher folder"
        );
        assert!(
            !not_a_game("A Very Long Name: Riot Client", "x", ""),
            "a colon ten or more units in: the whole label counts, and it is no launcher's"
        );
        assert_eq!(
            None,
            installed_label(Some("Electronic Arts"), Some("Origin")),
            "the launcher's own name"
        );
        assert_eq!(
            Some("EA: Origins".into()),
            installed_label(Some("Electronic Arts"), Some("Origins")),
            "a game whose name only starts like it"
        );
        assert_eq!(None, installed_label(Some("Riot Games"), Some("")), "no name");
        assert_eq!(
            Some("EA: ".into()),
            installed_label(Some("EA, Electronic Arts"), Some("  ")),
            "a blank name, as the C# app has it"
        );
    }

    // ---- the readers ----

    #[test]
    fn json_values() {
        let item = r#"{ "DisplayName": "Alan Wake 2", "InstallLocation": "D:\\Epic\\AlanWake2", "Quote": "say \"hi\"" }"#;
        assert_eq!(Some("Alan Wake 2".into()), json(item, "DisplayName"), "plain value");
        assert_eq!(
            Some(r"D:\Epic\AlanWake2".into()),
            json(item, "InstallLocation"),
            "escaped backslashes"
        );
        assert_eq!(Some("say \"hi\"".into()), json(item, "Quote"), "escaped quotes");
    }

    #[test]
    fn json_escapes_read_as_dotnets_unescape_reads_them() {
        let value = |written: &str| json(&format!("{{\"k\": \"{written}\"}}"), "k");
        assert_eq!(
            Some("é\u{1f3ae}/\t\u{1}".into()),
            value(r"\u00E9\ud83c\udfae\/\t\x01"),
            "\\u pairs, \\/, \\t, \\x"
        );
        assert_eq!(Some("A\u{3}".into()), value(r"\101\cC"), "octal and control escapes");
        assert_eq!(
            Some(r"C:\q\u12".into()),
            value(r"C:\q\u12"),
            "an escape .NET refuses: the value as written"
        );
        assert_eq!(
            None,
            json("{\"k\": \"a\\\nb\"}", "k"),
            "a backslash before a line break ends no value"
        );
        assert_eq!(
            Some("second".into()),
            json(r#"{"k": 1, "x": {"k": "second"}}"#, "k"),
            "the first key with a text value"
        );
        assert_eq!(Some("".into()), json(r#""k" :"""#, "k"), "an empty value");
    }

    #[test]
    fn xbox_gaming_root() {
        let mut bytes = b"RGBX".to_vec();
        bytes.extend(2i32.to_le_bytes());
        bytes.extend("\\XboxGames\0\\Games\\Xbox\0".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(
            vec![r"\XboxGames".to_string(), r"\Games\Xbox".to_string()],
            gaming_roots(&bytes),
            "two folders"
        );
        assert!(gaming_roots(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]).is_empty(), "not a .GamingRoot file");
        assert!(gaming_roots(&[]).is_empty(), "no file");
    }

    // ---- what the passes find ----

    #[test]
    fn scan_never_adds_steam_tools_by_folder_name() {
        let dir = TempDir::new();
        let (apps, guard) = (dir.join("steamapps"), guard_in(&dir));
        let common = apps.join("common");
        folders_in(
            &common,
            &["wallpaper_engine", "Steamworks Shared", "Counter-Strike Global Offensive"],
        );
        let wallpaper = manifest(431960, Some("Wallpaper Engine"), Some("wallpaper_engine"));
        fs::write(apps.join("appmanifest_431960.acf"), wallpaper).unwrap();
        let cs2 = manifest(730, Some("Counter-Strike 2"), Some("Counter-Strike Global Offensive"));
        fs::write(apps.join("appmanifest_730.acf"), cs2).unwrap();

        let mut folders = Folders::default();
        steam_libraries(std::slice::from_ref(&apps), &mut folders, &guard);
        subfolders(&common, &mut folders).unwrap(); // the drives' pass, which goes by folder names

        assert_eq!(
            Some(None),
            label_in(&folders, &common, "wallpaper_engine"),
            "Wallpaper Engine is kept out"
        );
        assert_eq!(
            Some(None),
            label_in(&folders, &common, "Steamworks Shared"),
            "Steamworks Shared is kept out"
        );
        assert_eq!(
            Some(Some("Steam: Counter-Strike 2")),
            label_in(&folders, &common, "Counter-Strike Global Offensive"),
            "the game keeps Steam's name"
        );
        assert!(
            !folders.add(&common.join("wallpaper_engine").to_string_lossy(), "Some Game"),
            "a folder kept out stays out under another name"
        );
        assert_eq!(Some(None), label_in(&folders, &common, "wallpaper_engine"), "… and keeps no label");
    }

    #[test]
    fn scan_skips_launcher_folders_next_to_games() {
        let dir = TempDir::new();
        let (riot, rockstar) = (dir.join("Riot Games"), dir.join("Program Files").join("Rockstar Games"));
        folders_in(&riot, &["Riot Client", "VALORANT", "League of Legends"]);
        folders_in(&rockstar, &["Launcher", "Social Club", "GTAV", "Red Dead Redemption 2"]);

        let mut folders = Folders::default();
        subfolders(&riot, &mut folders).unwrap();
        subfolders(&rockstar, &mut folders).unwrap();

        assert_eq!(Some(None), label_in(&folders, &riot, "Riot Client"), "Riot Client is kept out");
        for f in ["Launcher", "Social Club"] {
            assert_eq!(Some(None), label_in(&folders, &rockstar, f), "{f} is kept out");
        }
        for f in ["VALORANT", "League of Legends"] {
            assert_eq!(Some(Some(f)), label_in(&folders, &riot, f), "{f} is found");
        }
        for f in ["GTAV", "Red Dead Redemption 2"] {
            assert_eq!(Some(Some(f)), label_in(&folders, &rockstar, f), "{f} is found");
        }
    }

    #[test]
    fn scan_skips_only_the_broken_manifest() {
        let dir = TempDir::new();
        let (apps, guard) = (dir.join("steamapps"), guard_in(&dir));
        let common = apps.join("common");
        folders_in(&common, &["Locked", "Portal 2", "Cyberpunk 2077"]);
        // 1: an install folder no path can have (a NUL); 2: locked by another program; 3 and 4: fine.
        let write = |id: i32, text: &str| fs::write(apps.join(format!("appmanifest_{id}.acf")), text).unwrap();
        write(1, "\"name\" \"Broken\"\n\"installdir\" \"bad\0dir\"\n");
        write(2, "\"name\" \"Locked\"\n\"installdir\" \"Locked\"\n");
        write(3, "\"name\" \"Portal 2\"\n\"installdir\" \"Portal 2\"\n");
        write(4, "\"name\" \"Cyberpunk 2077\"\n\"installdir\" \"Cyberpunk 2077\"\n");

        let mut folders = Folders::default();
        let libraries = [dir.join("no such library"), apps.clone()];
        #[cfg(windows)]
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            let file = apps.join("appmanifest_2.acf");
            fs::OpenOptions::new().read(true).write(true).share_mode(0).open(file).unwrap()
        };
        steam_libraries(&libraries, &mut folders, &guard);
        #[cfg(windows)]
        drop(held);

        assert_eq!(
            Some(Some("Steam: Portal 2")),
            label_in(&folders, &common, "Portal 2"),
            "a game after the broken manifests is found"
        );
        assert_eq!(
            Some(Some("Steam: Cyberpunk 2077")),
            label_in(&folders, &common, "Cyberpunk 2077"),
            "the next one too"
        );
        let log = text_of(&dir.join("error.log"));
        let broken = apps.join("appmanifest_1.acf");
        let line = format!("Game scan skipped {}: Illegal characters in path.", broken.display());
        assert!(log.contains(&line), "the broken manifest is logged, as .NET words it: {log}");
        let gone = dir.join("no such library");
        let line = format!(
            "Game scan skipped Steam library {}: Could not find a part of the path '{}'.",
            gone.display(),
            gone.display()
        );
        assert!(log.contains(&line), "and the library that isn't there: {log}");
        #[cfg(windows)]
        {
            let locked = apps.join("appmanifest_2.acf");
            let line = format!(
                "Game scan skipped {}: The process cannot access the file '{}' because it is being used by another process.",
                locked.display(),
                locked.display()
            );
            assert!(log.contains(&line), "and the locked one: {log}");
            assert_eq!(None, label_in(&folders, &common, "Locked"), "which skipped only itself");
        }
    }

    #[test]
    fn scan_takes_the_largest_exe() {
        let dir = TempDir::new();
        let game = dir.join("Game");
        let bin = game.join("Engine").join("Binaries").join("Win64");
        let deep = game.join("a").join("b").join("c").join("d").join("e");
        fs::create_dir_all(dir.join("Empty")).unwrap();
        exe(&game.join("Play.exe"), 100); // the small starter at the top
        exe(&bin.join("Game-Win64-Shipping.EXE"), 5000); // the game itself
        exe(&bin.join("UnityCrashHandler64.exe"), 9000); // larger, but a crash handler
        exe(&game.join("redist").join("vc_redist.x64.exe"), 9000); // in a folder that is never looked in
        exe(&game.join("redist").join("other.exe"), 9000);
        exe(&bin.join("data.exe.bak"), 9000); // not an exe
        exe(&deep.join("deep.exe"), 6000); // five folders down: still seen
        exe(&deep.join("f").join("deeper.exe"), 9000); // six: not looked for

        let name = |path: Option<PathBuf>| path.map(|p| p.file_name().unwrap().to_string_lossy().into_owned());
        assert_eq!(
            Some("deep.exe".into()),
            name(main_exe(&game)),
            "the largest exe that counts, five folders down"
        );
        fs::remove_file(deep.join("deep.exe")).unwrap();
        assert_eq!(
            Some("Game-Win64-Shipping.EXE".into()),
            name(main_exe(&game)),
            "the game itself, whatever the case of .exe"
        );
        assert_eq!(None, main_exe(&dir.join("Empty")), "a folder without an exe");
        assert_eq!(None, main_exe(&dir.join("no such folder")), "a folder that is gone");

        let all = main_exes(&[game.clone(), dir.join("no such folder"), dir.join("Empty"), game.clone()]);
        assert_eq!(4, all.len(), "one answer per folder");
        assert_eq!(
            Some("Game-Win64-Shipping.EXE".into()),
            name(all[0].clone()),
            "in the folders' order: first"
        );
        assert_eq!(
            None, all[1],
            "a folder that is gone gives none, and the others are still looked through"
        );
        assert_eq!(None, all[2], "a folder without an exe gives none");
        assert_eq!(Some("Game-Win64-Shipping.EXE".into()), name(all[3].clone()), "last");
    }

    /// The largest exe in a game folder the plain way: each folder listed once for its exes and once for its
    /// folders, each exe asked for its size. How the scan did it before it listed a folder once.
    fn plain_main_exe(folder: &Path) -> Option<PathBuf> {
        let (mut best, mut best_size) = (None, 0);
        let mut stack = vec![(folder.to_path_buf(), 0)];
        while let Some((dir, depth)) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap().map(Result::unwrap) {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_file() && lower(&name).ends_with(".exe") && !skipped_exe(&name[..name.len() - 4]) {
                    let size = fs::metadata(&path).unwrap().len();
                    if size > best_size {
                        (best, best_size) = (Some(path), size);
                    }
                }
            }
            if depth < 5 {
                for entry in fs::read_dir(&dir).unwrap().map(Result::unwrap) {
                    if entry.path().is_dir() && !skipped_dir(&entry.file_name().to_string_lossy()) {
                        stack.push((entry.path(), depth + 1));
                    }
                }
            }
        }
        best
    }

    /// A library of made-up games, looked through the plain way and the scan's way: the same exe for every game.
    #[test]
    fn scan_finds_what_the_plain_walk_finds() {
        let dir = TempDir::new();
        let mut g = Gen::new(7, 1.0);
        let exes = [
            "game",
            "Game-Win64-Shipping",
            "launcher",
            "UnityCrashHandler64",
            "setup",
            "play",
            "client",
        ];
        let kept = ["redist", "Movies", "tools", "Localization"];
        let mut games = Vec::new();
        for n in 0..24 {
            let root = dir.join(&format!("Game {n}"));
            games.push(root.clone());
            let mut stack = vec![(root, 0)];
            while let Some((at, depth)) = stack.pop() {
                fs::create_dir_all(&at).unwrap();
                for i in (1..=g.int(2, 8)).rev() {
                    fs::write(at.join(format!("f{i}{}", if i % 2 == 0 { ".pak" } else { ".dll" })), b"").unwrap();
                }
                if g.int(0, 3) == 0 {
                    for _ in 0..2 {
                        let name = format!("{}.exe", g.pick(&exes));
                        exe(&at.join(name), g.int(1, 3999) as usize);
                    }
                }
                if depth < 6 {
                    for i in (1..=if depth == 0 { 3 } else { g.int(0, 2) }).rev() {
                        let name = if g.int(0, 11) == 0 {
                            g.pick(&kept).to_string()
                        } else {
                            format!("d{i}")
                        };
                        stack.push((at.join(name), depth + 1));
                    }
                }
            }
        }
        let plain: Vec<Option<PathBuf>> = games.iter().map(|game| plain_main_exe(game)).collect();
        let scan = main_exes(&games);
        assert!(
            plain.iter().filter(|p| p.is_some()).count() > games.len() / 2,
            "most of the made-up games have an exe"
        );
        for (i, (plain, scan)) in plain.iter().zip(&scan).enumerate() {
            assert_eq!(plain, scan, "game {i} has the same exe both ways");
        }
    }

    #[test]
    fn epic_items_name_their_games_and_exes() {
        let dir = TempDir::new();
        let (items, guard) = (dir.join("Manifests"), guard_in(&dir));
        let (alan, ue) = (dir.join("Epic Games").join("AlanWake2"), dir.join("Epic Games").join("UE_5.4"));
        exe(&alan.join("AlanWake2.exe"), 900);
        exe(&alan.join("bin").join("big.exe"), 9000);
        exe(&ue.join("UnrealEditor.exe"), 100);
        fs::create_dir_all(&items).unwrap();
        let item = |name: &str, fields: &str| fs::write(items.join(name), format!("{{\n{fields}\n}}")).unwrap();
        let path = |p: &Path| p.display().to_string().replace('\\', r"\\");
        item(
            "A.item",
            &format!(
                "\"DisplayName\": \"Alan Wake 2\", \"InstallLocation\": \"{}\", \"LaunchExecutable\": \"AlanWake2.exe\", \"AppCategories\": [\"public\", \"games\"]",
                path(&alan)
            ),
        );
        item(
            "B.item",
            &format!(
                "\"InstallLocation\": \"{}\", \"LaunchExecutable\": \"UnrealEditor.exe\", \"AppCategories\": [\"Games\"]",
                path(&ue)
            ),
        );
        let plugin = path(&dir.join("Epic Games"));
        item(
            "C.item",
            &format!("\"DisplayName\": \"A plugin\", \"InstallLocation\": \"{plugin}\", \"AppCategories\": [\"plugins\"]"),
        );
        item("D.item", "\"DisplayName\": \"Half written\", \"InstallLoc");
        item(
            "E.item",
            "\"InstallLocation\": \"bad\\u0000dir\", \"LaunchExecutable\": \"x.exe\", \"AppCategories\": [\"games\"]",
        );
        fs::write(items.join("notes.txt"), "\"InstallLocation\": \"C:\\\\\", \"games\"").unwrap();

        let (mut folders, mut exes) = (Folders::default(), Exes::default());
        epic(&items, &mut folders, &mut exes, &guard).unwrap();
        assert_eq!(Some(Some("Epic: Alan Wake 2")), folders.label(&alan), "a game, by its name");
        assert_eq!(
            Some(None),
            folders.label(&ue),
            "an Unreal Engine install is kept out, and its exe with it"
        );
        assert_eq!(None, folders.label(&dir.join("Epic Games")), "only what Epic files under games");
        let label = "Epic: Alan Wake 2".to_string();
        assert_eq!(
            vec![
                Found {
                    name: "alanwake2".into(),
                    label: label.clone()
                },
                Found { name: "big".into(), label }
            ],
            found(&exes, &folders),
            "the exe Epic starts first, then the folder's largest, each under the game's name"
        );
        let log = text_of(&dir.join("error.log"));
        let line = format!("Game scan skipped {}: Illegal characters in path.", items.join("E.item").display());
        assert!(log.contains(&line), "a path no folder can have costs only its own game: {log}");
        let nothing = epic(&dir.join("no Epic here"), &mut folders, &mut exes, &guard);
        assert_eq!(Ok(()), nothing, "no Epic: nothing to read");
    }

    #[test]
    fn xbox_games_are_found_through_the_gaming_root_file() {
        let dir = TempDir::new();
        let (drive, guard) = (dir.join("D"), guard_in(&dir));
        let mut root = b"RGBX".to_vec();
        root.extend(2i32.to_le_bytes());
        root.extend("\\XboxGames\0\\Not there\0".encode_utf16().flat_map(u16::to_le_bytes));
        fs::create_dir_all(&drive).unwrap();
        fs::write(drive.join(".GamingRoot"), root).unwrap();
        let games = drive.join("XboxGames");
        folders_in(&games, &["Forza Horizon 5/Content", "Starfield", "Riot Client/Content"]);

        let mut folders = Folders::default();
        xbox(&[drive.clone(), dir.join("E")], &mut folders, &guard);
        assert_eq!(
            Some(Some("Xbox: Forza Horizon 5")),
            folders.label(&games.join("Forza Horizon 5").join("Content")),
            "the game under Content"
        );
        assert_eq!(
            Some(Some("Xbox: Starfield")),
            folders.label(&games.join("Starfield")),
            "or its own folder"
        );
        assert_eq!(
            Some(None),
            folders.label(&games.join("Riot Client").join("Content")),
            "a launcher by its label"
        );
        assert!(
            !dir.join("error.log").exists(),
            "a drive without the file, a folder that isn't there: nothing to say"
        );
    }

    #[test]
    fn drives_game_folders_are_found_by_name() {
        let dir = TempDir::new();
        let (c, guard) = (dir.join("C"), guard_in(&dir));
        folders_in(&c.join("Games"), &["Hades II", "Tools Of The Trade"]);
        folders_in(&c.join("Riot Games"), &["Riot Client", "VALORANT"]);
        let steam = c.join("Program Files (x86)").join("Steam").join("steamapps").join("common");
        folders_in(&steam, &["Portal 2"]);
        folders_in(&c.join("Other"), &["Not A Game Folder"]);

        let mut folders = Folders::default();
        drives(std::slice::from_ref(&c), &mut folders, &guard);
        let mut games: Vec<(&str, &str)> = folders.games().map(|(path, label)| (file_name(path), label)).collect();
        games.sort();
        assert_eq!(
            vec![
                ("Hades II", "Hades II"),
                ("Portal 2", "Portal 2"),
                ("Tools Of The Trade", "Tools Of The Trade"),
                ("VALORANT", "VALORANT")
            ],
            games,
            "each folder in a game folder, by its name"
        );
        assert_eq!(
            Some(None),
            folders.label(&c.join("Riot Games").join("Riot Client")),
            "but not a launcher"
        );
    }

    // The registry here is the checks' own (data.rs): on Windows the same code reads the real one.
    #[cfg(not(windows))]
    #[test]
    fn gog_ubisoft_and_installed_apps_are_read_from_the_registry() {
        let dir = TempDir::new();
        let guard = guard_in(&dir);
        let at = |name: &str| dir.join(name).display().to_string();
        let names = [
            "Witcher 3",
            "Witcher 3 DLC",
            "Anno 1800",
            "Battlefield 6",
            "EA Desktop",
            "Diablo IV",
            "Riot Client",
        ];
        folders_in(&dir.join(""), &names);
        let set = |key: &str, values: &[(&str, &str)]| {
            for (name, value) in values {
                registry::write_text(key, name, value);
            }
        };
        let gog_key = format!(r"HKLM\{GOG_KEY}");
        let witcher_exe = format!("{}/witcher3.exe", at("Witcher 3"));
        let witcher = [("gameName", "The Witcher 3"), ("path", &at("Witcher 3")), ("exe", &witcher_exe)];
        set(&format!(r"{gog_key}\1207664643"), &witcher);
        let dlc = [
            ("gameName", "Witcher DLC"),
            ("path", &at("Witcher 3 DLC")),
            ("dependsOn", "1207664643"),
        ];
        set(&format!(r"{gog_key}\1207664644"), &dlc);
        set(
            &format!(r"{gog_key}\1207658924"),
            &[("exe", r"C:\GOG Games\Doom\DOSBOX\dosbox.exe")],
        );
        let ubisoft_key = format!(r"HKLM\{UBISOFT_KEY}");
        set(&format!(r"{ubisoft_key}\4553"), &[("InstallDir", &format!("{}/", at("Anno 1800")))]);
        set(&format!(r"{ubisoft_key}\5"), &[("InstallDir", "bad|dir")]);
        let app = |publisher: &'static str, name: &'static str, location: String| {
            [
                ("Publisher", publisher),
                ("DisplayName", name),
                ("InstallLocation", location.leak()),
            ]
        };
        let quoted = format!("\"{}\" ", at("Battlefield 6"));
        set(
            &format!(r"HKLM\{UNINSTALL_KEY}\BF6"),
            &app("Electronic Arts", "Battlefield 6", quoted),
        );
        set(
            &format!(r"HKLM\{UNINSTALL_KEY}\EA"),
            &app("Electronic Arts", "EA app", at("EA Desktop")),
        );
        set(
            &format!(r"HKLM32\{UNINSTALL_KEY}\D4"),
            &app("Blizzard Entertainment", "Diablo IV", at("Diablo IV")),
        );
        set(
            &format!(r"{UNINSTALL_KEY}\Riot"),
            &app("Riot Games, Inc", "Riot Client", at("Riot Client")),
        );
        set(
            &format!(r"{UNINSTALL_KEY}\Edge"),
            &app("Microsoft Corporation", "Edge", at("Witcher 3")),
        );

        let (mut folders, mut exes) = (Folders::default(), Exes::default());
        gog(Hive::Machine, GOG_KEY, &mut folders, &mut exes);
        ubisoft(Hive::Machine, UBISOFT_KEY, &mut folders, &guard);
        let uninstall = [
            (Hive::Machine, UNINSTALL_KEY),
            (Hive::Machine32, UNINSTALL_KEY),
            (Hive::User, UNINSTALL_KEY),
        ];
        installed(&uninstall, &mut folders);
        let games: Vec<(&str, &str)> = folders.games().map(|(path, label)| (file_name(path), label)).collect();
        assert_eq!(
            vec![
                ("Witcher 3", "GOG: The Witcher 3"),
                ("Anno 1800", "Ubisoft: Anno 1800"),
                ("Battlefield 6", "EA: Battlefield 6"),
                ("Diablo IV", "Battle.net: Diablo IV"),
            ],
            games,
            "GOG's games without their DLC, Ubisoft's by folder, the launchers' games from both views; never a launcher"
        );
        let named: Vec<&str> = exes.0.iter().map(|(_, exe, _)| exe.as_str()).collect();
        assert_eq!(
            vec![r"C:\GOG Games\Doom\DOSBOX\dosbox.exe", witcher_exe.as_str()],
            named,
            "the exe GOG starts, also for a game without a folder (keys in the registry's order)"
        );
        let found = found(&exes, &Folders::default());
        assert_eq!(
            vec!["witcher3"],
            found.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            "but DOSBox is no game"
        );
        let log = text_of(&dir.join("error.log"));
        assert!(
            log.contains("Game scan skipped Ubisoft game 5: Illegal characters in path."),
            "a folder no path can have is said: {log}"
        );
    }

    /// The whole scan, through every source it has here: the launchers' exes first, then each folder's largest.
    #[cfg(not(windows))]
    #[test]
    fn a_scan_finds_each_game_once_under_its_launchers_name() {
        let dir = TempDir::new();
        let guard = guard_in(&dir);
        let (steam, drive) = (dir.join("Steam"), dir.join("C"));
        let apps = steam.join("steamapps");
        exe(&apps.join("common").join("Portal 2").join("portal2.exe"), 500);
        exe(&apps.join("common").join("wallpaper_engine").join("wallpaper64.exe"), 500);
        fs::write(apps.join("appmanifest_620.acf"), manifest(620, Some("Portal 2"), Some("Portal 2"))).unwrap();
        let wallpaper = manifest(431960, Some("Wallpaper Engine"), Some("wallpaper_engine"));
        fs::write(apps.join("appmanifest_431960.acf"), wallpaper).unwrap();
        let common = drive.join("Program Files (x86)").join("Steam").join("steamapps").join("common");
        exe(&common.join("Hades").join("x64").join("Hades.exe"), 700);
        exe(&common.join("Hades").join("x64").join("Hades-crashpad-handler.exe"), 900);
        exe(&drive.join("Games").join("DOS Classic").join("DOSBox.exe"), 900);

        let roots = Roots {
            steam: Some(steam),
            program_data: None,
            drives: vec![drive],
        };
        assert_eq!(
            vec![
                Found {
                    name: "portal2".into(),
                    label: "Steam: Portal 2".into()
                },
                Found {
                    name: "hades".into(),
                    label: "Hades".into()
                }
            ],
            scan(&roots, &guard),
            "each game once, a tool never, and a folder whose only exe is DOSBox gives nothing"
        );
        assert!(!dir.join("error.log").exists(), "{}", text_of(&dir.join("error.log")));
    }

    // ---- properties (tests\PropScanTests.cs) ----

    const TOOLS: [&str; 16] = [
        "Wallpaper Engine",
        "Steamworks Shared",
        "Steamworks Common Redistributables",
        "SteamVR",
        "Proton 8.0",
        "Proton Experimental",
        "Proton Hotfix",
        "Steam Linux Runtime",
        "Steam Linux Runtime 3.0 (sniper)",
        "SteamLinuxRuntime",
        "Lossless Scaling",
        "Soundpad",
        "Unreal Engine",
        "Steam Controller Configs",
        "Riot Client",
        "Social Club",
    ];

    // Words a game's name is made of here. Some are half of a tool's or launcher's name (Engine, Scaling, Riot, Client,
    // Club, Launcher, Runtime, Unreal …); none is a whole one, and game_words keeps the pairs apart.
    const WORDS: [&str; 48] = [
        "Cyberpunk",
        "2077",
        "Portal",
        "2",
        "Counter",
        "Strike",
        "Elden",
        "Ring",
        "Red",
        "Dead",
        "Redemption",
        "Grand",
        "Theft",
        "Auto",
        "V",
        "Half",
        "Life",
        "Doom",
        "Eternal",
        "Hades",
        "II",
        "The",
        "Witcher",
        "3",
        "Wild",
        "Hunt",
        "of",
        "League",
        "Legends",
        "Valorant",
        "Unreal",
        "Tournament",
        "Engine",
        "Scaling",
        "Riot",
        "Club",
        "Client",
        "Launcher",
        "Social",
        "Runtime",
        "Linux",
        "Controller",
        "Configs",
        "Wallpapers",
        "Games",
        "Shared",
        "Steamboat",
        "Willie",
    ];

    fn game_words(g: &mut Gen, min: i64, max: i64) -> Vec<String> {
        let mut words: Vec<String> = (0..g.int(min, max)).map(|_| g.pick(&WORDS).to_string()).collect();
        for i in 1..words.len() {
            if matches!(
                (words[i - 1].as_str(), words[i].as_str()),
                ("Unreal", "Engine") | ("Riot", "Client") | ("Social", "Club")
            ) {
                words[i] = "Tournament".to_string();
            }
        }
        words
    }

    fn words(g: &mut Gen, min: i64, max: i64) -> String {
        game_words(g, min, max).join(" ")
    }

    fn any_case(g: &mut Gen, s: &str) -> String {
        match g.int(0, 3) {
            0 => s.to_string(),
            1 => s.to_lowercase(),
            2 => s.to_uppercase(),
            _ => s
                .chars()
                .map(|c| if g.bool() { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() })
                .collect(),
        }
    }

    /// The name as a folder might spell it: any case, and each space as a space, _ or -.
    fn spelled(g: &mut Gen, name: &str, doubled: bool) -> String {
        let cased = any_case(g, name);
        let mut out = String::new();
        for c in cased.chars() {
            match c {
                ' ' if doubled => out += g.pick(&[" ", "_", "-", "__", " - ", "  "]),
                ' ' => out += g.pick(&[" ", "_", "-"]),
                c => out.push(c),
            }
        }
        out
    }

    /// A tool or launcher in some spelling: also SteamLinuxRuntime with its suffixes and an Unreal Engine install.
    fn tool_folder(g: &mut Gen, doubled: bool) -> String {
        let k = g.int(0, TOOLS.len() as i64 + 1) as usize;
        if k == TOOLS.len() {
            let ue = any_case(g, "UE");
            return format!("{ue}{}{}.{}", g.pick(&["_", " ", "-"]), g.int(4, 5), g.int(0, 27));
        }
        if k == TOOLS.len() + 1 {
            let name = g.pick(&["SteamLinuxRuntime", "Steam Linux Runtime", "SteamLinux Runtime"]);
            return spelled(g, name, doubled) + g.pick(&["", "_sniper", "_soldier", " 3.0", "-4.0 (medic)"]);
        }
        spelled(g, TOOLS[k], doubled)
    }

    // 51e6e86: Wallpaper Engine was dropped by its Steam name and added again by the pass over the drives under its
    // folder's name, wallpaper_engine. Now a tool or launcher is one in every spelling (any case, _ or - for a space,
    // SteamLinuxRuntime_sniper, UE_5.4), whether it is the label, the folder or both that name it.
    #[test]
    fn prop_es_tools_are_rejected_in_every_spelling() {
        prop::for_all_holds(
            "scan: a tool or launcher is kept out however its label or folder spells it",
            0,
            |g| {
                let (tool, game) = (tool_folder(g, true), words(g, 2, 3));
                let prefix = g.pick(&["", "Steam: ", "Epic: ", "GOG: ", "Xbox: ", "Ubisoft: ", "EA: "]);
                let parents = ["common", "Games", "XboxGames", "Riot Games", "Rockstar Games", "Epic Games", ""];
                let parent = g.pick(&parents).to_string();
                match g.int(0, 3) {
                    0 => [tool.clone(), tool, parent], // the drives' pass: the folder's name is all there is
                    1 => {
                        // a launcher's name for it, a folder that says nothing
                        let tool = g.pick(&TOOLS);
                        let name = spelled(g, tool, true);
                        [format!("{prefix}{name}"), format!("app{}", g.int(1, 99999)), parent]
                    }
                    2 => [format!("{prefix}{game}"), tool, parent], // a folder that says it, whatever the label
                    _ => {
                        let label = format!("{prefix}{}", spelled(g, "Launcher", false));
                        let parent = g.pick(&["Rockstar Games", "Epic Games"]);
                        let parent = spelled(g, parent, true);
                        [label, any_case(g, "Launcher"), parent]
                    }
                }
            },
            |[label, folder, parent]| not_a_game(label, folder, parent),
        );
    }

    // 51e6e86, the other way round: the filter must not start taking games for tools. A name made of ordinary words
    // (half a tool's name among them) is a game under any launcher's label, in any folder spelling, anywhere; and a
    // folder called Launcher is one only directly under Rockstar Games or Epic Games.
    #[test]
    fn prop_es_ordinary_games_are_kept() {
        prop::for_all_holds(
            "scan: a game whose name is no tool's or launcher's is never kept out",
            0,
            |g| {
                let mut launcher = g.one_in(10);
                let words = if launcher {
                    vec!["Launcher".to_string()]
                } else {
                    game_words(g, 1, 4)
                };
                if words == ["Launcher"] {
                    launcher = true;
                }
                let name = words.join(" ");
                let prefixes = [
                    "",
                    "Steam: ",
                    "Epic: ",
                    "GOG: ",
                    "Xbox: ",
                    "Ubisoft: ",
                    "Riot: ",
                    "Rockstar: ",
                    "Battle.net: ",
                ];
                let prefix = g.pick(&prefixes);
                let parent = if launcher {
                    g.pick(&[
                        "common",
                        "Games",
                        "XboxGames",
                        "Riot Games",
                        "Content",
                        "Rockstar",
                        "Epic Games Launcher",
                        "",
                    ])
                } else {
                    g.pick(&[
                        "common",
                        "Games",
                        "XboxGames",
                        "Riot Games",
                        "Rockstar Games",
                        "Epic Games",
                        "Content",
                        "",
                    ])
                };
                let mut folder = if g.one_in(6) {
                    "Content".to_string()
                } else {
                    let of = if g.bool() { name.clone() } else { self::words(g, 2, 3) };
                    spelled(g, &of, true)
                };
                if !launcher && folder.eq_ignore_ascii_case("Launcher") {
                    folder += " 2";
                }
                let label = if g.bool() { name.clone() } else { any_case(g, &name) };
                [format!("{prefix}{label}"), folder, parent.to_string()]
            },
            |[label, folder, parent]| !not_a_game(label, folder, parent),
        );
    }

    /// One made-up library: Steam's folders (the folder, the name its manifest gives it or none, a game?), Riot
    /// Games' and Rockstar Games' folders, and the passes in the order they run (0 Steam's manifests, 1 the drives'
    /// pass over its common folder, 2 Riot Games, 3 Rockstar Games).
    #[derive(Debug)]
    struct Library {
        steam: Vec<(String, Option<String>, bool)>,
        riot: Vec<String>,
        rockstar: Vec<String>,
        riot_tools: Vec<String>,
        rockstar_tools: Vec<String>,
        passes: Vec<i64>,
    }

    fn a_library(g: &mut Gen) -> Library {
        let mut lib = Library {
            steam: Vec::new(),
            riot: Vec::new(),
            rockstar: Vec::new(),
            riot_tools: Vec::new(),
            rockstar_tools: Vec::new(),
            passes: Vec::new(),
        };
        let mut n = 0;
        let mut seen = HashSet::new();
        let (games, tools) = (g.int(1, 4), g.int(1, 4));
        for _ in 0..games {
            let name = words(g, 1, 3);
            let folder = format!("{} {n}", spelled(g, &name, false));
            n += 1;
            let name = if g.one_in(4) {
                None
            } else {
                Some(format!("{} {n}", words(g, 1, 3)))
            };
            lib.steam.push((folder, name, true));
        }
        let mut by_label_only = false;
        for _ in 0..tools {
            if g.one_in(4) {
                // A tool only its Steam name gives away. The passes that know a name come before the drives' in the scan.
                let name = g.pick(&[
                    "Wallpaper Engine",
                    "Proton 9.0",
                    "Steamworks Common Redistributables",
                    "SteamVR",
                    "Soundpad",
                ]);
                lib.steam.push((format!("app {n}"), Some(any_case(g, name)), false));
                n += 1;
                by_label_only = true;
                continue;
            }
            let folder = tool_folder(g, false).replace(" (", " ").replace(')', "");
            if !seen.insert(ignore_case(&folder)) {
                continue;
            }
            let name = if g.bool() {
                None
            } else if g.bool() {
                Some(folder.clone())
            } else {
                Some(g.pick(&["Wallpaper Engine", "Some Tool", "Counter-Strike 2"]).to_string())
            };
            lib.steam.push((folder, name, false));
        }
        for _ in 0..g.int(0, 2) {
            let name = words(g, 1, 2);
            lib.riot.push(format!("{} {n}", spelled(g, &name, false)));
            n += 1;
        }
        for _ in 0..g.int(0, 2) {
            let name = words(g, 1, 2);
            lib.rockstar.push(format!("{} {n}", spelled(g, &name, false)));
            n += 1;
        }
        if g.bool() {
            lib.riot_tools.push(spelled(g, "Riot Client", false));
        }
        if g.bool() {
            lib.rockstar_tools.push(any_case(g, "Launcher"));
        }
        if g.bool() {
            lib.rockstar_tools.push(spelled(g, "Social Club", false));
        }
        lib.steam = g.shuffle(std::mem::take(&mut lib.steam));
        let mut passes = vec![0, 1, 2, 3];
        passes.extend(g.list(0, 3, |g| g.int(0, 3)));
        lib.passes = g.shuffle(passes);
        if by_label_only {
            let first = lib.passes.iter().position(|&p| p == 0).unwrap();
            lib.passes.remove(first);
            lib.passes.insert(0, 0);
        }
        lib
    }

    /// The folder counts as a game now, or would if a later pass brought it under a game's name.
    fn is_in(folders: &mut Folders, dir: &Path, name: &str) -> bool {
        matches!(label_in(folders, dir, name), Some(Some(_))) || folders.add(&dir.join(name).to_string_lossy(), "Steam: Some Game")
    }

    // 51e6e86: whether Wallpaper Engine ended up in the list depended on which pass saw its folder, and under Riot Games
    // and Rockstar Games every folder counted, launchers included. Now, in whatever order the passes run and however
    // often, the folders found are exactly the games: every source's folder goes through the one filter, and a folder
    // that was kept out stays out under any other name.
    #[test]
    fn prop_es_scan_is_the_same_in_any_order() {
        let dir = TempDir::new();
        let guard = guard_in(&dir);
        let mut n = 0;
        prop::for_all(
            "scan: in any order of the passes the folders found are the games, and never a tool or a launcher",
            60,
            a_library,
            |lib| {
                let home = dir.join(&format!("lib{n}"));
                n += 1;
                let apps = home.join("steamapps");
                let (common, riot, rockstar) = (apps.join("common"), home.join("Riot Games"), home.join("Rockstar Games"));
                for d in [&common, &riot, &rockstar] {
                    fs::create_dir_all(d).unwrap();
                }
                let mut id = 100;
                for (folder, name, _) in &lib.steam {
                    fs::create_dir_all(common.join(folder)).unwrap();
                    if let Some(name) = name {
                        fs::write(
                            apps.join(format!("appmanifest_{id}.acf")),
                            manifest(id + 1, Some(name), Some(folder)),
                        )
                        .unwrap();
                        id += 1;
                    }
                }
                for f in lib.riot.iter().chain(&lib.riot_tools) {
                    fs::create_dir_all(riot.join(f)).unwrap();
                }
                for f in lib.rockstar.iter().chain(&lib.rockstar_tools) {
                    fs::create_dir_all(rockstar.join(f)).unwrap();
                }

                let mut folders = Folders::default();
                for pass in &lib.passes {
                    match pass {
                        0 => steam_libraries(std::slice::from_ref(&apps), &mut folders, &guard),
                        1 => subfolders(&common, &mut folders).unwrap(),
                        2 => subfolders(&riot, &mut folders).unwrap(),
                        _ => subfolders(&rockstar, &mut folders).unwrap(),
                    }
                }

                let full = |p: PathBuf| full_path(&p.to_string_lossy()).unwrap();
                let mut expected = Vec::new();
                for (folder, _, game) in &lib.steam {
                    let label = label_in(&folders, &common, folder).map(|l| l.map(str::to_string));
                    if *game {
                        expected.push(full(common.join(folder)));
                        if !matches!(label, Some(Some(_))) {
                            return Some(format!("the game {folder:?} is {label:?}"));
                        }
                    } else if is_in(&mut folders, &common, folder) {
                        return Some(format!("the tool {folder:?} is in, as {label:?}"));
                    }
                }
                expected.extend(lib.riot.iter().map(|f| full(riot.join(f))));
                expected.extend(lib.rockstar.iter().map(|f| full(rockstar.join(f))));
                for f in &lib.riot_tools {
                    if is_in(&mut folders, &riot, f) {
                        return Some(format!("Riot's {f:?} is in"));
                    }
                }
                for f in &lib.rockstar_tools {
                    if is_in(&mut folders, &rockstar, f) {
                        return Some(format!("Rockstar's {f:?} is in"));
                    }
                }
                let mut found: Vec<String> = folders.games().map(|(path, _)| path.to_string()).collect();
                found.sort_by_cached_key(|p| ignore_case(p));
                expected.sort_by_cached_key(|p| ignore_case(p));
                (found != expected).then(|| format!("found {found:?}, not {expected:?}"))
            },
        );
    }

    // 51e6e86: one manifest that couldn't be read, or one library path with a typo, stopped the scan of all of Steam.
    // Now any number of broken manifests and libraries among the good ones costs exactly themselves: every game with a
    // good manifest is found under Steam's name, and nothing else is.
    #[test]
    fn prop_es_broken_manifests_skip_only_themselves() {
        let dir = TempDir::new();
        let guard = guard_in(&dir);
        let mut n = 0;
        prop::for_all(
            "scan: broken manifests and libraries among the good ones cost only themselves",
            50,
            |g| {
                // Each: 0 a game, 1 noise, 2 empty, 3 an install folder no path can have, 4 no install folder, 5 a
                // folder that isn't there.
                let mut items = g.list(1, 5, |_| 0);
                items.extend(g.list(0, 6, |g| g.int(1, 5)));
                let items = g.shuffle(items);
                // 0 a library, 1 one that isn't there, 2 a path no folder can have, 3 no path.
                let mut libs = vec![0, 0];
                libs.extend(g.list(0, 3, |g| g.int(1, 3)));
                (items, g.shuffle(libs), g.next())
            },
            |(items, libs, seed)| {
                let mut noise = Gen::new(*seed, 1.0);
                let home = dir.join(&format!("lib{n}"));
                n += 1;
                let (mut libraries, mut expected) = (Vec::new(), Vec::new());
                let (mut library, mut id) = (0, 1);
                for kind in libs {
                    match kind {
                        1 => libraries.push(home.join(format!("gone{library}")).join("steamapps")),
                        2 => libraries.push(PathBuf::from(format!("{}/bad\0path", home.display()))),
                        3 => libraries.push(PathBuf::new()),
                        _ => {
                            let apps = home.join(format!("library{library}")).join("steamapps");
                            let common = apps.join("common");
                            fs::create_dir_all(&common).unwrap();
                            libraries.push(apps.clone());
                            for item in items {
                                let (file, name) = (apps.join(format!("appmanifest_{id}.acf")), format!("Game {id}"));
                                let text = match item {
                                    0 => {
                                        fs::create_dir_all(common.join(&name)).unwrap();
                                        let path = full_path(&common.join(&name).to_string_lossy()).unwrap();
                                        expected.push(format!("{path} = Steam: The {name}"));
                                        manifest(id, Some(&format!("The {name}")), Some(&name)).into_bytes()
                                    }
                                    1 => noise.bytes(1, 300),
                                    2 => Vec::new(),
                                    3 => manifest(id, Some(&name), Some("bad\0dir")).into_bytes(),
                                    4 => manifest(id, Some(&name), None).into_bytes(),
                                    _ => manifest(id, Some(&name), Some(&format!("Not Installed {id}"))).into_bytes(),
                                };
                                fs::write(&file, text).unwrap();
                                id += 1;
                            }
                        }
                    }
                    library += 1;
                }
                let mut folders = Folders::default();
                steam_libraries(&libraries, &mut folders, &guard);
                let mut found: Vec<String> = folders.games().map(|(path, label)| format!("{path} = {label}")).collect();
                found.sort();
                expected.sort();
                (found != expected).then(|| format!("found {} of the {} games: {found:?}", found.len(), expected.len()))
            },
        );
    }

    // 51e6e86: GOG runs each DOS and adventure classic through its own copy of DOSBox or ScummVM, and the scan took that
    // one exe for every one of them. Whatever the game's folder and however the exe is spelled (DOSBox.exe, dosbox-x,
    // dosbox_staging), it is never the game; an ordinary game's exe still is.
    #[test]
    fn prop_es_shared_emulators_are_never_games() {
        const GAMES: [&str; 12] = [
            "Cyberpunk2077",
            "cs2",
            "GTA5",
            "RDR2",
            "VALORANT-Win64-Shipping",
            "witcher3",
            "eldenring",
            "Hades2",
            "DOOMEternalx64vk",
            "portal2",
            "hl2",
            "bg3_dx11",
        ];
        prop::for_all(
            "scan: DOSBox and ScummVM are never taken as a game, whatever the title, and a game's own exe is",
            0,
            |g| {
                let title = words(g, 1, 3);
                let title = spelled(g, &title, false);
                let emulator = g.bool();
                let exe = if !emulator {
                    format!("{}{}", g.pick(&GAMES), g.pick(&["", "", "_x64", "-win64"]))
                } else if g.bool() {
                    "scummvm".to_string()
                } else {
                    let tail = format!("-{}", g.text(&format!("{LOWER}{DIGITS}-_."), 0, 8));
                    format!(
                        "dosbox{}",
                        g.pick(&["", "", "-x", "_staging", "-staging", "0.74", "_x64", tail.as_str()])
                    )
                };
                let folder = g.pick(&["/", "/DOSBOX/", "/bin/"]);
                let cased = any_case(g, &exe);
                let path = format!("C:/GOG Games/{title}{folder}{cased}{}", g.pick(&[".exe", ".EXE", ".Exe", ""]));
                (path, emulator)
            },
            |(path, emulator)| match normalize(path) {
                None => Some("the path has no exe name".to_string()),
                Some(name) if skipped_exe(&name) != *emulator => {
                    Some(format!("{name} is{} taken as a game", if *emulator { "" } else { " not" }))
                }
                Some(_) => None,
            },
        );
    }

    fn json_string(g: &mut Gen, s: &str) -> String {
        let mut out = String::from("\"");
        for c in s.chars() {
            match c {
                '"' => out += "\\\"",
                '\\' => out += "\\\\",
                '\n' => out += "\\n",
                '\r' => out += "\\r",
                '\t' => out += "\\t",
                '/' if g.bool() => out += "\\/",
                c if c < ' ' || (c > '~' && g.bool()) => {
                    out += &if g.bool() {
                        format!("\\u{:04x}", c as u32)
                    } else {
                        format!("\\u{:04X}", c as u32)
                    };
                }
                c => out.push(c),
            }
        }
        out + "\""
    }

    const VALUE_CHARS: &str = "abcXYZ 019:-_'.,!&()/\\{}\t[]#é日ß";

    // 91f78cc and before: Epic's manifests are JSON. A value written the way JSON writes it (quotes, backslashes, which
    // every Windows path has, line breaks and \u escapes) is the value read back, from among any other keys.
    #[test]
    fn prop_es_json_values_round_trip() {
        prop::for_all(
            "scan: a value written into an Epic manifest is the value read from it",
            0,
            |g| {
                let mut entries = Vec::new();
                for i in 0..g.int(1, 8) {
                    let mut value = if g.one_in(8) {
                        String::new()
                    } else {
                        g.text(&format!("{VALUE_CHARS}\"\"\\\\\n\r\u{1}\u{e9}\u{65e5}\u{2028}"), 1, 30)
                    };
                    if g.one_in(4) {
                        value = format!("D:\\Epic Games\\{value}\\");
                    }
                    let key = g.pick(&["DisplayName", "InstallLocation", "LaunchExecutable", "K"]);
                    let key = if i == 0 { key.to_string() } else { format!("{key}{i}") };
                    let written = json_string(g, &value);
                    entries.push((key, value, written, g.pick(&[": ", ":", " : ", ":\t", " :\n\t"])));
                }
                (g.shuffle(entries), g.pick(&["\n", " ", "\r\n\t", ""]))
            },
            |(entries, gap)| {
                let fields: Vec<String> = entries
                    .iter()
                    .map(|(key, _, written, sep)| format!("\"{key}\"{sep}{written}"))
                    .collect();
                let fields = fields.join(&format!(",{gap}"));
                let text = format!("{{{gap}{fields},{gap}\"AppCategories\": [\"public\", \"games\"]{gap}}}");
                for (key, value, written, _) in entries {
                    let read = json(&text, key);
                    if read.as_ref() != Some(value) {
                        return Some(format!("{key:?} written as {written} reads back as {read:?}, not {value:?}"));
                    }
                }
                (json(&text, "Missing").is_some() || json(&text, "AppCategories").is_some())
                    .then(|| "a key without a text value has one".to_string())
            },
        );
    }

    // 51e6e86: a manifest that is half written, or not a manifest at all, must cost only itself, so the readers never
    // panic, whatever the text: noise, a value with an escape that isn't one (\u12, \x, \c), a quote left open.
    #[test]
    fn prop_es_manifest_readers_never_throw() {
        prop::for_all(
            "scan: the manifest readers give a value or nothing for any text, and never throw",
            0,
            |g| {
                const ODD: &str = "\\\\\\uxcpPk01aZ{}[]()<>*+?|^$ :\t\n\"";
                let key = g.pick(&["name", "installdir", "DisplayName", "InstallLocation"]);
                let text = match g.int(0, 3) {
                    0 => g.text(&format!("{ODD}\"\""), 0, 80),
                    1 => {
                        let (value, more) = (g.text(&ODD.replace('"', ""), 0, 30), g.text(ODD, 0, 10));
                        format!("{{ \"{key}\": \"{value}\", \"x\": \"{more}")
                    }
                    2 => format!("\"{key}\"\t\t\"{}", g.text(ODD, 0, 30)),
                    _ => {
                        let utf8 = String::from_utf8_lossy(&g.bytes(0, 200)).into_owned();
                        let sep = g.pick(&[" ", ":", ": \"", "\t\""]);
                        let bytes = g.bytes(0, 60);
                        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
                        format!("{utf8}\"{key}\"{sep}{}", String::from_utf16_lossy(&units))
                    }
                };
                (key.to_string(), text)
            },
            |(key, text)| {
                steam::vdf(text, key);
                let found = json(text, key).is_some() && !text.contains(&format!("\"{key}\""));
                found.then(|| "a value for a key the text doesn't have".to_string())
            },
        );
    }

    fn gaming_root_file(folders: &[String], count: i32) -> Vec<u8> {
        let mut bytes = b"RGBX".to_vec();
        bytes.extend(count.to_le_bytes());
        for f in folders {
            bytes.extend(format!("{f}\0").encode_utf16().flat_map(u16::to_le_bytes));
        }
        bytes
    }

    // 91f78cc: the Xbox app's games are found through the .GamingRoot file at a drive's root. Any list of folders
    // written the way the Xbox app writes it reads back as that list; a file cut short gives the folders that were
    // whole (and at most one more, cut); noise gives folders or none and never panics.
    #[test]
    fn prop_es_gaming_root_round_trips() {
        prop::for_all(
            "scan: the folders written into a .GamingRoot file are the folders read from it, also when it is cut short",
            0,
            |g| {
                let mut folders: Vec<String> = Vec::new();
                let made = g.list(0, 6, |g| {
                    let slash = if g.bool() { "\\" } else { "" };
                    format!("{slash}{}x", g.text("abcXYZ 019_-.\\é日", 0, 14).trim())
                });
                for folder in made {
                    if !folders.contains(&folder) {
                        folders.push(folder);
                    }
                }
                let count = if g.one_in(4) { g.int(0, 99) } else { folders.len() as i64 };
                (folders, g.int(0, 1000), count as i32)
            },
            |(folders, cut, count)| {
                let data = gaming_root_file(folders, *count);
                let read = gaming_roots(&data);
                if read != *folders {
                    return Some(format!("read back as {read:?}"));
                }
                let short = gaming_roots(&data[..*cut as usize % (data.len() + 1)]);
                if short.len() > folders.len() {
                    return Some(format!("a file cut short has more folders: {short:?}"));
                }
                let whole = short.len().saturating_sub(1);
                (short[..whole] != folders[..whole]).then(|| format!("a file cut short reads as {short:?}"))
            },
        );
        prop::for_all_holds(
            "scan: a .GamingRoot file that is noise gives folders or none, and never throws",
            0,
            |g| {
                let mut data = g.bytes(0, 120);
                if !g.one_in(4) {
                    let n = data.len().min(4);
                    data[..n].copy_from_slice(&b"RGBX"[..n]);
                }
                data
            },
            |data| {
                let read = gaming_roots(data);
                let distinct: HashSet<&String> = read.iter().collect();
                read.iter().all(|f| !f.is_empty() && f == f.trim() && !f.contains('\0')) && distinct.len() == read.len()
            },
        );
    }

    // 91f78cc: the EA app, Battle.net, Riot and Rockstar register their games with Windows, and themselves, under the
    // same publisher. The launcher is never a game, in any case, with a version or a note after its name and spaces
    // around it; a game of one of those publishers is, under the launcher's prefix; anyone else's app isn't.
    #[test]
    fn prop_es_installed_launchers_are_never_games() {
        const LAUNCHERS: [&str; 11] = [
            "EA app",
            "EA Desktop",
            "Origin",
            "Battle.net",
            "Blizzard Battle.net",
            "Riot Client",
            "Rockstar Games Launcher",
            "Rockstar Games Social Club",
            "Social Club",
            "Vanguard",
            "Riot Vanguard",
        ];
        const PUBLISHERS: [(&str, &str); 4] = [
            ("Electronic Arts", "EA"),
            ("Blizzard Entertainment", "Battle.net"),
            ("Riot Games", "Riot"),
            ("Rockstar Games", "Rockstar"),
        ];
        const OTHERS: [Option<&str>; 7] = [
            Some("Microsoft Corporation"),
            Some("Valve"),
            Some("Riot"),
            Some("Rockstar"),
            Some("Electronic"),
            Some(""),
            None,
        ];
        prop::for_all(
            "scan: a launcher in Windows' installed apps is never a game, and a game of its publisher is",
            0,
            |g| {
                let (who, prefix) = g.pick(&PUBLISHERS);
                let (before, cased) = (g.pick(&["", "(c) "]), any_case(g, who));
                let mut publisher = Some(format!("{before}{cased}{}", g.pick(&["", ", Inc.", " Inc", " North America"])));
                let pad = g.pick(&["", "", " ", "  ", "\t"]);
                let kind = g.int(0, 2);
                let name = if kind == 0 {
                    let launcher = g.pick(&LAUNCHERS);
                    let launcher = any_case(g, launcher);
                    launcher + g.pick(&["", "", " 13.2.0", " (x64)", " - Beta", ".exe", ": Setup"])
                } else {
                    words(g, 1, 4)
                };
                if kind == 2 {
                    publisher = g.pick(&OTHERS).map(str::to_string);
                }
                (publisher, format!("{pad}{name}{}", g.pick(&["", " "])), kind, prefix)
            },
            |(publisher, name, kind, prefix)| {
                let label = installed_label(publisher.as_deref(), Some(name));
                match kind {
                    1 if label != Some(format!("{prefix}: {}", name.trim())) => Some(format!("the game is {label:?}")),
                    1 => None,
                    0 => label.map(|label| format!("the launcher is a game: {label:?}")),
                    _ => label.map(|label| format!("another publisher's app is a game: {label:?}")),
                }
            },
        );
    }
}
