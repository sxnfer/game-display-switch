//! SDR brightness per game, carried out (brightness.rs has the rules): while a game with its own level runs with HDR
//! on, the HDR display gets that level; afterwards the level from before comes back, only if it is still the one this
//! app set, also after the app was killed (brightness.state). Moving the slider yourself while the game runs wins: the
//! level is then left as you set it, during the game and after. The C#'s HdrSwitch.cs, "SDR brightness per game".
//! Nothing here writes to display.log, as in the C# app: brightness.state and the display's level show what was done.

use std::path::PathBuf;
use std::sync::PoisonError;

use super::Engine;
use crate::brightness::{self, level_of, user_moved};
use crate::hdr::{self, Display};
use crate::{games, App};

fn state_file(app: &App) -> PathBuf {
    app.data.dir.join("brightness.state")
}

/// The level from before goes back on the display named, if it still has the level this app set.
fn restore_level(app: &App, display: &str, back: i32, set: i32) {
    let data = &app.data;
    // A level from before a reboot finds its display by its id.
    let found = hdr::all(data).into_iter().map(|d| hdr::identified(data, d)).find(|d| d.is(display));
    if let Some(d) = found.filter(|d| hdr::sdr_white(data, d) == set) {
        hdr::set_sdr_white(data, &d, back);
    }
}

/// The level this app set goes back without the engine: the process is ending on an error, or the engine is in the
/// middle of something. From any thread.
pub fn put_back(app: &App) {
    let held = app.bright.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some((display, back, set)) = held {
        restore_level(app, &display, back, set);
        app.guard.delete(&state_file(app));
    }
}

impl Engine {
    /// The level a running game asks for, as a slider position, and that game.
    fn wanted_brightness(&self) -> Option<(&str, i32)> {
        if self.paused {
            return None;
        }
        self.running
            .iter()
            .find_map(|r| Some((r.name.as_str(), *self.brightness.get(&r.name)?)))
    }

    /// Gives the HDR display the level a running game wants, or puts the old one back once none does. Every change of
    /// state comes through here (update_tray).
    pub(super) fn sync_brightness(&mut self) {
        let data = &self.app.data;
        let want = self.wanted_brightness().map(|(game, level)| (game.to_string(), level));
        if want.is_none() {
            self.bright_left = None; // the user's own level counted for the game it was set during
        }
        let display = want.as_ref().and_then(|(game, _)| self.hdr_display_for(Some(game)));
        let (Some(d), Some((_, want))) = (display.filter(|d| d.on), want) else {
            self.restore_brightness();
            return;
        };
        let d = hdr::identified(data, d);
        if self.bright_left.as_deref().is_some_and(|left| d.is(left)) {
            return; // the user's level, not ours: left as it is
        }
        if self.bright_back >= 0 && !self.bright_key.as_deref().is_some_and(|key| d.is(key)) {
            self.restore_brightness(); // another display now
        }
        let (now, level) = (hdr::sdr_white(data, &d), level_of(want));
        if now < 0 {
            return; // not readable: left alone
        }
        if user_moved(now, level, self.bright_back, self.bright_set) {
            // Not ours any more: no longer set, and not put back when the game closes.
            self.bright_left = Some(d.id());
            self.forget_brightness();
            return;
        }
        if self.bright_back < 0 {
            (self.bright_back, self.bright_key) = (now, Some(d.id()));
        }
        if now != level && !hdr::set_sdr_white(data, &d, level) {
            self.bright_back = -1;
            return;
        }
        if self.bright_set != level {
            self.bright_set = level;
            self.write_bright_state();
        }
    }

    /// The level from before, if the display still has the one this app set.
    pub(super) fn restore_brightness(&mut self) {
        if self.bright_back < 0 {
            return;
        }
        restore_level(
            self.app,
            self.bright_key.as_deref().unwrap_or(""),
            self.bright_back,
            self.bright_set,
        );
        self.forget_brightness();
    }

