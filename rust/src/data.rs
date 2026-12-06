//! Where the app keeps its files and settings: %AppData%\HdrSwitch and two names in the registry. With
//! HDRSWITCH_DATA set (a test run) the files go to that folder instead and the registry names are test ones, so
//! nothing a test does can reach the user's own lists, logs or settings.

use std::ffi::OsString;
use std::path::PathBuf;

/// The key under HKEY_CURRENT_USER that holds the startup entries.
#[allow(dead_code)] // until Start with Windows is ported
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub struct Data {
    /// The folder with games.txt, the logs and the rest.
    pub dir: PathBuf,
    /// HDRSWITCH_DATA is set: a test run.
    pub test: bool,
    // The app was called HDR Switch until 1.6.0. These names stay as they were so an update keeps the startup
    // entry and the settings of the copy it replaces.
    /// The key under HKEY_CURRENT_USER with the app's settings.
    #[allow(dead_code)] // until the settings are ported
    pub settings_key: &'static str,
    /// The app's value under RUN_KEY.
    #[allow(dead_code)] // until Start with Windows is ported
    pub run_value: &'static str,
}

/// `test_dir` is the value of HDRSWITCH_DATA, if there is one.
pub fn locate(test_dir: Option<OsString>) -> Data {
    match test_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => Data {
            dir: dir.into(),
            test: true,
            settings_key: r"Software\HDR Switch Test",
            run_value: "HDR Switch Test",
        },
        None => Data {
            dir: app_data().join("HdrSwitch"),
            test: false,
            settings_key: r"Software\HDR Switch",
            run_value: "HDR Switch",
        },
    }
}

/// %AppData%, asked of Windows as .NET's Environment.GetFolderPath does (the environment variable can be missing).
#[cfg(windows)]
fn app_data() -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::UI::Shell::{SHGetFolderPathW, CSIDL_APPDATA};
    let mut path = [0u16; 260];
    // SAFETY: the buffer is the MAX_PATH characters the function is documented to need, and outlives the call.
    let found = unsafe { SHGetFolderPathW(None, CSIDL_APPDATA as i32, None, 0, &mut path) };
    let len = if found.is_ok() {
        path.iter().position(|&c| c == 0).unwrap_or(0)
    } else {
        0
    };
    OsString::from_wide(&path[..len]).into()
}

/// There is no %AppData% elsewhere, and the app doesn't run there: the checks only need a path.
#[cfg(not(windows))]
fn app_data() -> PathBuf {
    PathBuf::new()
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
        }
        assert_eq!(r"Software\Microsoft\Windows\CurrentVersion\Run", RUN_KEY);
    }
}
