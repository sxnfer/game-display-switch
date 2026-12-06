//! Steam's Play. Steam marks a game as running (HKCU\Software\Valve\Steam\Apps\[id]\Running = 1) as soon as Play
//! is pressed, before the game's process exists. Windows signals the registry change, so watching for it costs
//! nothing while idle. Here: which apps Steam says run, the name Steam has for an app id (the label the game scan
//! gives that game in games.txt), which game ends the wait for the one Steam is starting, and the thread that
//! sleeps inside Windows until Steam's key changes. What is switched for it is the engine's business.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::data::{registry, Data, Hive};
use crate::discover;
use crate::games::ignore_case;
use crate::guard::Guard;

/// A game was found running while Steam is starting `steam_game` (None: it isn't starting one). True if that ends
/// the wait for Steam's game: it is that game, or another exe with the same label.
pub fn ends_steam_window(steam_game: Option<&str>, steam_label: Option<&str>, found: &str, found_label: Option<&str>) -> bool {
    let Some(steam_game) = steam_game else { return true };
    if ignore_case(steam_game) == ignore_case(found) {
        return true;
    }
    let label = steam_label.filter(|label| !label.is_empty());
    label.is_some_and(|label| found_label.is_some_and(|found| ignore_case(label) == ignore_case(found)))
}

fn apps_key(data: &Data) -> String {
    format!(r"{}\Apps", data.steam_key)
}

/// The ids of the apps Steam marks as running. None: Steam's key isn't there (or can't be read).
// Why: the C# app takes a key as an app's if .NET's int.TryParse reads its name, which allows a sign and spaces
// round the number, and takes Running only as a REG_DWORD of 1.
pub fn running_apps(data: &Data) -> Option<HashSet<i32>> {
    let apps = apps_key(data);
    let ids = registry::subkeys(Hive::User, &apps)?
        .into_iter()
        .filter_map(|key| Some((key.trim().parse::<i32>().ok()?, key)));
    let running = ids.filter(|(_, key)| registry::read_int(&format!(r"{apps}\{key}"), "Running") == Some(1));
    Some(running.map(|(id, _)| id).collect())
}

/// After a change under Steam's key: the apps that run now and didn't before, lowest id first. An app that
/// stopped running is nobody's news: its process ending is what the engine goes by.
pub fn started(was: &HashSet<i32>, now: &HashSet<i32>) -> Vec<i32> {
    let mut ids: Vec<i32> = now.difference(was).copied().collect();
    ids.sort_unstable();
    ids
}

/// Every value of a key in one of Steam's text files: `"key"`, white space, `"value"`.
// Why: the C# app reads these with the pattern "key"\s+"([^"]*)" rather than a parser, so a value ends at the first
// quote in it. .NET's \s is the set of char::is_whitespace.
fn vdf_all(text: &str, key: &str) -> Vec<String> {
    let quoted = format!("\"{key}\"");
    let (mut values, mut from) = (Vec::new(), 0);
    while let Some(found) = text[from..].find(&quoted) {
        let at = from + found;
        let rest = &text[at + quoted.len()..];
        let value = rest.trim_start_matches(char::is_whitespace);
        let value = if value.len() < rest.len() { value.strip_prefix('"') } else { None };
        match value.and_then(|value| Some((value, value.find('"')?))) {
            Some((value, end)) => {
                values.push(value[..end].to_string());
                from = text.len() - value.len() + end + 1; // on after the value's closing quote
            }
            None => from = at + 1, // not a key with a value: the closing quote may open the next
        }
    }
    values
}

/// The first value of a key; None if the file has no such key.
pub fn vdf(text: &str, key: &str) -> Option<String> {
    vdf_all(text, key).into_iter().next()
}

// Why: .NET's File.ReadAllText turns bytes that aren't UTF-8 into U+FFFD and drops a byte order mark.
pub fn read(file: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(file)?;
    Ok(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_string())
}

