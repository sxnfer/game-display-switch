//! What the checks share: a folder of its own for each check, and a way to say what a line looks like.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A new empty folder under the system's temp folder, removed again when the check ends.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // Checks run side by side, and so can two test runs: the process id and a counter keep every folder apart.
        let name = format!("HdrSwitchTests-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder for the check");
        TempDir(dir)
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Whether the text starts like the pattern: a `d` in it stands for any digit, everything else for itself.
pub fn starts_like(text: &str, pattern: &str) -> bool {
    let mut chars = text.chars();
    pattern.chars().all(|p| match chars.next() {
        Some(c) if p == 'd' => c.is_ascii_digit(),
        Some(c) => c == p,
        None => false,
    })
}

pub const SECONDS: &str = "dddd-dd-dd dd:dd:dd";
pub const MILLIS: &str = "dddd-dd-dd dd:dd:dd.ddd";

pub fn text_of(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}
