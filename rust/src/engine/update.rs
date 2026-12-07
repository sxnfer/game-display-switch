//! Updates, as the C# app runs them (`CheckForUpdate`, `InstallUpdate`, `FinishUpdate`): a look a minute after the
//! start and then once a day, a download and check on a thread of its own when the flyout's button is clicked, each
//! step shown for at least 700 ms, and the swap only once no game needs the displays (`update_must_wait`). The
//! steps themselves are updater.rs's.

use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{Engine, FAILED_BACK, RESTART, UPDATE_CHECK};
use crate::contract::{Update, UpdateStep};
use crate::tray;
use crate::updater::{self, Net, Release, FAILED_MS, STEP_MS};

/// The first look for an update, after the start; then once a day.
pub const FIRST_CHECK_MS: u32 = 60_000;
pub const DAILY_MS: u32 = 24 * 60 * 60 * 1000;

/// The update's state (`TrayApp.update`, `updating`, `updateStep` …).
#[derive(Default)]
pub struct Updates {
    /// Where updates come from: found at the first look (updater::net_for), or a check's stand-ins.
    pub net: Option<Net>,
    /// A newer release, once found.
    pub found: Option<Release>,
    /// The look for one, and the download with its check, while they run on their threads.
    checking: Option<JoinHandle<Option<Release>>>,
    downloading: Option<JoinHandle<Result<Vec<u8>, String>>>,
    updating: bool,
    /// While updating: the step under way, shown on the update button.
    step: Option<UpdateStep>,
    /// Why the last update didn't install, once "Update failed" has had its moment (and until then).
    error: Option<String>,
    failed: Option<String>,
    /// Downloaded and checked, waiting to be swapped in once no game needs the displays.
    exe: Option<Vec<u8>>,
    /// "Restarting" is showing; the swap follows.
    restarting: bool,
    /// Swapped in but not started: it runs from the next start, so the app stops looking.
    installed: bool,
}

impl Engine {
    /// The update must wait while a followed game runs, while the countdown back runs, and while Steam is starting a
    /// game: the copy that exits puts back what it switched.
    pub(super) fn update_must_wait(&self) -> bool {
        updater::update_must_wait(self.running.len(), self.grace.is_some(), self.steam_starting())
    }

    /// The timer: a look now, and the next one in a day (`Updater.Enabled` decides whether the timer runs at all).
    pub(super) fn update_timer(&mut self) {
        tray::set_timer(UPDATE_CHECK, DAILY_MS);
        self.check_for_update();
    }

    /// Looks for a newer release on a thread of its own; an error (offline, rate-limited) is tried again tomorrow.
    pub(super) fn check_for_update(&mut self) {
        let u = &self.updates;
        if u.found.is_some() || u.updating || u.installed || u.checking.is_some() {
            return;
        }
        let Some(net) = self.net() else { return };
        let app = self.app;
        let thread = std::thread::Builder::new().name("Update check".to_string()).spawn(move || {
            let found = crate::carry_on(|| net.latest(&app.guard)).and_then(Result::ok).flatten();
            tray::post(tray::UPDATE_CHECKED, 0);
            found
        });
        match thread {
            Ok(thread) => self.updates.checking = Some(thread),
            Err(e) => self.app.guard.error("Couldn't start the update check", &e.to_string()),
        }
    }

    fn net(&mut self) -> Option<Net> {
        if self.updates.net.is_none() {
            self.updates.net = updater::net_for(&self.app.data);
        }
        self.updates.net.clone()
    }

    /// The check's thread is done (`OnUpdateFound` when it found one).
    pub(super) fn update_checked(&mut self) {
        let Some(thread) = self.updates.checking.take() else { return };
        let Some(r) = thread.join().ok().flatten() else { return };
        let version = r.version;
        self.updates.found = Some(r);
        self.sync_due = true;
        tray::notify(&format!("Version {version} is available. Click the tray icon to update."));
    }

