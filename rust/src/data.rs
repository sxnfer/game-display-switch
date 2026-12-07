//! Where the app keeps its files and settings: %AppData%\HdrSwitch and two names in the registry. With
//! HDRSWITCH_DATA set (a test run) the files go to that folder instead and the registry names are test ones, so
//! nothing a test does can reach the user's own lists, logs or settings. Steam's key is then read from under the
//! test settings as well, so a test can play Steam's part without Steam.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;

/// The key under HKEY_CURRENT_USER that holds the startup entries.
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub struct Data {
    /// The folder with games.txt, the logs and the rest.
    pub dir: PathBuf,
    /// HDRSWITCH_DATA is set: a test run.
    pub test: bool,
    // The app was called HDR Switch until 1.6.0. These names stay as they were so an update keeps the startup
    // entry and the settings of the copy it replaces.
    /// The key under HKEY_CURRENT_USER with the app's settings.
    pub settings_key: &'static str,
    /// The app's value under RUN_KEY.
    pub run_value: &'static str,
    /// Steam's key under HKEY_CURRENT_USER: its SteamPath value, and under Apps\[id] each game's Running value.
    pub steam_key: &'static str,
}

/// `test_dir` is the value of HDRSWITCH_DATA, if there is one.
pub fn locate(test_dir: Option<OsString>) -> Data {
    match test_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => Data {
            dir: dir.into(),
            test: true,
            settings_key: r"Software\HDR Switch Test",
            run_value: "HDR Switch Test",
            steam_key: r"Software\HDR Switch Test\Steam",
        },
        None => Data {
            dir: app_data().join("HdrSwitch"),
            test: false,
            settings_key: r"Software\HDR Switch",
            run_value: "HDR Switch",
            steam_key: r"Software\Valve\Steam",
        },
    }
}

/// One of Windows' own folders (a CSIDL_ number), asked of Windows as .NET's Environment.GetFolderPath does (the
/// environment variable can be missing). Empty if Windows has none.
#[cfg(windows)]
fn special_folder(csidl: u32) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::UI::Shell::SHGetFolderPathW;
    let mut path = [0u16; 260];
    // SAFETY: the buffer is the MAX_PATH characters the function is documented to need, and outlives the call.
    let found = unsafe { SHGetFolderPathW(None, csidl as i32, None, 0, &mut path) };
    let len = if found.is_ok() {
        path.iter().position(|&c| c == 0).unwrap_or(0)
    } else {
        0
    };
    OsString::from_wide(&path[..len]).into()
}

/// %AppData%.
#[cfg(windows)]
fn app_data() -> PathBuf {
    special_folder(windows::Win32::UI::Shell::CSIDL_APPDATA)
}

/// %ProgramData%, where Epic keeps its list of installed games. Only read: a test run reads the real one.
#[cfg(windows)]
pub fn program_data() -> Option<PathBuf> {
    Some(special_folder(windows::Win32::UI::Shell::CSIDL_COMMON_APPDATA)).filter(|dir| !dir.as_os_str().is_empty())
}

/// There is no %AppData% elsewhere, and the app doesn't run there: the checks only need a path.
#[cfg(not(windows))]
fn app_data() -> PathBuf {
    PathBuf::new()
}

/// Nor a %ProgramData%: the checks give the game scan folders of their own.
#[cfg(not(windows))]
pub fn program_data() -> Option<PathBuf> {
    None
}

// ---- settings ----
//
// The app's few settings are values under `settings_key`, as the C# app keeps them: whole numbers (SdrDelay), and
// under its Screens subkey the screen each game was on last time.

impl Data {
    /// A whole-number setting; None while it was never set (or is no number).
    pub fn read_int(&self, name: &str) -> Option<i32> {
        registry::read_int(self.settings_key, name)
    }

    /// False if Windows wouldn't store it.
    pub fn write_int(&self, name: &str, value: i32) -> bool {
        registry::write_int(self.settings_key, name, value)
    }

    /// game → the screen (\\.\DISPLAY2) it was on last time.
    pub fn read_screens(&self) -> HashMap<String, String> {
        let screens = registry::read_texts(&format!(r"{}\Screens", self.settings_key));
        screens.into_iter().filter(|(_, screen)| !screen.is_empty()).collect()
    }