    /// HDR goes off on this display: the level this app set on it goes back first.
    pub(super) fn restore_brightness_on(&mut self, display: &Display) {
        let d = hdr::identified(&self.app.data, display.clone());
        if self.bright_key.as_deref().is_some_and(|key| d.is(key)) {
            self.restore_brightness();
        }
    }

    fn forget_brightness(&mut self) {
        (self.bright_back, self.bright_set, self.bright_key) = (-1, -1, None);
        *self.app.bright.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.app.guard.delete(&state_file(self.app));
    }

    /// Kept where a later run finds it (brightness.state) and where another thread of this run does (App::bright).
    fn write_bright_state(&mut self) {
        let key = self.bright_key.clone().unwrap_or_default();
        let text = brightness::format_state(&key, self.bright_back, self.bright_set);
        *self.app.bright.lock().unwrap_or_else(PoisonError::into_inner) = Some((key, self.bright_back, self.bright_set));
        self.app.guard.save_text(&state_file(self.app), &text);
    }

    /// A previous run ended while a game had its level: taken over, and put back at once; a game that still runs gets
    /// its level again with the first sync. A file that isn't one is deleted.
    pub(super) fn recover_brightness(&mut self) {
        let file = state_file(self.app);
        let Ok(bytes) = std::fs::read(&file) else { return };
        // Why: .NET's File.ReadAllText turns bytes that aren't UTF-8 into U+FFFD and drops a byte order mark.
        let text = String::from_utf8_lossy(&bytes);
        match brightness::parse_state(text.trim_start_matches('\u{feff}')) {
            Some((display, back, set)) => {
                (self.bright_key, self.bright_back, self.bright_set) = (Some(display), back, set);
                self.restore_brightness();
            }
            None => {
                self.app.guard.delete(&file);
            }
        }
    }

    /// brightness.txt, written first if it isn't there. A file that can't be read just now leaves the levels as they were.
    pub(super) fn load_brightness(&mut self) {
        let file = self.app.data.dir.join("brightness.txt");
        if !file.exists() {
            self.save_brightness();
        }
        if let Some(lines) = games::read_list(&file, &self.app.guard) {
            self.brightness = brightness::parse(&lines);
        }
    }

    fn save_brightness(&mut self) {
        let file = self.app.data.dir.join("brightness.txt");
        // A file that exists but can't be read isn't saved, rather than saved without the lines it has.
        let old = match crate::guard::read_lines(&file) {
            Ok(lines) => Some(lines),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                let place = format!("Not saved, couldn't read {} first", file.display());
                self.app.guard.error(&place, &e.to_string());
                return;
            }
        };
        let label_of = |name: &str| self.label_of(name).to_string();
        let lines = brightness::file_lines(old.as_deref(), &self.brightness, &label_of);
        self.app.guard.save_lines(&file, &lines);
    }

    /// From the flyout: this game's level (None: Windows' own). Saved, and applied at once if the game runs with HDR on.
    pub(super) fn set_brightness(&mut self, name: &str, percent: Option<i32>) {
        match percent.filter(|p| *p >= 0) {
            None => self.brightness.remove(name),
            Some(p) => self.brightness.insert(name.to_string(), p.min(100)),
        };
        self.save_brightness();
        self.update_tray();
    }

    /// Windows' own SDR content brightness, 0…100, as the flyout shows it: while a game's level is in effect, the one
    /// from before; otherwise the main HDR display's. None: unknown.
    pub(super) fn windows_sdr_level(&self) -> Option<i32> {
        if self.bright_back >= 0 {
            return Some(brightness::percent_of(self.bright_back));
        }
        let data = &self.app.data;
        let all = hdr::all(data);
        let raw = hdr::primary(&all, &hdr::primary_gdi(data)).map_or(-1, |d| hdr::sdr_white(data, d));
        (raw >= 0).then(|| brightness::percent_of(raw))
    }
}