    /// The flyout's Update button: downloaded and checked on a thread of its own, the button rolling through the
    /// steps, each up for a moment (the download is small, and a label that flashes past says nothing).
    pub(super) fn install_update(&mut self) {
        let (Some(r), false) = (self.updates.found.clone(), self.updates.updating) else {
            return;
        };
        let Some(net) = self.net() else { return };
        let u = &mut self.updates;
        (u.updating, u.error, u.step) = (true, None, Some(UpdateStep::Downloading));
        self.sync_due = true;
        let thread = std::thread::Builder::new().name("Update".to_string()).spawn(move || {
            let shown = std::cell::Cell::new(Instant::now());
            // Waits out the step that is showing; Verifying is then shown.
            let step = |verifying: bool| {
                let wait = Duration::from_millis(STEP_MS).saturating_sub(shown.get().elapsed());
                std::thread::sleep(wait);
                shown.set(Instant::now());
                if verifying {
                    tray::post(tray::UPDATE_VERIFYING, 0);
                }
            };
            let exe = crate::carry_on(|| net.download(&r, &|_| step(true)));
            step(false); // "Verifying", or the step that failed, stays up for its moment too
            tray::post(tray::UPDATE_DOWNLOADED, 0);
            exe.unwrap_or_else(|| Err("an unexpected error (error.log says more).".to_string()))
        });
        match thread {
            Ok(thread) => self.updates.downloading = Some(thread),
            Err(e) => self.update_failed_with(&e.to_string()),
        }
    }

    pub(super) fn update_verifying(&mut self) {
        if self.updates.downloading.is_some() {
            self.updates.step = Some(UpdateStep::Verifying);
            self.sync_due = true;
        }
    }

    /// The download's thread is done: the checked exe waits for its moment, or the update failed.
    pub(super) fn update_downloaded(&mut self) {
        let Some(thread) = self.updates.downloading.take() else { return };
        match thread.join() {
            Ok(Ok(exe)) => {
                self.updates.exe = Some(exe);
                self.finish_update();
            }
            Ok(Err(error)) => self.update_failed_with(&error),
            Err(_) => self.update_failed_with("an unexpected error (error.log says more)."),
        }
    }

    /// Swaps in the checked update once nothing holds it back: from the scan's once-a-second chores while
    /// something does.
    pub(super) fn finish_update(&mut self) {
        if self.updates.exe.is_none() || self.updates.restarting {
            return;
        }
        if self.update_must_wait() {
            if self.updates.step != Some(UpdateStep::AfterTheGame) {
                self.updates.step = Some(UpdateStep::AfterTheGame);
                self.sync_due = true;
            }
            return;
        }
        self.updates.restarting = true;
        self.updates.step = Some(UpdateStep::Restarting);
        self.sync_due = true;
        tray::set_timer(RESTART, STEP_MS as u32); // "Restarting" stays up for its moment
    }

    /// "Restarting" has had its moment: the swap, and the new version starts and waits for this copy to exit.
    pub(super) fn restart(&mut self) {
        tray::kill_timer(RESTART);
        self.updates.restarting = false;
        if self.update_must_wait() {
            self.finish_update(); // a game may have started in that moment
            return;
        }
        let (Some(exe), Some(net)) = (self.updates.exe.take(), self.updates.net.clone()) else {
            return;
        };
        match updater::install(&net.exe, &exe, &self.app.guard) {
            Err(error) => self.update_failed_with(&error),
            // The new version waits for this copy to exit; exit itself runs once this piece of work is done.
            Ok(true) => tray::close(),
            // In place, but it didn't start: this copy carries on, and the new one runs from the next start.
            Ok(false) => {
                let u = &mut self.updates;
                (u.installed, u.updating, u.step) = (true, false, None);
                let version = u.found.take().map(|r| r.version.to_string()).unwrap_or_default();
                self.sync_due = true;
                tray::notify(&format!("Updated to {version} – restart Display Switch to finish."));
            }
        }
    }

    /// The button says so for a moment before it opens up again with the reason underneath.
    fn update_failed_with(&mut self, error: &str) {
        self.updates.step = Some(UpdateStep::Failed);
        self.updates.failed = Some(error.to_string());
        self.sync_due = true;
        tray::notify(&format!("Update failed: {error}"));
        tray::set_timer(FAILED_BACK, FAILED_MS as u32);
    }

    pub(super) fn update_failed_shown(&mut self) {
        tray::kill_timer(FAILED_BACK);
        let u = &mut self.updates;
        (u.updating, u.step, u.error) = (false, None, u.failed.take());
        self.sync_due = true;
    }

    /// What the flyout shows of it: the release, the button's step, the line beside it.
    pub(super) fn update_shown(&self) -> Option<Update> {
        let u = &self.updates;
        let step = match u.step {
            Some(step) if u.updating => step,
            _ if u.updating => UpdateStep::Downloading,
            _ => UpdateStep::Ready,
        };
        u.found.as_ref().map(|r| Update {
            version: r.version.to_string(),
            step,
            note: updater::note(u.error.as_deref(), step),
        })
    }
}