    pub fn write_screen(&self, game: &str, screen: &str) {
        // A failure costs only a remembered screen.
        let _ = registry::write_text(&format!(r"{}\Screens", self.settings_key), game, screen);
    }

    /// Start with Windows is on: the Run key has the app's value (`IsStartup`).
    // Why: the C# app takes any value of that name; one that isn't text is read here as none, which no copy of the
    // app ever writes.
    pub fn starts_with_windows(&self) -> bool {
        registry::read_text(Hive::User, RUN_KEY, self.run_value).is_some()
    }

    /// Start with Windows on (the exe's path in quotes, as the C# app writes it) or off. Err: Windows refused (a
    /// policy, security software), and the Run key is as it was.
    pub fn set_start_with_windows(&self, on: bool, exe: &std::path::Path) -> Result<(), String> {
        let done = if on {
            registry::write_text(RUN_KEY, self.run_value, &format!("\"{}\"", exe.display()))
        } else {
            registry::delete_value(RUN_KEY, self.run_value)
        };
        done.then_some(())
            .ok_or_else(|| format!(r"HKEY_CURRENT_USER\{RUN_KEY} can't be changed"))
    }
}

/// Where a key is. The app's own settings are all the user's; the game scan also reads the machine's lists of
/// installed games, in both of 64-bit Windows' views of them, as the C# app does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hive {
    User,
    Machine,
    /// HKEY_LOCAL_MACHINE as a 32-bit program sees it.
    Machine32,
}

/// Keys and values under HKEY_CURRENT_USER (and, to read, HKEY_LOCAL_MACHINE), by the key's path.
#[cfg(windows)]
pub mod registry {
    use super::Hive;
    use windows::core::{HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_DWORD, REG_EXPAND_SZ,
        REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE,
    };