/// Every Steam library's steamapps folder: Steam's own, and the ones its library list names. A list that can't be
/// read, a path with a typo or a drive that is gone skips only itself.
pub fn libraries(steam: &Path, guard: &Guard) -> Vec<PathBuf> {
    let mut libs = vec![steam.to_path_buf()];
    let list = steam.join("steamapps").join("libraryfolders.vdf");
    if list.is_file() {
        match read(&list) {
            // In the file a path's backslashes are doubled.
            Ok(text) => libs.extend(
                vdf_all(&text, "path")
                    .iter()
                    .filter(|p| !p.is_empty())
                    .map(|p| p.replace(r"\\", r"\").into()),
            ),
            Err(e) => discover::skipped(guard, "Steam's library list", &discover::dotnet(&e, &list, true)),
        }
    }
    let mut seen = HashSet::new();
    libs.retain(|lib| seen.insert(ignore_case(&lib.to_string_lossy())));
    libs.retain(|lib| {
        let bad = discover::bad_chars(&lib.to_string_lossy());
        if bad {
            discover::skipped(guard, &format!("Steam library {}", lib.display()), discover::ILLEGAL);
        }
        !bad
    });
    libs.into_iter()
        .map(|lib| lib.join("steamapps"))
        .filter(|apps| apps.is_dir())
        .collect()
}

/// "Steam: Dying Light: The Beast" for a Steam app id, from the app's manifest in the Steam folder `steam` or one of
/// its libraries: the label the game scan gives that game. None: Steam has no installed app with this id.
// Why "Steam: " alone for a manifest with neither a name nor a folder: the C# app adds nothing to the prefix there.
pub fn label_in(steam: &Path, app_id: i32, guard: &Guard) -> Option<String> {
    libraries(steam, guard).iter().find_map(|apps| {
        let manifest = apps.join(format!("appmanifest_{app_id}.acf"));
        if !manifest.is_file() {
            return None;
        }
        match read(&manifest) {
            Ok(text) => {
                let name = vdf(&text, "name").or_else(|| vdf(&text, "installdir"));
                Some(format!("Steam: {}", name.unwrap_or_default()))
            }
            Err(e) => {
                let what = format!("Steam app {app_id} in {}", apps.display());
                discover::skipped(guard, &what, &discover::dotnet(&e, &manifest, true));
                None
            }
        }
    })
}

/// Steam's folder, as the registry names it. None without Steam.
pub fn folder(data: &Data) -> Option<PathBuf> {
    let steam = registry::read_text(Hive::User, data.steam_key, "SteamPath");
    steam.filter(|path| !path.is_empty()).map(PathBuf::from)
}

/// The same, with the Steam folder the registry names. Runs on the UI thread, the moment Play is pressed.
pub fn label(data: &Data, app_id: i32, guard: &Guard) -> Option<String> {
    label_in(&folder(data)?, app_id, guard)
}

#[cfg(windows)]
pub use win::{stop, watch};

#[cfg(windows)]
mod win {
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicPtr, Ordering::Relaxed};

    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET,
        REG_NOTIFY_CHANGE_NAME,
    };
    use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE};

    use crate::{tray, App};

    /// Without Steam's key the watcher looks for it again this often: one registry lookup a minute.
    const LOOK_AGAIN_MS: u32 = 60_000;

    /// The event that ends the watcher. A handle is a plain number to Windows; it is never read as a pointer here.
    static STOP: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

    /// Starts the watcher: a thread that posts `STEAM_STARTED` with the app id to the UI thread for each app Steam
    /// marks as running from now on. An app that is marked already is not reported: its process is found by the scan.
    pub fn watch(app: &'static App) {
        // SAFETY: no security attributes and no name; the handle lives until the process ends.
        let stop = unsafe { CreateEventW(None, true, false, PCWSTR::null()) };
        let started = stop.map_err(|e| e.to_string()).and_then(|stop| {
            STOP.store(stop.0, Relaxed);
            let thread = std::thread::Builder::new().name("Steam watcher".to_string());
            thread.spawn(move || run(app)).map_err(|e| e.to_string())
        });
        if let Err(e) = started {
            app.guard.error("Steam watcher", &e); // switching still works through the process scan
        }
    }

    /// Ends the watcher, at exit. Without a watcher this does nothing.
    pub fn stop() {
        let stop = HANDLE(STOP.load(Relaxed));
        if !stop.is_invalid() {
            // SAFETY: the event `watch` made, which is never closed.
            let _ = unsafe { SetEvent(stop) };
        }
    }

    /// Follows Steam's key while it is there. Without it (Steam installed after the app started, or uninstalled)
    /// it looks again once a minute, asleep in between. Meanwhile, and if the key can't be read, switching still
    /// works through the process scan.
    fn run(app: &App) {
        let stop = HANDLE(STOP.load(Relaxed));
        let mut logged = false;
        loop {
            match follow(app, stop) {
                Ok(true) => return,
                Ok(false) => {}
                Err(e) if !logged => {
                    app.guard.error("Steam watcher", &e);
                    logged = true;
                }
                Err(_) => {}
            }
            // SAFETY: the event `watch` made. Anything but the minute passing ends the watcher: the app is closing.
            if unsafe { WaitForSingleObject(stop, LOOK_AGAIN_MS) } != WAIT_TIMEOUT {
                return;
            }
        }
    }

    /// Reports each app Steam marks as running until stopped (true), or until there is no key to watch or Windows
    /// won't watch it (false). An error: the key can't be opened, or vanished mid-watch.
    fn follow(app: &App, stop: HANDLE) -> Result<bool, String> {
        let path = super::apps_key(&app.data);
        let mut key = HKEY::default();
        // SAFETY: the path is a NUL-ended string that lives for the call; `key` is filled in on success.
        let opened = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(&path), None, KEY_NOTIFY, &mut key) };
        if opened == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if opened != ERROR_SUCCESS {
            return Err(format!(r"Couldn't open HKCU\{path}: Windows error {}", opened.0));
        }
        // SAFETY: no security attributes and no name; closed below.
        let result = match unsafe { CreateEventW(None, false, false, PCWSTR::null()) } {
            Ok(changed) => {
                let result = report(app, key, changed, stop);
                // SAFETY: the event made just above, closed once.
                let _ = unsafe { CloseHandle(changed) };
                result
            }
            Err(e) => Err(e.to_string()),
        };
        // SAFETY: the key opened above, closed once.
        let _ = unsafe { RegCloseKey(key) };
        result
    }

    fn report(app: &App, key: HKEY, changed: HANDLE, stop: HANDLE) -> Result<bool, String> {
        const CHANGED: WAIT_EVENT = WAIT_EVENT(WAIT_OBJECT_0.0 + 1);
        let read = || super::running_apps(&app.data).ok_or("Steam's key is gone, or can't be read");
        let mut was: HashSet<i32> = read()?;
        loop {
            // SAFETY: the key and the event are open for as long as this function runs. Windows sets the event at
            // the next change in the key or below it, once: so it is asked again after every change.
            let asked =
                unsafe { RegNotifyChangeKeyValue(key, true, REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET, Some(changed), true) };
            if asked != ERROR_SUCCESS {
                return Ok(false);
            }
            // SAFETY: two open events. The thread sleeps here, inside Windows, until one of them is set.
            match unsafe { WaitForMultipleObjects(&[stop, changed], false, INFINITE) } {
                WAIT_OBJECT_0 => return Ok(true),
                CHANGED => {}
                failed => return Err(format!("Waiting for Steam's key failed: {}", failed.0)),
            }
            let now = read()?;
            for id in super::started(&was, &now) {
                tray::post(tray::STEAM_STARTED, id as isize);
            }
            was = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop;
    use crate::testkit::{text_of, TempDir};

    #[test]
    fn only_steams_game_ends_its_window() {
        const CS2: Option<&str> = Some("Steam: Counter-Strike 2");
        assert!(
            ends_steam_window(None, None, "cs2", CS2),
            "Steam isn't starting anything: nothing to keep"
        );
        assert!(ends_steam_window(Some("cs2"), CS2, "cs2", CS2), "the game Steam is starting");
        assert!(ends_steam_window(Some("cs2"), CS2, "CS2", None), "the same exe, whatever the case");
        assert!(
            !ends_steam_window(Some("cs2"), CS2, "valorant", Some("VALORANT")),
            "another game: the window stays"
        );
        assert!(
            !ends_steam_window(Some("cs2"), CS2, "valorant", None),
            "another game without a label"
        );
        assert!(
            ends_steam_window(
                Some("game"),
                Some("Steam: Some Game"),
                "game-win64-shipping",
                Some("Steam: Some Game")
            ),
            "another exe of the same Steam game"
        );
        assert!(
            !ends_steam_window(Some("cs2"), None, "valorant", None),
            "no labels: only the name counts"
        );
        assert!(
            !ends_steam_window(Some("cs2"), Some(""), "valorant", Some("")),
            "empty labels don't match each other"
        );
    }

    // Any game found running ended the 60 s wait for the game Steam was starting, so what was switched for Steam's
    // game was put back before it showed up (4feec3b). Only that game ends it: the same exe whatever the case, or
    // another exe with the same label, never a game with another name and another (or no) label.
    #[test]
    fn prop_sw_only_steams_game_ends_the_wait() {
        const NAMES: [&str; 5] = ["cs2", "CS2", "valorant", "game", "game-win64-shipping"];
        const LABELS: [Option<&str>; 6] = [
            None,
            Some(""),
            Some("Steam: Counter-Strike 2"),
            Some("steam: counter-strike 2"),
            Some("VALORANT"),
            Some("Steam: Some Game"),
        ];
        prop::for_all(
            "the wait for Steam's game ends only for that game: its exe, or another exe with its label",
            0,
            |g| {
                let steam = if g.one_in(8) { None } else { Some(g.pick(&NAMES)) };
                (steam, g.pick(&LABELS), g.pick(&NAMES), g.pick(&LABELS))
            },
            |&(steam, label, found, found_label)| {
                let ends = ends_steam_window(steam, label, found, found_label);
                let lower = |s: &str| s.to_lowercase();
                let same_label = label.is_some_and(|l| !l.is_empty() && found_label.is_some_and(|f| lower(l) == lower(f)));
                let same = steam.is_none_or(|s| lower(s) == lower(found)) || same_label;
                (ends != same).then(|| {
                    if ends {
                        "another game ended the wait"
                    } else {
                        "Steam's own game didn't end the wait"
                    }
                    .to_string()
                })
            },
        );
    }

    #[test]
    fn vdf_values() {
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"730\"\n\t\"name\"\t\t\"Counter-Strike 2\"\n\t\"installdir\"\t\t\"Counter-Strike Global Offensive\"\n}";
        assert_eq!(Some("Counter-Strike 2".to_string()), vdf(acf, "name"), "name");
        assert_eq!(
            Some("Counter-Strike Global Offensive".to_string()),
            vdf(acf, "installdir"),
            "installdir"
        );
        assert_eq!(None, vdf(acf, "missing"), "missing key");
    }

    #[test]
    fn a_value_is_found_where_the_pattern_finds_it() {
        assert_eq!(
            None,
            vdf("\"name\"\"x\"", "name"),
            "no white space between them: not a key with a value"
        );
        assert_eq!(None, vdf("\"name\" \"x", "name"), "a value that never ends");
        assert_eq!(None, vdf("\"name\" x \"y\"", "name"), "something else comes first");
        assert_eq!(
            Some("x".to_string()),
            vdf("\"name\"name\" \"x\"", "name"),
            "the quote that ends one try opens the next"
        );
        assert_eq!(
            Some("first".to_string()),
            vdf("\"name\"\u{a0}\r\n\"first\" \"name\" \"second\"", "name"),
            "any white space, and the first of two"
        );
        assert_eq!(Some(String::new()), vdf("\"name\"\t\"\"", "name"), "an empty value is a value");
        assert_eq!(
            vec!["C:\\\\Steam", "D:\\\\Games"],
            vdf_all("\"0\" { \"path\" \"C:\\\\Steam\" } \"1\" { \"path\"\t\t\"D:\\\\Games\" }", "path"),
            "every value of a key, as the library list has them"
        );
    }

    // 91f78cc and before: a manifest is read with two small readers, not a parser. A value written into a made-up
    // Steam manifest comes back as written (spaces, braces, backslashes and non-ASCII letters included) from among
    // any other keys, and a key that isn't there gives nothing. (Values without a quote in them: the reader stops at
    // the first one.)
    #[test]
    fn prop_es_vdf_values_round_trip() {
        const VALUE_CHARS: &str = "abcXYZ 019:-_'.,!&()/\\{}\t[]#é日ß";
        prop::for_all(
            "scan: a value written into a Steam manifest is the value read from it",
            0,
            |g| {
                let n = g.int(1, 8);
                let mut entries = Vec::new();
                for i in 0..n {
                    let key = g.pick(&["name", "installdir", "appid", "k"]);
                    let key = if i == 0 { key.to_string() } else { format!("{key}{i}") };
                    let value = if g.one_in(8) { String::new() } else { g.text(VALUE_CHARS, 1, 30) };
                    let gap = g.pick(&["\t\t", " ", "\t", "  \t "]);
                    let end = g.pick(&["\n", "\r\n", "\n\t", "\n}\n\"Section\"\n{\n\t"]);
                    entries.push((key, value, gap, end));
                }
                g.shuffle(entries)
            },
            |entries| {
                let mut text = "\"AppState\"\n{\n".to_string();
                for (key, value, gap, end) in entries {
                    text += &format!("\t\"{key}\"{gap}\"{value}\"{end}");
                }
                text += "}\n";
                for (key, value, ..) in entries {
                    let read = vdf(&text, key);
                    if read.as_ref() != Some(value) {
                        return Some(format!("{key:?} reads back as {read:?}, not {value:?}"));
                    }
                }
                (vdf(&text, "missing").is_some() || vdf(&text, "nam").is_some()).then(|| "a key that isn't there has a value".to_string())
            },
        );
    }

    /// A Steam folder with a library of its own and one elsewhere, as Steam lays them out.
    fn steam_folder(dir: &TempDir) -> PathBuf {
        let (steam, other) = (dir.join("Steam"), dir.join("Other Library"));
        for apps in [steam.join("steamapps"), other.join("steamapps")] {
            std::fs::create_dir_all(apps).unwrap();
        }
        let doubled = |path: &Path| path.display().to_string().replace('\\', r"\\");
        let list = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"2\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
            doubled(&steam),
            doubled(&dir.join("a drive that is gone")),
            doubled(&other),
        );
        std::fs::write(steam.join("steamapps").join("libraryfolders.vdf"), list).unwrap();
        let manifest = |library: &Path, id: i32, body: &str| {
            let text = format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n{body}}}\n");
            std::fs::write(library.join("steamapps").join(format!("appmanifest_{id}.acf")), text).unwrap();
        };
        manifest(
            &steam,
            730,
            "\t\"name\"\t\t\"Counter-Strike 2\"\n\t\"installdir\"\t\t\"Counter-Strike Global Offensive\"\n",
        );
        manifest(&other, 3008130, "\t\"name\"\t\t\"Dying Light: The Beast\"\n");
        manifest(&other, 5, "\t\"installdir\"\t\t\"Some Folder\"\n");
        manifest(&other, 6, "");
        steam
    }

    #[test]
    fn an_app_id_is_the_label_the_scan_gives_the_game() {
        let dir = TempDir::new();
        let guard = Guard::new(dir.join("error.log"));
        let steam = steam_folder(&dir);
        let label = |id| label_in(&steam, id, &guard);
        assert_eq!(Some("Steam: Counter-Strike 2".to_string()), label(730), "in Steam's own folder");
        assert_eq!(
            Some("Steam: Dying Light: The Beast".to_string()),
            label(3008130),
            "in a library its list names"
        );
        assert_eq!(Some("Steam: Some Folder".to_string()), label(5), "no name: the folder's");
        assert_eq!(Some("Steam: ".to_string()), label(6), "neither: the prefix alone, as in the C# app");
        assert_eq!(None, label(4), "no installed app has this id");
        assert_eq!(None, label(-730), "nor a number that is no id");
        assert_eq!("", text_of(&dir.join("error.log")), "a library on a drive that is gone is no error");

        // A manifest that can't be read skips only itself; a Steam folder that isn't there has no apps.
        std::fs::remove_file(steam.join("steamapps").join("appmanifest_730.acf")).unwrap();
        std::fs::write(steam.join("steamapps").join("appmanifest_730.acf"), b"\"name\"\t\"Caf\xff\"").unwrap();
        assert_eq!(
            Some("Steam: Caf\u{fffd}".to_string()),
            label(730),
            "bytes that aren't text are read all the same"
        );
        assert_eq!(None, label_in(&dir.join("no Steam here"), 730, &guard));
        std::fs::remove_file(steam.join("steamapps").join("libraryfolders.vdf")).unwrap();
        assert_eq!(None, label(3008130), "no list: only Steam's own folder");
    }

    #[test]
    fn only_an_app_that_starts_running_is_reported() {
        let ids = |ids: &[i32]| ids.iter().copied().collect::<HashSet<i32>>();
        assert_eq!(vec![730], started(&ids(&[]), &ids(&[730])), "Play was pressed");
        assert!(started(&ids(&[730]), &ids(&[730])).is_empty(), "still running: said once");
        assert!(started(&ids(&[730]), &ids(&[])).is_empty(), "closed: nothing to say");
        assert_eq!(
            vec![5, 3008130],
            started(&ids(&[730]), &ids(&[3008130, 730, 5])),
            "each new one, lowest first"
        );
    }

    // The registry here is the checks' own (data.rs): on Windows the same code reads the real one.
    #[cfg(not(windows))]
    #[test]
    fn the_running_apps_are_the_ones_steam_marks_with_1() {
        let data = crate::data::locate(Some("a test run".into()));
        let apps = apps_key(&data);
        assert_eq!(
            r"Software\HDR Switch Test\Steam\Apps", apps,
            "a test run never reads the real Steam's key"
        );
        assert_eq!(None, running_apps(&data), "Steam isn't installed: no key");

        registry::write_int(&format!(r"{apps}\730"), "Running", 0);
        assert_eq!(Some(HashSet::new()), running_apps(&data), "installed, nothing running");
        registry::write_int(&format!(r"{apps}\730"), "Running", 1);
        registry::write_int(&format!(r"{apps}\3008130"), "Running", 1);
        registry::write_int(&format!(r"{apps}\5"), "Running", 2);
        registry::write_int(&format!(r"{apps}\6"), "Installed", 1);
        registry::write_int(&format!(r"{apps}\ 7 "), "Running", 1);
        registry::write_int(&format!(r"{apps}\seven"), "Running", 1);
        registry::write_int(&format!(r"{apps}\730\Depots"), "Running", 1);
        registry::write_text(&format!(r"{apps}\8"), "Running", "1");
        assert_eq!(
            Some([730, 3008130, 7].into_iter().collect()),
            running_apps(&data),
            "a key that is a number, with Running = 1 as a number"
        );
        registry::write_int(&format!(r"{apps}\730"), "Running", 0);
        assert_eq!(Some([3008130, 7].into_iter().collect()), running_apps(&data), "closed in Steam");
        registry::delete(data.steam_key);
        assert_eq!(None, running_apps(&data), "uninstalled");
    }
}