    /// An open key, closed when it goes.
    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: the handle came from RegOpenKeyExW or RegCreateKeyExW and is closed once, here.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }

    fn open(path: &str) -> Option<Key> {
        open_in(Hive::User, path)
    }

    fn open_in(hive: Hive, path: &str) -> Option<Key> {
        let (root, view) = match hive {
            Hive::User => (HKEY_CURRENT_USER, REG_SAM_FLAGS(0)),
            Hive::Machine => (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
            Hive::Machine32 => (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        };
        let mut key = HKEY::default();
        // SAFETY: the path is a NUL-ended string that lives for the call; `key` is filled in on success.
        let opened = unsafe { RegOpenKeyExW(root, &HSTRING::from(path), None, KEY_READ | view, &mut key) };
        (opened == ERROR_SUCCESS).then_some(Key(key))
    }

    fn create(path: &str) -> Option<Key> {
        let mut key = HKEY::default();
        // SAFETY: as in `open`; no class, no security attributes, and the disposition isn't asked for.
        let made = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(path),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
        };
        (made == ERROR_SUCCESS).then_some(Key(key))
    }

    // Why: the C# app takes a value only if it `is int`, which .NET gives for a REG_DWORD and nothing else.
    pub fn read_int(path: &str, name: &str) -> Option<i32> {
        let key = open(path)?;
        let (mut kind, mut value, mut size) = (REG_VALUE_TYPE(0), [0u8; 4], 4u32);
        // SAFETY: `value` is the four bytes `size` says it is; all three out-pointers outlive the call.
        let read = unsafe {
            RegQueryValueExW(
                key.0,
                &HSTRING::from(name),
                None,
                Some(&mut kind),
                Some(value.as_mut_ptr()),
                Some(&mut size),
            )
        };
        (read == ERROR_SUCCESS && kind == REG_DWORD && size == 4).then(|| i32::from_le_bytes(value))
    }

    pub fn write_int(path: &str, name: &str, value: i32) -> bool {
        let Some(key) = create(path) else { return false };
        // SAFETY: the name and the four bytes live for the call.
        unsafe { RegSetValueExW(key.0, &HSTRING::from(name), None, REG_DWORD, Some(&value.to_le_bytes())) == ERROR_SUCCESS }
    }

    /// A text value; None if it isn't there, isn't text, or is longer than any path the app reads this way.
    // Why: the C# app takes it `as string`, which .NET gives for REG_SZ and REG_EXPAND_SZ. (.NET also fills in the
    // %NAMES% of the second kind; the launchers write their paths as plain REG_SZ, so that is left out.)
    pub fn read_text(hive: Hive, path: &str, name: &str) -> Option<String> {
        let key = open_in(hive, path)?;
        let (mut kind, mut data, mut size) = (REG_VALUE_TYPE(0), [0u16; 1024], 2048u32);
        // SAFETY: `data` is the `size` bytes it is said to be; all three out-pointers outlive the call.
        let read = unsafe {
            RegQueryValueExW(
                key.0,
                &HSTRING::from(name),
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if read != ERROR_SUCCESS || (kind != REG_SZ && kind != REG_EXPAND_SZ) {
            return None;
        }
        let text = &data[..(size as usize / 2).min(data.len())];
        let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        Some(String::from_utf16_lossy(&text[..end]))
    }

    /// The names of the keys right under a key. None: the key isn't there, or can't be read.
    pub fn subkeys(hive: Hive, path: &str) -> Option<Vec<String>> {
        let key = open_in(hive, path)?;
        let mut names = Vec::new();
        for index in 0.. {
            let mut name = [0u16; 256]; // a key's name is at most 255 characters
            let mut len = name.len() as u32;
            // SAFETY: the buffer is as long as `len` says, and both outlive the call.
            let read = unsafe { RegEnumKeyExW(key.0, index, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) };
            if read != ERROR_SUCCESS {
                break; // no more keys
            }
            names.push(String::from_utf16_lossy(&name[..(len as usize).min(name.len())]));
        }
        Some(names)
    }

    /// Every text value of a key. One too long to be a game's exe or a screen's name is passed over.
    pub fn read_texts(path: &str) -> Vec<(String, String)> {
        let mut texts = Vec::new();
        let Some(key) = open(path) else { return texts };
        for index in 0.. {
            let (mut name, mut data) = ([0u16; 260], [0u16; 64]);
            let (mut name_len, mut kind, mut size) = (name.len() as u32, 0u32, size_of_val(&data) as u32);
            // SAFETY: each buffer is as long as the length passed with it, and all of them outlive the call.
            let read = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut name_len,
                    None,
                    Some(&mut kind),
                    Some(data.as_mut_ptr().cast()),
                    Some(&mut size),
                )
            };
            if read == ERROR_MORE_DATA {
                continue;
            }
            if read != ERROR_SUCCESS {
                break; // no more values
            }
            if kind == REG_SZ.0 {
                let text = &data[..(size as usize / 2).min(data.len())];
                let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
                texts.push((
                    String::from_utf16_lossy(&name[..(name_len as usize).min(name.len())]),
                    String::from_utf16_lossy(&text[..end]),
                ));
            }
        }
        texts
    }

    /// False if Windows wouldn't store it.
    pub fn write_text(path: &str, name: &str, text: &str) -> bool {
        let Some(key) = create(path) else { return false };
        let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        // SAFETY: the name and the bytes (UTF-16 with its closing NUL) live for the call.
        unsafe { RegSetValueExW(key.0, &HSTRING::from(name), None, REG_SZ, Some(&bytes)) == ERROR_SUCCESS }
    }

    /// The value is gone: removed now, or it was never there. False if Windows wouldn't remove it.
    // Why: as .NET's CreateSubKey and DeleteValue(name, false): the key is made if it is missing, and a value that
    // isn't there is no error.
    pub fn delete_value(path: &str, name: &str) -> bool {
        let Some(key) = create(path) else { return false };
        // SAFETY: the name lives for the call; the key is open for setting values.
        let deleted = unsafe { RegDeleteValueW(key.0, &HSTRING::from(name)) };
        deleted == ERROR_SUCCESS || deleted == ERROR_FILE_NOT_FOUND
    }
}

/// There is no registry elsewhere: the checks get one of their own, per thread, so they can run side by side. The
/// machine's keys are in it under `HKLM\…` and `HKLM32\…`.
#[cfg(not(windows))]
pub mod registry {
    use super::Hive;
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn at(hive: Hive, path: &str) -> String {
        match hive {
            Hive::User => path.to_string(),
            Hive::Machine => format!(r"HKLM\{path}"),
            Hive::Machine32 => format!(r"HKLM32\{path}"),
        }
    }

    type Values<T> = RefCell<HashMap<(String, String), T>>;
    thread_local! {
        static INTS: Values<i32> = RefCell::default();
        static TEXTS: Values<String> = RefCell::default();
    }

    pub fn read_int(path: &str, name: &str) -> Option<i32> {
        INTS.with_borrow(|ints| ints.get(&(path.to_string(), name.to_string())).copied())
    }

    pub fn write_int(path: &str, name: &str, value: i32) -> bool {
        INTS.with_borrow_mut(|ints| ints.insert((path.to_string(), name.to_string()), value));
        true
    }

    pub fn read_text(hive: Hive, path: &str, name: &str) -> Option<String> {
        TEXTS.with_borrow(|texts| texts.get(&(at(hive, path), name.to_string())).cloned())
    }

    /// A key is there once a value was written into it or below it.
    pub fn subkeys(hive: Hive, path: &str) -> Option<Vec<String>> {
        let path = at(hive, path);
        let below = format!(r"{path}\");
        let mut keys: Vec<String> = INTS.with_borrow(|ints| ints.keys().map(|(key, _)| key.clone()).collect());
        keys.extend(TEXTS.with_borrow(|texts| texts.keys().map(|(key, _)| key.clone()).collect::<Vec<_>>()));
        if !keys.iter().any(|key| *key == path || key.starts_with(&below)) {
            return None;
        }
        let rest = keys.iter().filter_map(|key| key.strip_prefix(&below));
        let mut names: Vec<String> = rest.map(|rest| rest.split('\\').next().unwrap_or_default().to_string()).collect();
        names.sort();
        names.dedup();
        Some(names)
    }

    /// The key and everything below it goes, as when a program is uninstalled.
    #[cfg(test)]
    pub fn delete(path: &str) {
        let below = format!(r"{path}\");
        INTS.with_borrow_mut(|ints| ints.retain(|(key, _), _| key != path && !key.starts_with(&below)));
        TEXTS.with_borrow_mut(|texts| texts.retain(|(key, _), _| key != path && !key.starts_with(&below)));
    }

    pub fn read_texts(path: &str) -> Vec<(String, String)> {
        TEXTS.with_borrow(|texts| {
            let of_key = texts.iter().filter(|((key, _), _)| key == path);
            of_key.map(|((_, name), text)| (name.clone(), text.clone())).collect()
        })
    }

    pub fn write_text(path: &str, name: &str, text: &str) -> bool {
        TEXTS.with_borrow_mut(|texts| texts.insert((path.to_string(), name.to_string()), text.to_string()));
        true
    }

    pub fn delete_value(path: &str, name: &str) -> bool {
        TEXTS.with_borrow_mut(|texts| texts.remove(&(path.to_string(), name.to_string())));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_run_has_its_own_folder_and_registry_names() {
        let test = locate(Some("some folder".into()));
        assert_eq!(PathBuf::from("some folder"), test.dir, "the folder HDRSWITCH_DATA names");
        assert!(test.test, "known as a test run");
        assert_eq!(
            (r"Software\HDR Switch Test", "HDR Switch Test"),
            (test.settings_key, test.run_value),
            "and never the real settings"
        );
        assert_eq!(
            r"Software\HDR Switch Test\Steam", test.steam_key,
            "nor the real Steam: a test plays its part"
        );

        for unset in [None, Some(OsString::new())] {
            let real = locate(unset);
            assert!(
                real.dir.ends_with("HdrSwitch") && !real.test,
                "without it (or with it empty): the user's own folder"
            );
            assert_eq!(
                (r"Software\HDR Switch", "HDR Switch"),
                (real.settings_key, real.run_value),
                "and the names the C# app uses"
            );
            assert_eq!(r"Software\Valve\Steam", real.steam_key, "and Steam's own key");
        }
        assert_eq!(r"Software\Microsoft\Windows\CurrentVersion\Run", RUN_KEY);
    }
}
