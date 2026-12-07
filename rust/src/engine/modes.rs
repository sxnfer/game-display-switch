//! The competitive resolution, carried out: a game with a profile in resolutions.txt starts and the desktop goes to
//! its mode (resolution.rs decides which), the mode is kept while the game runs, follows the game's window to another
//! screen, and goes back after the wait once no such game runs. Only a mode this app set is put back, also after the
//! app was killed (resolution.state). The C#'s HdrSwitch.cs (its resolution part), Fallback.cs, ModeKeeper.cs and
//! Follow.cs, in that order.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::PoisonError;

use super::{Engine, MODE_CHECK, STRETCH_VERIFY, STRETCH_VERIFY_MS};
use crate::contract::{fits, near, Mode};
use crate::games;
use crate::hdr::{self, Display};
use crate::nvidia;
use crate::resolution::{
    self, centred, decide, format_mode_state, matches, ours_text, parse_mode_state, recent, recovered_back, restore_scaling, scaling_hint,
    stretch_failed_text, took, verdict_text, Held, How, Kind, ModeState, Move, Picture, Restore, Seen, Take, Verdict, BUDGET, MOVES,
};
use crate::switchlog::{cds_name, kv, nvidia_name, pairs, then};
use crate::{tray, App};

const NOTHING_OF_OURS: &str = "nothing to put back (no mode of ours)";

fn state_file(app: &App) -> PathBuf {
    app.data.dir.join("resolution.state")
}

/// How a check came about, as the log names it (.NET's enum ToString).
fn how(h: How) -> String {
    format!("{h:?}")
}

/// "current=2560x1440@240 saved=2560x1440@240" for a display.
fn modes_of(app: &App, gdi: &str) -> String {
    pairs(&[
        kv("current", resolution::current(&app.data, gdi)),
        kv("saved", resolution::saved(&app.data, gdi)),
    ])
}

/// The refresh rates at which the display offers this size: "60,144,240", or "none".
fn rates_text(app: &App, gdi: &str, w: i32, h: i32) -> String {
    let rates = resolution::rates(&app.data, gdi, w, h);
    if rates.is_empty() {
        "none".to_string()
    } else {
        resolution::join(&rates)
    }
}

/// A mode change can take HDR down with it: what this app owns goes back on. True if HDR was switched.
fn keep_hdr(app: &App, owned: &[Display]) -> bool {
    if owned.is_empty() {
        return false;
    }
    let all = hdr::all(&app.data);
    let mut switched = false;
    for o in owned {
        let Some(d) = all.iter().find(|d| d.key() == o.key() && !d.on) else {
            continue;
        };
        let ok = hdr::set(&app.data, d, true);
        let outcome = if ok {
            "on again (the mode change had taken HDR down)"
        } else {
            "failed (Windows refused)"
        };
        app.log.write("hdr-keep", &[kv("display", &d.gdi), then(outcome)]);
        switched |= ok;
    }
    switched
}

/// A mode of ours back to the saved one, if the desktop is still in it. True if it is still there afterwards
/// (Windows refused, and it isn't the saved mode): it stays ours.
fn revert_mode(app: &App, r: &Held, owned: &[Display], cds: &mut i32) -> bool {
    let data = &app.data;
    let current = resolution::current(data, &r.gdi);
    let ours = ours_text(Some(r));
    if Some(r.mode) != current {
        let outcome = "mode left alone (the desktop is no longer in our mode: changed elsewhere, not ours to put back)";
        app.log.write(
            "revert",
            &[
                kv("display", &r.gdi),
                kv("ours", &ours),
                kv("current", current),
                kv("saved", resolution::saved(data, &r.gdi)),
                then(outcome),
            ],
        );
        return false;
    }
    let saved = resolution::saved(data, &r.gdi);
    match r.back.filter(|&back| Some(r.mode) == saved && Some(back) != saved) {
        // Something saved our temporary mode (a Control Panel change mid-game): undone for good.
        Some(back) => {
            *cds = resolution::save(data, &r.gdi, back);
            let done = if *cds == 0 { "put back" } else { "FAILED to put back" };
            let outcome = format!(
                "{done} by saving {}x{}@{} (our temporary mode had been saved in display settings)",
                back.width, back.height, back.hz
            );
            app.log.write(
                "revert",
                &[
                    kv("display", &r.gdi),
                    kv("ours", &ours),
                    kv("current", current),
                    kv("saved", saved),
                    kv("back", back),
                    kv("cds", &cds_name(*cds)),
                    kv("now", resolution::current(data, &r.gdi)),
                    then(&outcome),
                ],
            );
        }
        None => {
            *cds = resolution::restore(data, &r.gdi);
            let outcome = if *cds == 0 {
                "put back to the saved mode"
            } else {
                "FAILED to put back the saved mode"
            };
            app.log.write(
                "revert",
                &[
                    kv("display", &r.gdi),
                    kv("ours", &ours),
                    kv("current", current),
                    kv("saved", saved),
                    kv("cds", &cds_name(*cds)),
                    kv("now", resolution::current(data, &r.gdi)),
                    then(outcome),
                ],
            );
        }
    }
    keep_hdr(app, owned);
    Some(r.mode) == resolution::current(data, &r.gdi) && !resolution::at_saved(data, &r.gdi)
}

/// The scaling setting back, only if it is still the No scaling this app set. True if it is kept for later: the
/// desktop isn't at its saved mode, the driver refused, or the setting can't be read now.
fn restore_scaling_at(app: &App, gdi: &str, back: i32) -> bool {
    let data = &app.data;
    let set = if back < 0 { -1 } else { nvidia::scaling(data, gdi) };
    let at_saved = back >= 0 && resolution::at_saved(data, gdi);
    let what = restore_scaling(set, back, at_saved);
    let log = |pieces: &[String]| app.log.write("scaling-restore", pieces);
    match what {
        Restore::Nothing => {
            log(&[kv("display", gdi), then("nothing to put back (this app didn't change it)")]);
            return false;
        }
        Restore::UserChanged => {
            let outcome = "left alone (it reads as another setting than the No scaling this app set: changed elsewhere, that one is kept)";
            log(&[
                kv("display", gdi),
                kv("nvidia", &nvidia_name(set)),
                kv("back", &nvidia_name(back)),
                then(outcome),
            ]);
            return false;
        }
        Restore::PutBack if nvidia::set_scaling(data, gdi, back) => {
            log(&[
                kv("display", gdi),
                kv("before", &nvidia_name(set)),
                kv("after", &nvidia_name(nvidia::scaling(data, gdi))),
                then(&format!("put back to {}", nvidia_name(back))),
            ]);
            return false;
        }
        _ => {}
    }
    // Kept, here and in resolution.state. An unreadable setting is not one the user changed: the driver may only be
    // busy (a mode change under way, the display asleep), and the original would be lost for good.
    let outcome = match what {
        Restore::Unreadable => format!(
            "deferred (the setting can't be read right now, which doesn't mean it was changed): {} is kept and tried again at the next display change or grace period",
            nvidia_name(back)
        ),
        Restore::PutBack => "deferred (the driver refused): tried again at the next display change or grace period".to_string(),
        _ => "deferred (the desktop isn't at its saved mode): tried again at the next display change or grace period".to_string(),
    };
    log(&[
        kv("display", gdi),
        kv("nvidia", &nvidia_name(set)),
        kv("back", &nvidia_name(back)),
        modes_of(app, gdi),
        then(&outcome),
    ]);
    true
}

/// The mode this app set goes back without the engine: the process is ending on an error, or the engine is in the
/// middle of something. From any thread. A scaling setting still to put back from earlier stays in resolution.state,
/// for the next start.
pub fn put_back(app: &App) {
    let held = app.mode.lock().unwrap_or_else(PoisonError::into_inner).take();
    let Some(r) = held else {
        app.log.write("revert", &[then(NOTHING_OF_OURS)]);
        return;
    };
    app.guard.delete(&state_file(app));
    let owned = app.owned.lock().unwrap_or_else(PoisonError::into_inner).clone();
    revert_mode(app, &r, &owned, &mut 0);
    if restore_scaling_at(app, &r.gdi, r.scaling_back) {
        let state = ModeState::scaling_only(&r.gdi, r.scaling_back, Some(&r.id));
        app.guard.save_text(&state_file(app), &format_mode_state(&state));
    }
}

impl Engine {
    // ---- reading what the displays and the lists say ----

    pub(super) fn profiled_running(&self) -> bool {
        self.running.iter().any(|r| self.profiles.contains_key(&r.name))
    }

    /// On the HDR list or with a competitive resolution.
    pub(super) fn followed(&self, name: &str) -> bool {
        self.listed.contains(name) || self.profiles.contains_key(name)
    }

    /// The game's own resolution to stretch over its competitive one, or None: it has none, or it doesn't fit.
    pub(super) fn stretch_of(&self, name: &str) -> Option<Mode> {
        let (own, p) = (self.stretches.get(name)?, self.profiles.get(name)?);
        fits(*own, *p).then_some(*own)
    }

    /// The desktop is in the competitive mode this app set.
    pub(super) fn in_our_mode(&self) -> bool {
        let data = &self.app.data;
        self.res.as_ref().is_some_and(|r| {
            Some(r.mode) == resolution::current(data, &r.gdi)
                && r.area.is_none_or(|a| resolution::stretched(data, &r.gdi, a.width, a.height))
        })
    }

    /// A stretched mode was replaced by one set elsewhere, in practice by a game in exclusive fullscreen. Shown in the
    /// flyout and the tooltip, because the notification about it is easily missed.
    pub(super) fn stretch_lost(&self) -> bool {
        self.res.as_ref().is_some_and(|r| r.area.is_some())
            && !self.in_our_mode()
            && !self.res.as_ref().is_some_and(|r| resolution::at_saved(&self.app.data, &r.gdi))
    }

    /// The display a game's competitive resolution goes on, and why.
    fn target_gdi_for(&self, game: &str) -> (String, String) {
        let data = &self.app.data;
        let connected: Vec<String> = hdr::all(data).into_iter().map(|d| d.gdi).collect();
        super::target_display(self.screens.get(game).map(String::as_str), &hdr::primary_gdi(data), &connected)
    }

    /// A display's id from its GDI name; the GDI name itself if no display has it now.
    fn display_id_of(&self, gdi: &str) -> String {
        let display = hdr::all(&self.app.data).into_iter().find(|d| d.gdi == gdi);
        display.map_or(gdi.to_string(), |d| hdr::identified(&self.app.data, d).id())
    }

    /// The GDI name the display with this id (or GDI name) has now; None if it isn't connected.
    fn gdi_of(&self, id: &str) -> Option<String> {
        let data = &self.app.data;
        hdr::all(data)
            .into_iter()
            .find(|d| d.is(id) || hdr::identified(data, d.clone()).is(id))
            .map(|d| d.gdi)
            .filter(|gdi| !gdi.is_empty())
    }

    fn read(&self, gdi: &str) -> Option<Picture> {
        resolution::read(&self.app.data, gdi)
    }

    fn current(&self, gdi: &str) -> Option<Mode> {
        resolution::current(&self.app.data, gdi)
    }

    // ---- the log ----

    pub(super) fn ours(&self) -> String {
        ours_text(self.res.as_ref())
    }

    /// Whether the active mode is what the game's profile asks for now; "-" without a profile.
    fn matches_text(&self, name: &str) -> &'static str {
        match (&self.res, self.profiles.get(name)) {
            (Some(r), Some(p)) if matches(r, *p, self.stretch_of(name)) => "yes",
            (Some(_), Some(_)) => "no",
            _ => "-",
        }
    }

    /// How the last switch went: the steps taken and what Windows answered.
    fn set_mode_trace(&self, m: &Held) -> String {
        match m.area {
            None => format!("cds={}", cds_name(self.last_cds)),
            Some(_) => self.last_stretch.clone().unwrap_or_else(|| "?".to_string()),
        }
    }

    /// The state every display-change line carries: the modes, whose they are, what runs, HDR.
    pub(super) fn change_state(&self) -> String {
        let gdi = self
            .res
            .as_ref()
            .map_or_else(|| hdr::primary_gdi(&self.app.data), |r| r.gdi.clone());
        pairs(&[
            kv("display", &gdi),
            modes_of(self.app, &gdi),
            kv("picture", self.read(&gdi)),
            kv("ours", &self.ours()),
            kv("inOurMode", self.in_our_mode()),
            kv("stretchLost", self.stretch_lost()),
            kv("profiledRunning", self.profiled_running()),
            kv("running", self.running.len()),
            kv("paused", self.paused),
            kv("hdr", &self.hdr_text()),
        ])
    }

    /// "current=… saved=…" of the display a game's resolution goes on when none is set: the start line's.
    pub(super) fn modes_of(&self, gdi: &str) -> String {
        modes_of(self.app, gdi)
    }

    /// "Screen switched to 2368 × 1332 after Counter-Strike 2 started. If it doesn't fit, restart the game."
    pub(super) fn res_hint(&self, name: &str) -> String {
        let text = self.res.as_ref().map(Held::text).unwrap_or_default();
        format!(
            "Screen switched to {text} after {} started. If it doesn't fit, restart the game.",
            self.display_name(name)
        )
    }

    /// The tooltip's second line while a competitive resolution is set: "2368 × 1332 – Counter-Strike 2".
    pub(super) fn mode_status(&self) -> Option<String> {
        let r = self.res.as_ref()?;
        let what = if self.stretch_lost() {
            format!("{} not stretched", resolution::text(r.mode))
        } else if r.last == Verdict::GameOwnMode {
            format!("{} (the game set its own mode)", r.text())
        } else if r.last == Verdict::GiveUp {
            format!("{} (reset by Windows)", r.text())
        } else {
            r.text()
        };
        Some(format!("{what} – {}", self.display_name(&r.game)))
    }

    // ---- resolution.state ----

    /// Who else needs to know the mode this app holds: a thread that is ending the app on an error (App::mode).
    fn share(&self) {
        *self.app.mode.lock().unwrap_or_else(PoisonError::into_inner) = self.res.clone();
    }

    fn write_state(&self, state: &ModeState) {
        self.app.guard.save_text(&state_file(self.app), &format_mode_state(state));
    }

    fn delete_state(&self) {
        self.app.guard.delete(&state_file(self.app));
    }

    fn save_state(&self) {
        if let Some(r) = &self.res {
            self.write_state(&r.state());
        }
        self.share();
    }

    /// The mode is no longer this app's: forgotten here, in resolution.state and for a dying thread.
    fn take_res(&mut self) -> Option<Held> {
        let r = self.res.take();
        self.delete_state();
        self.share();
        r
    }

    // ---- switching ----

    /// The desktop to a competitive mode: 1:1 in the middle, or stretched over its area.
    fn set_mode(&mut self, m: &Held) -> bool {
        let data = &self.app.data;
        match m.area {
            None => {
                self.last_cds = resolution::apply(data, &m.gdi, m.mode);
                self.last_cds == 0
            }
            Some(area) => {
                let (ok, trace) = resolution::apply_stretched(data, &m.gdi, m.mode, area, &mut self.last_cds);
                self.last_stretch = Some(trace);
                ok
            }
        }
    }

    /// Switches the desktop to a game's competitive resolution. The first profiled game to start sets it and it stays
    /// until no profiled game runs. True if the mode was switched just now.
    pub(super) fn apply_resolution(&mut self, name: &str) -> bool {
        let (app, data) = (self.app, &self.app.data);
        if self.paused {
            self.log("apply", &[kv("game", name), then("skipped (paused)")]);
            return false;
        }
        let Some(p) = self.profiles.get(name).copied() else {
            self.log(
                "apply",
                &[kv("game", name), then("skipped (no competitive resolution for this game)")],
            );
            return false;
        };
        if let Some(r) = self
            .res
            .as_ref()
            .filter(|r| r.game.is_empty() && !matches(r, p, self.stretch_of(name)))
        {
            // Taken over from a previous run, but it isn't what this game asks for now: back to the saved mode, then
            // this game's own, as if nothing had been left.
            let outcome = "the mode a previous run left isn't this game's profile: putting it back, then applying this game's";
            self.log(
                "apply",
                &[
                    kv("game", name),
                    kv("want", p),
                    kv("display", &r.gdi),
                    modes_of(app, &r.gdi),
                    kv("ours", &self.ours()),
                    then(outcome),
                ],
            );
            self.revert_resolution();
        }
        if self.res.is_some() {
            return self.apply_held(name, p);
        }
        let (gdi, target_why) = self.target_gdi_for(name);
        self.mode_tried.insert(name.to_string(), gdi.clone());
        let Some(now) = self.current(&gdi) else {
            self.log(
                "apply",
                &[
                    kv("game", name),
                    kv("want", p),
                    kv("display", &gdi),
                    kv("why", &target_why),
                    then("skipped (Windows gave no current mode for this display)"),
                ],
            );
            return false;
        };
        self.notices.clear(name); // a new switch: what was wrong last time is kept only if it comes up again
        let want_hz = if p.hz > 0 { p.hz } else { now.hz };
        let mut area = Mode { hz: want_hz, ..p };
        // A game in borderless mode can have a lower resolution of its own, stretched over the competitive one.
        let own = self.stretch_of(name);
        if let Some(dropped) = self.stretches.get(name).copied().filter(|_| own.is_none()) {
            let outcome = "stretch dropped (it doesn't fit inside the area): the plain area is used";
            self.log(
                "apply-stretch",
                &[kv("game", name), kv("stretch", dropped), kv("area", area), then(outcome)],
            );
            let text = format!(
                "{} doesn't fit inside {}, so {} isn't stretched. Pick a smaller one.",
                resolution::text(dropped),
                resolution::text(area),
                self.display_name(name)
            );
            self.problem(name, "fit", &text);
        }
        let wanted = own.map_or(area, |own| Mode { hz: want_hz, ..own });
        // What exists decides: the stretch at the wanted rate, else the plain area, else a lower rate.
        let area_rates = resolution::rates(data, &gdi, area.width, area.height);
        let own_rates = own
            .map(|own| resolution::rates(data, &gdi, own.width, own.height))
            .unwrap_or_default();
        let plan = resolution::choose(
            area,
            own,
            want_hz,
            p.hz > 0,
            now.hz,
            (&area_rates, &own_rates),
            &self.display_name(name),
        );
        let mut mode = plan.mode.unwrap_or(wanted);
        let mut stretch = plan.area.is_some();
        if let Some(m) = plan.mode {
            area = plan.area.unwrap_or(m);
        }
        // What every "apply" line starts with: the game, the display and why it was picked, what is wanted, what is there.
        let asked = pairs(&[
            kv("game", name),
            kv("display", &gdi),
            kv("why", &target_why),
            kv("want", wanted),
            kv("area", own.map(|_| Mode { hz: want_hz, ..p })),
            kv("profileHz", &if p.hz > 0 { p.hz.to_string() } else { "current".to_string() }),
            kv("current", now),
            kv("saved", resolution::saved(data, &gdi)),
            kv("plan", &plan.why),
        ]);
        if self.leftover.as_ref().is_some_and(|l| l.gdi != gdi || l.mode != now) {
            // gone since: nothing of ours is left
            self.leftover = None;
            if self.stray_scaling < 0 {
                self.delete_state();
            }
        }
        let problem = |e: &mut Engine| {
            if let (Some(reason), Some(text)) = (plan.reason, plan.message.as_deref()) {
                e.problem(name, reason, text);
            }
        };
        if plan.mode.is_none() {
            let outcome = format!(
                "unavailable (the display has no {}x{} at {want_hz} Hz{}: nothing switched)",
                wanted.width,
                wanted.height,
                if own.is_some() { ", and not the plain area either" } else { "" }
            );
            self.log(
                "apply",
                &[
                    asked,
                    kv("sizeExistsAtHz", &rates_text(app, &gdi, wanted.width, wanted.height)),
                    kv(
                        "areaExistsAtHz",
                        own.map(|_| rates_text(app, &gdi, area.width, area.height)).as_ref(),
                    ),
                    then(&outcome),
                ],
            );
            problem(self);
            return false;
        }
        let back_of = |e: &Engine| resolution::saved(&e.app.data, &gdi);
        if mode == now && (!stretch || resolution::stretched(data, &gdi, area.width, area.height)) {
            let Some(leftover) = self.leftover.take() else {
                let outcome = "skipped (the desktop is already in this mode, set elsewhere: not tracked, NVIDIA scaling not touched, nothing to put back)";
                self.log("apply", &[asked, then(outcome)]);
                return false;
            };
            // Already in that mode because this app left it there (Windows refused to put it back): it is ours, so it
            // is tracked and put back like one set just now, and the scaling is taken as usual.
            let scaling_back = self.take_scaling(&gdi);
            let back = leftover.back.or_else(|| back_of(self));
            let mut kept = Held::new(
                &gdi,
                &self.display_id_of(&gdi),
                mode,
                back,
                stretch.then_some(area),
                name,
                scaling_back,
            );
            kept.fell_back = own.filter(|_| plan.kind == Kind::NoStretch);
            kept.scaling_pending = self.last_take == Take::NotAtSaved;
            kept.centred = !stretch && centred(self.read(&gdi));
            self.res = Some(kept);
            self.save_state();
            let outcome = "taken over (the desktop is already in this mode, left there by this app when it couldn't be put back: tracked again, put back when the game closes)";
            self.log(
                "apply",
                &[
                    asked,
                    kv("back", back),
                    kv("scalingBack", scaling_back),
                    kv("picture", self.read(&gdi)),
                    then(outcome),
                ],
            );
            problem(self);
            self.scaling_problem(name);
            return false;
        }
        problem(self); // not what the profile asks for: said before it shows
        let before = self.read(&gdi);
        // Before the mode: the game's own mode change must find No scaling already set. For a stretched mode too: it
        // only lasts while the game sets no mode of its own, and a game that does is then shown 1:1 in the middle.
        let scaling_back = self.take_scaling(&gdi);
        let back = back_of(self).or(Some(now));
        let mut active = Held::new(
            &gdi,
            &self.display_id_of(&gdi),
            mode,
            back,
            stretch.then_some(area),
            name,
            scaling_back,
        );
        active.scaling_pending = self.last_take == Take::NotAtSaved;
        active.fell_back = own.filter(|_| plan.kind == Kind::NoStretch);
        self.scaling_problem(name);
        let mut ok = self.set_mode(&active);
        let mut trace = self.set_mode_trace(&active);
        let failed_pieces = |e: &Engine, trace: &str| {
            [
                asked.clone(),
                kv("pictureBefore", before),
                kv("scalingBack", scaling_back),
                kv("how", trace),
                kv("now", e.current(&gdi)),
            ]
        };
        if !ok && stretch {
            // The driver wouldn't stretch it (apply_stretched has put the saved mode back): the plain area instead.
            let outcome = format!("the stretch FAILED (Windows refused it: {trace}): falling back to the plain area");
            let mut line = failed_pieces(self, &trace).to_vec();
            line.push(then(&outcome));
            self.log("apply", &line);
            ok = fall_back_to_area(app, &mut active, &mut self.last_cds);
            if ok {
                stretch = false;
                trace += &format!(",fallback(cds={})", cds_name(self.last_cds));
                self.problem(name, "stretch-failed", &stretch_failed_text(mode, area));
                mode = active.mode;
            }
        }
        if !ok {
            let outcome = format!("failed (Windows refused the mode: {trace})");
            let mut line = failed_pieces(self, &trace).to_vec();
            line.push(then(&outcome));
            self.log("apply", &line);
            self.restore_scaling(&gdi, scaling_back);
            let text = format!(
                "Couldn't switch to {} at {} Hz for {}.",
                active.text(),
                mode.hz,
                self.display_name(name)
            );
            self.problem(name, "refused", &text);
            return false;
        }
        let n = active.n;
        let outcome = if stretch {
            "applied (stretched over the area)"
        } else if active.fell_back.is_some() {
            "applied (1:1, centred: the plain area, without the stretch)"
        } else {
            "applied (1:1, centred)"
        };
        self.log(
            "apply",
            &[
                asked,
                kv("back", active.back),
                kv("scalingBack", scaling_back),
                kv("how", &trace),
                then(outcome),
            ],
        );
        self.res = Some(active);
        self.leftover = None;
        self.save_state();
        if keep_hdr(app, &self.owned) {
            self.keep_mode(); // putting HDR back would itself reset the mode
        }
        if self.res.as_ref().map(|r| r.n) != Some(n) {
            return false; // let go of meanwhile (see check_mode)
        }
        if stretch {
            // SetDisplayConfig saying yes isn't the stretch showing: looked at now, and once more in 500 ms if not.
            let held = resolution::stretched(data, &gdi, area.width, area.height);
            let outcome = if held {
                "the desktop is stretched over the area"
            } else {
                "NOT stretched over the area after the switch: looked at again in 500 ms, then set once more or replaced by the plain area"
            };
            self.log(
                "picture",
                &[
                    kv("game", name),
                    kv("display", &gdi),
                    kv("before", before),
                    kv("after", self.read(&gdi)),
                    kv("now", self.current(&gdi)),
                    kv("stretched", held),
                    then(outcome),
                ],
            );
            if let Some(r) = self.res.as_mut() {
                r.unverified = !held;
            }
            tray::kill_timer(STRETCH_VERIFY);
            self.stretch_verify = !held;
            if !held {
                tray::set_timer(STRETCH_VERIFY, STRETCH_VERIFY_MS);
            }
            return true;
        }
        self.check_centred(name, before); // the panel should still get its native signal, the smaller desktop centred in it
        true
    }

    /// A game with a profile starts while a mode of ours is held: taken over, kept, or found lost and decided about.
    fn apply_held(&mut self, name: &str, p: Mode) -> bool {
        let Some(r) = self.res.as_mut() else { return false };
        let adopted = r.game.is_empty();
        if adopted {
            r.game = name.to_string();
        }
        let gdi = r.gdi.clone();
        if adopted {
            let c = r.area.is_none() && centred(resolution::read(&self.app.data, &gdi));
            if let Some(r) = self.res.as_mut() {
                r.centred = c;
            }
        }
        let holder = self.res.as_ref().map_or(String::new(), |r| r.game.clone());
        let lost = !self.in_our_mode();
        let what = if adopted {
            "the mode a previous run left is this game's: taken over for it".to_string()
        } else if holder != name {
            format!("held by {holder}: the first game's mode keeps priority while both run, this game's profile is not applied")
        } else {
            "already held for this game".to_string()
        };
        let how = if lost {
            "; the desktop is NOT in that mode: checking why"
        } else {
            "; the desktop is in it: nothing to set"
        };
        self.log(
            "apply",
            &[
                kv("game", name),
                kv("want", p),
                kv("display", &gdi),
                self.modes_of(&gdi),
                kv("ours", &self.ours()),
                kv("inOurMode", !lost),
                kv("matchesProfile", self.matches_text(name)),
                then(&(what + how)),
            ],
        );
        if !lost {
            return false;
        }
        // Lost meanwhile (a reset during the grace period or the Steam start, or under the game that holds it): set
        // again for the game that holds it, unless it was changed on purpose.
        let n = self.res.as_ref().map(|r| r.n);
        self.check_mode(How::GameStart) == Verdict::Reapply && self.res.as_ref().map(|r| r.n) == n && self.in_our_mode()
    }

    /// Back to the saved mode, but only if the desktop is still in the mode this app set.
    pub(super) fn revert_resolution(&mut self) {
        let Some(mut r) = self.take_res() else {
            self.log("revert", &[then(NOTHING_OF_OURS)]);
            return;
        };
        let left = revert_mode(self.app, &r, &self.owned, &mut self.last_cds);
        self.restore_scaling(&r.gdi, r.scaling_back); // separate from the mode: put back either way
        if !left {
            return;
        }
        // Windows refused and the desktop is still in our temporary mode. It stays ours: remembered here and in
        // resolution.state, so the next game that wants it, or the next start of the app, takes it over and puts it back.
        let stray_here = self.stray_scaling >= 0
            && self
                .stray_display
                .as_ref()
                .is_none_or(|d| self.gdi_of(d).as_deref() == Some(&r.gdi));
        r.scaling_back = if stray_here { self.stray_scaling } else { -1 }; // not put back at a temporary mode: kept for later
        if stray_here || self.stray_scaling < 0 {
            self.write_state(&r.state()); // another display's scaling record stays as it is
        }
        let outcome =
            "the desktop is still in our mode: remembered as ours (the next game that wants it, or the next start, takes it over)";
        self.log(
            "revert",
            &[
                kv("display", &r.gdi),
                kv("ours", &ours_text(Some(&r))),
                kv("now", self.current(&r.gdi)),
                then(outcome),
            ],
        );
        self.leftover = Some(r);
    }

    /// A mode change can take HDR down with it: what this app owns goes back on. True if HDR was switched.
    fn keep_hdr(&self) -> bool {
        keep_hdr(self.app, &self.owned)
    }

    // ---- NVIDIA's No scaling ----

    /// Switches the driver's scaling to No scaling, so a game that sets its own mode in exclusive fullscreen stays
    /// centred too. The setting to put back afterwards, or -1 if nothing was changed: no NVIDIA driver, it already
    /// centres, or the desktop isn't at its saved mode.
    fn take_scaling(&mut self, gdi: &str) -> i32 {
        let s = nvidia::scaling(&self.app.data, gdi);
        self.last_take = Take::Unreadable;
        if s < 0 {
            let outcome = "not taken (the setting couldn't be read: no NVIDIA driver, another GPU's display, or the driver answered with an error) – a game in exclusive fullscreen is scaled as the driver is set";
            self.log("scaling-take", &[kv("display", gdi), kv("nvidia", &nvidia_name(s)), then(outcome)]);
            return -1;
        }
        self.last_take = Take::AlreadyCentres;
        if nvidia::centres(s) {
            let elsewhere = self.stray_display.as_ref().filter(|d| self.gdi_of(d).as_deref() != Some(gdi));
            if let Some(stray) = elsewhere.filter(|_| self.stray_scaling >= 0) {
                let outcome = "not taken (it already centres; the setting still to put back belongs to another display)";
                self.log(
                    "scaling-take",
                    &[
                        kv("display", gdi),
                        kv("nvidia", &nvidia_name(s)),
                        kv("strayScaling", self.stray_scaling),
                        kv("strayDisplay", stray),
                        then(outcome),
                    ],
                );
                return -1;
            }
            let back = std::mem::replace(&mut self.stray_scaling, -1);
            self.stray_display = None;
            let outcome = if back >= 0 {
                format!(
                    "not changed (it already centres, left that way by this app: the original {} is put back afterwards)",
                    nvidia_name(back)
                )
            } else {
                "not changed (it already centres, set that way by the user: nothing to put back)".to_string()
            };
            self.log(
                "scaling-take",
                &[kv("display", gdi), kv("nvidia", &nvidia_name(s)), kv("back", back), then(&outcome)],
            );
            return back;
        }
        // The driver saves the whole display configuration with the setting, the current resolution included: so it is
        // only ever changed while the desktop is at the mode saved in display settings, never at a temporary one.
        if !resolution::at_saved(&self.app.data, gdi) {
            self.last_take = Take::NotAtSaved;
            let outcome = format!(
                "not taken (the desktop isn't at its saved mode, and the driver would save this one with the setting): tried again when our mode is next set from the saved one – until then a game in exclusive fullscreen is scaled as {}",
                nvidia_name(s)
            );
            self.log(
                "scaling-take",
                &[
                    kv("display", gdi),
                    kv("nvidia", &nvidia_name(s)),
                    self.modes_of(gdi),
                    then(&outcome),
                ],
            );
            return -1;
        }
        let set = nvidia::set_scaling(&self.app.data, gdi, nvidia::NO_SCALING);
        let after = nvidia::scaling(&self.app.data, gdi); // read back: the driver saying yes isn't the setting being there
        self.last_take = took(set, after);
        let outcome = match self.last_take {
            Take::Taken => "taken (No scaling until the game closes)".to_string(),
            Take::Unverified => "taken, not verified (the driver took No scaling, but the setting can't be read back): put back when the game closes".to_string(),
            Take::NotStuck => format!(
                "DID NOT STICK (the driver took No scaling, but the setting reads {}) – a game in exclusive fullscreen is scaled as that; nothing to put back",
                nvidia_name(after)
            ),
            _ => format!(
                "FAILED (the driver refused No scaling) – a game in exclusive fullscreen is scaled as {}",
                nvidia_name(if after < 0 { s } else { after })
            ),
        };
        self.log(
            "scaling-take",
            &[
                kv("display", gdi),
                kv("before", &nvidia_name(s)),
                kv("setAnswered", set),
                kv("after", &nvidia_name(after)),
                then(&outcome),
            ],
        );
        if resolution::changed(self.last_take) {
            s
        } else {
            -1
        }
    }

    /// After take_scaling: said if No scaling isn't set (and there is an NVIDIA driver to set it).
    fn scaling_problem(&mut self, game: &str) {
        if let Some(text) = scaling_hint(self.last_take) {
            self.problem(game, "scaling", &text);
        }
    }

    /// Puts the scaling setting back, only if it is still the No scaling this app set. Kept for later if the desktop
    /// isn't at its saved mode or the setting can't be read: the next display change or grace period.
    fn restore_scaling(&mut self, gdi: &str, back: i32) {
        if !restore_scaling_at(self.app, gdi, back) {
            return;
        }
        self.stray_scaling = back;
        let id = self.display_id_of(gdi);
        if self.res.is_none() {
            self.write_state(&ModeState::scaling_only(gdi, back, Some(&id))); // a crash before the retry still puts it back
        }
        self.stray_display = Some(id);
    }

    /// A scaling setting still to put back goes back now, on the display it came from, if it is connected.
    pub(super) fn restore_stray_scaling(&mut self) {
        if self.stray_scaling < 0 {
            return;
        }
        let gdi = match &self.stray_display {
            None => Some(hdr::primary_gdi(&self.app.data)),
            Some(id) => self.gdi_of(id),
        };
        let Some(gdi) = gdi else {
            self.log(
                "scaling-stray",
                &[
                    kv("strayScaling", self.stray_scaling),
                    kv("strayDisplay", self.stray_display.as_ref()),
                    then("kept (that display isn't connected now)"),
                ],
            );
            return;
        };
        let back = std::mem::replace(&mut self.stray_scaling, -1);
        self.log(
            "scaling-stray",
            &[
                kv("display", &gdi),
                kv("back", &nvidia_name(back)),
                then("putting back a scaling setting left from earlier"),
            ],
        );
        self.restore_scaling(&gdi, back);
        if self.stray_scaling >= 0 {
            return; // deferred again
        }
        self.stray_display = None;
        if self.res.is_some() {
            return;
        }
        match self.leftover.as_mut() {
            Some(leftover) => {
                leftover.scaling_back = -1;
                let state = leftover.state();
                self.write_state(&state); // the mode left behind is still to put back
            }
            None => self.delete_state(),
        }
    }

    // ---- when it can't be had as asked (Fallback.cs) ----

    /// 500 ms after a stretched mode was set and didn't show as stretched: looked at again. Still not: set once more,
    /// through the same decision as every lost mode; and if that doesn't stretch it either, the plain area is used
    /// and the user told.
    pub(super) fn verify_stretch(&mut self) {
        tray::kill_timer(STRETCH_VERIFY);
        self.stretch_verify = false;
        let Some(r) = self.res.as_mut().filter(|r| r.area.is_some() && r.unverified) else {
            let outcome = "nothing to verify any more (the mode was put back, replaced or let go of meanwhile)";
            self.log("stretch-verify", &[kv("ours", &self.ours()), then(outcome)]);
            return;
        };
        r.unverified = false;
        let r = r.clone();
        let (stretch, area) = (r.mode, r.area.unwrap_or_default());
        let start = |e: &Engine| [kv("game", &r.game), kv("display", &r.gdi), kv("ours", &e.ours())];
        if self.in_our_mode() {
            let mut line = start(self).to_vec();
            line.extend([
                kv("picture", self.read(&r.gdi)),
                kv("stretched", true),
                then("stretched over the area now: nothing to do"),
            ]);
            self.log("stretch-verify", &line);
            return;
        }
        let mut line = start(self).to_vec();
        line.extend([
            kv("now", self.current(&r.gdi)),
            kv("picture", self.read(&r.gdi)),
            kv("stretched", false),
            then("still not stretched over the area 500 ms after the switch: deciding like any lost mode, once"),
        ]);
        self.log("stretch-verify", &line);
        let v = self.check_mode(How::StretchVerify);
        let same = self.res.as_ref().is_some_and(|now| now.n == r.n && now.area.is_some());
        if !same || !matches!(v, Verdict::Reapply | Verdict::GiveUp) {
            let outcome = "left at that decision (not a stretch the driver failed to carry out)";
            self.log(
                "stretch-verify",
                &[
                    kv("game", &r.game),
                    kv("decided", &format!("{v:?}")),
                    kv("ours", &self.ours()),
                    then(outcome),
                ],
            );
            self.update_tray();
            return;
        }
        if self.in_our_mode() {
            let mut line = start(self).to_vec();
            line.extend([
                kv("picture", self.read(&r.gdi)),
                kv("stretched", true),
                then("stretched over the area after setting it once more"),
            ]);
            self.log("stretch-verify", &line);
            self.update_tray();
            return;
        }
        let mut line = start(self).to_vec();
        line.extend([
            kv("now", self.current(&r.gdi)),
            kv("picture", self.read(&r.gdi)),
            kv("stretched", false),
            kv("trace", self.last_stretch.as_ref()),
            then("NOT stretched after setting it once more: falling back to the plain area"),
        ]);
        self.log("stretch-verify", &line);
        let mut held = self.res.take().unwrap_or(r);
        let ok = fall_back_to_area(self.app, &mut held, &mut self.last_cds);
        let text = format!(
            "Couldn't switch to {} at {} Hz for {}, nor to {} without the stretch.",
            held.text(),
            held.mode.hz,
            self.display_name(&held.game),
            resolution::text(area)
        );
        let game = held.game.clone();
        held.gave_up &= !ok;
        self.res = Some(held);
        if ok {
            self.save_state();
            self.check_centred(&game, None);
            self.problem(&game, "stretch-failed", &stretch_failed_text(stretch, area));
        } else {
            self.problem(&game, "refused", &text);
            self.revert_resolution();
        }
        self.update_tray();
    }

    /// A 1:1 mode was just set: the panel should still get its own signal, with the smaller desktop centred in it.
    /// Remembers whether it is (only a mode that was centred can lose that later) and says so if not. before: the
    /// display path before the switch, if it is known.
    fn check_centred(&mut self, name: &str, before: Option<Picture>) {
        let Some((gdi, mode)) = self.res.as_ref().map(|r| (r.gdi.clone(), r.mode)) else {
            return;
        };
        let after = self.read(&gdi);
        if let Some(r) = self.res.as_mut() {
            r.centred = centred(after);
        }
        let resized = matches!((before, after), (Some(b), Some(a)) if a.target != b.target);
        let outcome = match after {
            None => "the display path couldn't be read: not checked",
            Some(_) if resized => "the signal to the panel changed size: the monitor is scaling",
            Some(a) if !a.centered() => "not centred: the driver stretches it",
            Some(_) if before.is_none() => "centred 1:1 (the signal before the switch isn't known: not compared)",
            Some(_) => "centred 1:1, the panel keeps its signal",
        };
        self.log(
            "picture",
            &[
                kv("game", name),
                kv("display", &gdi),
                kv("before", before),
                kv("after", after),
                kv("now", self.current(&gdi)),
                kv("nvidia", &nvidia_name(nvidia::scaling(&self.app.data, &gdi))),
                then(outcome),
            ],
        );
        let Some(after) = after else { return };
        let mode = resolution::text(mode);
        if resized {
            let text = format!(
                "The monitor is scaling {mode}. In NVIDIA Control Panel › Adjust desktop size and position, choose No scaling on the GPU."
            );
            self.problem(name, "monitor-scales", &text);
        } else if !after.centered() {
            let text = format!(
                "{mode} is being stretched. In NVIDIA Control Panel › Adjust desktop size and position, untick Override the scaling mode."
            );
            self.problem(name, "not-centred", &text);
        }
    }

    // ---- keeping the mode (ModeKeeper.cs) ----

    /// Decide in a moment, after ms without another call, rather than now: a burst of changes gets one decision.
    pub(super) fn check_soon(&mut self, how: How, ms: u32) {
        let now = self.now_ms();
        if self.mode_check && self.check_since >= 0 && now - self.check_since > 5000 {
            return; // already put off for 5 s: let it fire
        }
        if !self.mode_check {
            self.check_since = now;
        }
        // A display change waited for is checked as one: it also covers the case that no game needs the mode any more.
        if !(self.mode_check && self.check_how == How::DisplayChange) {
            self.check_how = how;
        }
        self.mode_check = true;
        tray::set_timer(MODE_CHECK, ms);
    }

    /// The pending check fires: what it was started for.
    fn take_check(&mut self) -> How {
        self.check_since = -1;
        std::mem::take(&mut self.check_how)
    }

    /// What `decide` needs, read from Windows now.
    fn see(&mut self, how: How) -> Option<Seen> {
        let now = self.now_ms();
        let game_running = self.profiled_running() || matches!(how, How::GameStart | How::OwnSwitch | How::StretchVerify);
        let since_change_ms = if how == How::Scan && self.last_change >= 0 {
            (now - self.last_change).min(i64::from(i32::MAX)) as i32
        } else {
            -1
        };
        let (data, paused) = (&self.app.data, self.paused);
        let r = self.res.as_mut()?;
        Some(Seen {
            want: Some(r.mode),
            area: r.area,
            back: r.back,
            current: resolution::current(data, &r.gdi),
            saved: resolution::saved(data, &r.gdi),
            picture: resolution::read(data, &r.gdi),
            stretched: r.area.is_some_and(|a| resolution::stretched(data, &r.gdi, a.width, a.height)),
            was_centred: r.centred,
            // A game that is just starting counts (Steam's Play comes before its process), and so does our own HDR
            // switch, which is only followed up if the desktop was in our mode just before it.
            game_running,
            paused,
            retries: recent(&mut r.reapplied, now),
            gave_up: r.gave_up,
            since_change_ms,
            how,
        })
    }

    /// Is the desktop still in the mode this app set, and if not, why not and what now? Decides, writes the decision
    /// down and carries it out. Every path that can find the mode lost ends up here.
    pub(super) fn check_mode(&mut self, how: How) -> Verdict {
        let Some(s) = self.see(how) else { return Verdict::None };
        let v = decide(&s);
        self.last_check = self.now_ms();
        let Some(r) = self.res.as_mut() else { return Verdict::None };
        (r.last, r.last_current) = (v, s.current);
        let r = r.clone();
        let game = if r.game.is_empty() { "?" } else { r.game.as_str() };
        let line = [
            kv("how", &self::how(how)),
            kv("game", game),
            kv("display", &r.gdi),
            kv("ours", &ours_text(Some(&r))),
            kv("current", s.current),
            kv("saved", s.saved),
            kv("back", s.back),
            kv("picture", s.picture),
            kv("stretched", r.area.map(|_| s.stretched)),
            kv("wasCentred", r.area.is_none().then_some(r.centred)),
            kv("retries", &format!("{}/{BUDGET}", s.retries)),
            kv("gaveUp", s.gave_up),
            kv("sinceChangeMs", s.since_change_ms),
            then(&verdict_text(v, &s)),
        ];
        // The scan asks every second while the desktop is out of our mode: the same answer is written once a minute.
        if how == How::Scan && v != Verdict::Reapply {
            self.app.log.periodic("mode-check", "mode-check", &line);
        } else {
            self.log("mode-check", &line);
        }
        let name = self.display_name(&r.game);
        let mode = resolution::text(r.mode);
        let now = s.current.map(resolution::text).unwrap_or_default();
        match v {
            Verdict::Keep => {
                if let Some(r) = self.res.as_mut() {
                    r.gave_up = false;
                }
            }
            Verdict::Reapply => {
                self.reapply(how, &s);
            }
            Verdict::GameOwnMode => {
                let text = if r.area.is_some() {
                    format!(
                        "{name} set its own display mode, so {mode} is no longer stretched. Switch the game to borderless and restart it."
                    )
                } else {
                    format!(
                        "{name} set its own display mode ({now}), so the screen isn't at {mode} while it shows. Display Switch leaves the game's mode alone: set the game to {mode} or to borderless for the whole area."
                    )
                };
                self.problem(&r.game, "own", &text);
            }
            Verdict::UserChanged => {
                self.take_res();
                let outcome = "no longer ours: nothing more is switched or put back for it but the NVIDIA scaling";
                self.log(
                    "mode-let-go",
                    &[
                        kv("game", &r.game),
                        kv("display", &r.gdi),
                        kv("ours", &ours_text(Some(&r))),
                        kv("saved", s.saved),
                        kv("was", s.back),
                        then(outcome),
                    ],
                );
                self.restore_scaling(&r.gdi, r.scaling_back); // the mode isn't ours any more, but the scaling still is
                let text = format!(
                    "The display settings were changed while {name} runs, so Display Switch has let go of {}. Restart the game to switch again.",
                    r.text()
                );
                self.problem(&r.game, "user", &text);
            }
            Verdict::GiveUp => {
                if let Some(r) = self.res.as_mut() {
                    r.gave_up = true;
                }
                let what = if Some(r.mode) != s.current {
                    format!("If the game is in exclusive fullscreen at {now}, set it to {mode} or to borderless.")
                } else if r.area.is_some() {
                    "Switch the game to borderless and restart it.".to_string()
                } else {
                    "In NVIDIA Control Panel › Adjust desktop size and position, untick Override the scaling mode.".to_string()
                };
                let text = format!(
                    "Windows keeps resetting the resolution, so {} for {name} isn't set again for now. {what}",
                    r.text()
                );
                self.problem(&r.game, "reset", &text);
            }
            Verdict::None | Verdict::Wait => {}
        }
        v
    }

    /// Sets our mode again, the way it was set the first time, after taking NVIDIA's No scaling back if that was ours
    /// and has been reset. Windows refusing it gets one more try a second later, through the same decision.
    fn reapply(&mut self, how: How, s: &Seen) -> bool {
        let now = self.now_ms();
        if how != How::OwnSwitch {
            // our own HDR switch always resets the mode: no fight
            if let Some(r) = self.res.as_mut() {
                r.reapplied.push(now);
            }
        }
        let scaling = self.retake_scaling();
        let Some(r) = self.res.clone() else { return false };
        let mut ok = self.set_mode(&r);
        let mut trace = self.set_mode_trace(&r);
        if ok && self.keep_hdr() {
            // the mode change took HDR down, and putting HDR back resets the mode
            ok = self.set_mode(&r);
            trace += &format!(",hdr-put-back,{}", self.set_mode_trace(&r));
        }
        let retry = !ok && how != How::Retry;
        let outcome = if ok {
            "re-applied".to_string()
        } else if retry {
            format!("re-apply FAILED (Windows refused: {trace}): trying once more in 1 s")
        } else {
            format!("re-apply FAILED again (Windows refused: {trace}): left to the next check")
        };
        let data = &self.app.data;
        let stretched = r.area.map(|a| resolution::stretched(data, &r.gdi, a.width, a.height));
        let retries = self.res.as_mut().map_or(0, |r| recent(&mut r.reapplied, now));
        self.log(
            "reapply",
            &[
                kv("how", &self::how(how)),
                kv("game", if r.game.is_empty() { "?" } else { &r.game }),
                kv("display", &r.gdi),
                kv("ours", &ours_text(Some(&r))),
                kv("was", s.current),
                kv("saved", s.saved),
                kv("scaling", &scaling),
                kv("trace", &trace),
                kv("now", self.current(&r.gdi)),
                kv("picture", self.read(&r.gdi)),
                kv("stretched", stretched),
                kv("retries", &format!("{retries}/{BUDGET}")),
                then(&outcome),
            ],
        );
        if retry {
            self.check_soon(How::Retry, 1000);
        }
        ok
    }

    /// NVIDIA's No scaling, if this app had set it and something reset it: set again before the mode, as at the start.
    fn retake_scaling(&mut self) -> String {
        let Some((gdi, back, pending, n)) = self.res.as_ref().map(|r| (r.gdi.clone(), r.scaling_back, r.scaling_pending, r.n)) else {
            return "not-ours".to_string();
        };
        if back < 0 && pending {
            // It couldn't be taken when the mode was first set (the desktop wasn't at its saved mode): now, maybe.
            let taken = self.take_scaling(&gdi);
            let still = self.last_take == Take::NotAtSaved;
            if let Some(r) = self.res.as_mut().filter(|r| r.n == n) {
                (r.scaling_back, r.scaling_pending) = (taken, still);
            }
            if taken >= 0 {
                self.save_state();
            }
            return format!("pending-take:{:?}", self.last_take);
        }
        if back < 0 {
            return "not-ours".to_string();
        }
        let now = nvidia::scaling(&self.app.data, &gdi);
        if now < 0 {
            return nvidia_name(now);
        }
        if nvidia::centres(now) {
            return format!("still:{}", nvidia_name(now));
        }
        // As in take_scaling: only at the saved mode, because the driver saves the current mode with the setting.
        if !resolution::at_saved(&self.app.data, &gdi) {
            return format!("reset-to:{},not-retaken(not-at-saved-mode)", nvidia_name(now));
        }
        let set = nvidia::set_scaling(&self.app.data, &gdi, nvidia::NO_SCALING);
        let after = nvidia::scaling(&self.app.data, &gdi);
        let t = took(set, after);
        let how = if resolution::changed(t) {
            ",retaken:"
        } else if t == Take::NotStuck {
            ",retake-DID-NOT-STICK:"
        } else {
            ",retake-FAILED:"
        };
        format!("reset-to:{}{how}{}", nvidia_name(now), nvidia_name(after))
    }

    /// Switching HDR makes Windows reapply the mode saved in display settings, which drops the competitive mode.
    /// Called right after this app's own HDR switch, and only if the desktop was in our mode just before it.
    pub(super) fn keep_mode(&mut self) {
        if self.res.is_none() {
            self.log("keep-mode", &[then("nothing to keep (no mode of ours)")]);
            return;
        }
        let v = self.check_mode(How::OwnSwitch);
        let outcome = if self.res.is_none() {
            "let go of"
        } else {
            "looked at again in 1.5 s"
        };
        self.log(
            "keep-mode",
            &[kv("ours", &self.ours()), kv("decided", &format!("{v:?}")), then(outcome)],
        );
        if self.res.is_some() {
            self.check_soon(How::HdrVerify, 1500);
        }
    }

    /// The once-a-second scan: while a game with a resolution runs, is the desktop still in our mode? Covers a reset
    /// that came without a display change being reported, and one that came while this app wasn't being told.
    pub(super) fn scan_mode(&mut self) {
        if self.res.is_none() || self.paused || self.mode_check || self.stretch_verify || !self.profiled_running() {
            return;
        }
        let now = self.now_ms();
        if self.last_check >= 0 && now - self.last_check < 1000 {
            return; // decided a moment ago
        }
        if self.in_our_mode() {
            if let Some(r) = self.res.as_mut() {
                (r.gave_up, r.last) = (false, Verdict::Keep);
            }
            return;
        }
        // Out of our mode and nothing to do about it (the game's own mode, given up, the display off): asked again
        // only once the mode is another one.
        let Some(r) = &self.res else { return };
        let current = self.current(&r.gdi);
        let settled = matches!(r.last, Verdict::GameOwnMode | Verdict::GiveUp) || (r.last == Verdict::Wait && current.is_none());
        if settled && current == r.last_current {
            return;
        }
        if self.check_mode(How::Scan) != Verdict::Wait {
            self.update_tray();
        }
    }

    /// Waking up: the display often comes back at the saved mode, sometimes without a word from Windows.
    pub(super) fn on_power(&mut self, event: &str) {
        let resume = event == "Resume";
        let outcome = if !resume {
            "noted"
        } else if self.res.is_none() {
            "noted (no mode of ours)"
        } else {
            "checking our mode in 2 s"
        };
        self.log("power", &[kv("event", event), self.change_state(), then(outcome)]);
        let Some(r) = self.res.as_mut().filter(|_| resume) else { return };
        r.gave_up = false; // a new reason for a reset: the budget alone decides
        self.check_soon(How::Resume, 2000);
    }

    /// Unlocking, or the console coming back. back: the display is in use again.
    pub(super) fn on_session(&mut self, event: &str, back: bool) {
        let outcome = if !back {
            "noted"
        } else if self.res.is_none() {
            "noted (no mode of ours)"
        } else {
            "checking our mode in 1 s"
        };
        self.log("session", &[kv("event", event), self.change_state(), then(outcome)]);
        let Some(r) = self.res.as_mut().filter(|_| back) else { return };
        r.gave_up = false;
        self.check_soon(How::Session, 1000);
    }

    /// Windows says the display settings changed (first), or the check after one fires. While a game with a resolution
    /// runs, the mode is kept: a second after the last change of a burst, check_mode decides. With no such game running
    /// a mode that isn't ours any more isn't ours to put back; that is checked again 2 s later first.
    pub(super) fn on_display_changed(&mut self, first: bool) {
        let how = if first { How::DisplayChange } else { self.take_check() };
        let log_as = if first {
            "display-changed"
        } else if how == How::DisplayChange {
            "display-recheck"
        } else {
            "mode-recheck"
        };
        let found = if how == How::DisplayChange {
            self.change_state()
        } else {
            pairs(&[kv("how", &self::how(how)), self.change_state()])
        };
        let profiled = self.profiled_running();
        let gone = self.res.as_ref().is_some_and(|r| Some(r.mode) != self.current(&r.gdi));
        if self.res.is_some() && !profiled && gone {
            if first {
                let outcome = "our mode is gone and no profiled game runs: checking again in 2 s before giving it up";
                self.log(log_as, &[found, then(outcome)]);
                self.check_soon(How::DisplayChange, 2000);
                return;
            }
            let outcome = "our mode is gone and no profiled game runs: no longer ours, nothing is put back but the NVIDIA scaling";
            self.log(log_as, &[found, then(outcome)]);
            if let Some(r) = self.take_res() {
                self.restore_scaling(&r.gdi, r.scaling_back); // the mode isn't ours any more, but the scaling still is
            }
        } else if self.res.is_some() && profiled {
            if first {
                // Not judged in the middle of a burst: a game going into exclusive fullscreen, HDR switching or a monitor
                // waking up reports several changes, and the desktop passes through the saved mode on the way.
                let outcome = "a profiled game runs: deciding about our mode 1 s after the last change";
                self.log(log_as, &[found, then(outcome)]);
                self.check_soon(How::DisplayChange, 1000);
            } else {
                self.log(log_as, &[found, then("a profiled game runs: deciding about our mode now")]);
                self.check_mode(how);
            }
        } else {
            let outcome = if self.res.is_none() {
                "no mode of ours: nothing to do"
            } else if self.in_our_mode() {
                "still in our mode: nothing to do"
            } else {
                "our mode's size and rate are still set, without its stretch, and no profiled game runs: nothing to do until the grace period ends"
            };
            self.log(log_as, &[found, then(outcome)]);
        }
        if !self.profiled_running() {
            self.restore_stray_scaling(); // a deferred restore: maybe the desktop is back at its saved mode now
        }
        self.update_tray();
    }

    /// The pending check's timer fired.
    pub(super) fn mode_check_due(&mut self) {
        tray::kill_timer(MODE_CHECK);
        self.mode_check = false;
        self.on_display_changed(false);
    }

    // ---- crash recovery ----

    /// A previous run was killed while a game had its resolution: if the desktop is still in that mode, it is taken
    /// over (the first look adopts the running game, or the start puts the display back if the game is gone). Windows
    /// drops a CDS_FULLSCREEN mode the moment the process that set it dies, but not a stretched one. The NVIDIA scaling
    /// setting is saved by the driver, so it does survive: it is put back too, or handed to the running game.
    pub(super) fn recover_resolution(&mut self) {
        let file = state_file(self.app);
        // No file, or one that can't be read: nothing was left.
        let Ok(bytes) = std::fs::read(&file) else { return };
        // Why: .NET's File.ReadAllText turns bytes that aren't UTF-8 into U+FFFD and drops a byte order mark.
        let text = String::from_utf8_lossy(&bytes);
        let Some(m) = parse_mode_state(text.trim_start_matches('\u{feff}')) else {
            self.log(
                "recover-mode",
                &[then("resolution.state isn't readable as one: deleted, nothing taken over")],
            );
            self.delete_state();
            return;
        };
        let mode = Mode {
            width: m.width,
            height: m.height,
            hz: m.hz,
        };
        let current = self.current(&m.gdi);
        if m.width == 0 || Some(mode) != current {
            // The mode is gone (killed, reboot, put back by hand).
            let what = if m.width == 0 {
                "a scaling-only record"
            } else {
                "the mode a previous run set is gone"
            };
            let left = if m.scaling_back >= 0 {
                ": its NVIDIA scaling is still to put back"
            } else {
                ": nothing left to put back"
            };
            self.log(
                "recover-mode",
                &[
                    kv("display", &m.gdi),
                    kv("stateMode", (m.width != 0).then_some(mode)),
                    kv("current", current),
                    kv("scalingBack", m.scaling_back),
                    then(&format!("{what}{left}")),
                ],
            );
            // The scaling setting outlives it, and stays in the file (as a scaling-only record) until it is back, so
            // another crash before then still has it.
            self.stray_scaling = m.scaling_back;
            let stray = m.id.clone().unwrap_or_else(|| m.gdi.clone());
            if m.scaling_back >= 0 {
                self.write_state(&ModeState::scaling_only(&m.gdi, m.scaling_back, Some(&stray)));
            } else {
                self.delete_state();
            }
            self.stray_display = Some(stray);
            return;
        }
        // What it goes back to is the saved mode, unless our own temporary mode is what got saved before the crash:
        // then the mode recorded in the file, or the panel's native one.
        let saved = resolution::saved(&self.app.data, &m.gdi);
        let (back, back_why) = recovered_back(mode, saved, m.back(), self.read(&m.gdi));
        let id = m.id.clone().unwrap_or_else(|| self.display_id_of(&m.gdi));
        let area = (m.area_width > 0 && m.area_height > 0).then_some(Mode {
            width: m.area_width,
            height: m.area_height,
            hz: m.hz,
        });
        let mut r = Held::new(&m.gdi, &id, mode, back, area, "", m.scaling_back);
        r.centred = area.is_none() && centred(self.read(&m.gdi));
        self.res = Some(r);
        self.share();
        let outcome =
            "the desktop is still in the mode a previous run set: taken over (a running profiled game adopts it, otherwise it is put back)";
        self.log(
            "recover-mode",
            &[
                kv("display", &m.gdi),
                kv("ours", &self.ours()),
                kv("saved", saved),
                kv("recorded", m.back()),
                kv("back", back),
                kv("backFrom", back_why),
                kv("inOurMode", self.in_our_mode()),
                then(outcome),
            ],
        );
    }

    // ---- resolutions.txt ----

    pub(super) fn load_profiles(&mut self) {
        let file = self.app.data.dir.join("resolutions.txt");
        if !file.exists() {
            self.save_profiles();
        }
        // A file that is busy (being saved): the watcher fires again.
        let Some(lines) = games::read_list(&file, &self.app.guard) else {
            return;
        };
        let (mut profiles, mut stretches) = (BTreeMap::new(), BTreeMap::new());
        let mut labels = HashMap::new();
        for raw in &lines {
            let Some(line) = resolution::parse_profile(raw) else { continue };
            profiles.insert(line.name.clone(), line.mode);
            if let Some(own) = line.own {
                stretches.insert(line.name.clone(), own);
            }
            if !line.label.is_empty() {
                labels.insert(line.name, line.label);
            }
        }
        // A changed line gets its "doesn't exist" notice again.
        for (name, p) in &profiles {
            let same = self.profiles.get(name) == Some(p) && self.stretches.get(name) == stretches.get(name);
            if !same {
                self.notices.forget(name);
            }
        }
        (self.profiles, self.stretches, self.profile_labels) = (profiles, stretches, labels);
    }

    fn save_profiles(&mut self) {
        let file = self.app.data.dir.join("resolutions.txt");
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
        let lines = resolution::profile_file(old.as_deref(), &self.profiles, &self.stretches, &label_of);
        self.app.guard.save_lines(&file, &lines);
    }

    /// From the flyout: this game's resolution (None: off). Saved, and applied at once if the game runs.
    pub(super) fn set_profile(&mut self, name: &str, mode: Option<Mode>) {
        match mode {
            None => {
                self.profiles.remove(name);
                self.stretches.remove(name);
            }
            Some(mode) => {
                self.profiles.insert(name.to_string(), mode);
                if self.stretches.get(name).is_some_and(|own| !fits(*own, mode)) {
                    self.stretches.remove(name); // no longer inside the new area
                }
            }
        }
        self.notices.forget(name);
        self.save_profiles();
        self.forget_removed();
        self.rescan();
        self.reapply_profiles();
    }

    /// This game's own resolution, stretched over its competitive one (None: none). Saved and applied at once.
    pub(super) fn set_stretch(&mut self, name: &str, own: Option<Mode>) {
        if !self.profiles.contains_key(name) {
            return;
        }
        match own {
            None => self.stretches.remove(name),
            Some(own) => self.stretches.insert(name.to_string(), Mode { hz: 0, ..own }),
        };
        self.notices.forget(name);
        self.save_profiles();
        self.reapply_profiles();
    }

    /// Profiles changed while games run: a new or changed one applies at once, a removed one goes back.
    pub(super) fn reapply_profiles(&mut self) {
        if let Some(r) = &self.res {
            let keep = self.profiles.get(&r.game).is_some_and(|p| matches(r, *p, self.stretch_of(&r.game)));
            if !keep {
                let outcome =
                    "the profile behind our mode was removed or changed: putting the mode back, then applying what the lists say now";
                self.log("profiles-changed", &[kv("ours", &self.ours()), then(outcome)]);
                self.revert_resolution();
            }
        }
        let names: Vec<String> = self.running.iter().map(|r| r.name.clone()).collect();
        for name in names {
            if self.profiles.contains_key(&name) && self.apply_resolution(&name) && self.res_hinted.insert(name.clone()) {
                let hint = self.res_hint(&name);
                self.hint(&hint);
            }
        }
        self.update_tray();
    }

    // ---- following the game's window (Follow.cs) ----

    /// Once a second: the competitive resolution follows its game to the screen the game's window is on, put back on
    /// the old screen (scaling included), set on the new one. A game whose resolution couldn't be set where it was last
    /// tried gets another try on the screen it moved to.
    pub(super) fn follow_mode_screen(&mut self) {
        let window_of = |game: &str| self.window_of.iter().find(|(g, _)| g == game).and_then(|(_, on)| on.clone());
        let mut found = None; // the game, its window's screen, and where its mode is held (or was last tried)
        if !self.paused {
            match &self.res {
                Some(r) if !r.game.is_empty() => found = Some((r.game.clone(), window_of(&r.game), r.gdi.clone())),
                Some(_) => {}
                None => {
                    found = self.window_of.iter().find_map(|(game, on)| {
                        let on = on.as_ref()?;
                        let tried = self.mode_tried.get(game).filter(|tried| *tried != on)?;
                        Some((game.clone(), Some(on.clone()), tried.clone()))
                    })
                }
            }
        }
        let Some((game, Some(gdi), held)) = found.filter(|(_, on, held)| on.as_ref().is_some_and(|on| on != held)) else {
            (self.follow, self.follow_scans) = (None, 0);
            return;
        };
        let pair = (game.clone(), gdi.clone());
        if self.follow.as_ref() == Some(&pair) {
            self.follow_scans += 1;
        } else {
            (self.follow, self.follow_scans) = (Some(pair), 1);
        }
        let connected: Vec<String> = hdr::all(&self.app.data).into_iter().map(|d| d.gdi).collect();
        let verdict = resolution::move_mode(Some(&held), Some(&gdi), &connected, self.follow_scans, self.moves.count(&game));
        if verdict != Move::Go {
            let outcome = match verdict {
                Move::Wait => "the game's window is on another screen: the resolution follows if it is still there at the next look".to_string(),
                Move::Spent => format!(
                    "the game's window is on another screen, but the resolution already followed it {MOVES} times since the game started: staying"
                ),
                _ => "staying (that screen isn't connected)".to_string(),
            };
            self.app.log.periodic(
                &format!("mode-follow:{game}"),
                "mode-follow",
                &[
                    kv("game", &game),
                    kv("from", &held),
                    kv("windowOn", &gdi),
                    kv("ours", &self.ours()),
                    kv("moves", &format!("{}/{MOVES}", self.moves.count(&game))),
                    then(&outcome),
                ],
            );
            return;
        }
        self.moves.fail(&game);
        (self.follow, self.follow_scans) = (None, 0);
        let had = self.res.is_some();
        let outcome = if had {
            "the game's window is on another screen: putting the resolution back here, then setting it there"
        } else {
            "the game's window is on another screen than the one its resolution was last tried on: trying there"
        };
        self.log(
            "mode-follow",
            &[
                kv("game", &game),
                kv("from", &held),
                kv("to", &gdi),
                kv("ours", &self.ours()),
                kv("moves", &format!("{}/{MOVES}", self.moves.count(&game))),
                then(outcome),
            ],
        );
        if had {
            self.revert_resolution();
        }
        if self.leftover.as_ref().is_some_and(|l| l.gdi == held) {
            // Windows wouldn't put the old screen back. It stays remembered as ours; setting the mode on the other
            // screen now would drop that.
            self.mode_tried.insert(game.clone(), gdi.clone());
            let outcome = "NOT moved (the old screen couldn't be put back: it stays remembered as ours, nothing is set on the new one)";
            self.log(
                "mode-follow",
                &[kv("game", &game), kv("from", &held), kv("to", &gdi), then(outcome)],
            );
            self.update_tray();
            return;
        }
        let applied = self.apply_resolution(&game); // the window's screen is the remembered one by now: it goes there
        let outcome = if applied {
            "moved"
        } else if self.res.is_some() {
            "not switched there (see the apply line above)"
        } else {
            "NOT set on the new screen (see the apply line above): no competitive resolution is active"
        };
        self.log(
            "mode-follow",
            &[
                kv("game", &game),
                kv("from", &held),
                kv("to", &gdi),
                kv("ours", &self.ours()),
                then(outcome),
            ],
        );
        self.update_tray();
    }

    // ---- what the flyout shows ----

    /// Live.active: the competitive mode set right now.
    pub(super) fn active(&self) -> Option<crate::contract::ActiveMode> {
        let r = self.res.as_ref()?;
        Some(crate::contract::ActiveMode {
            display: r.gdi.clone(),
            mode: r.mode,
            area: r.area,
            back: r.back.unwrap_or_default(),
            scaling_taken: r.scaling_back >= 0,
            stretch_lost: self.stretch_lost(),
        })
    }

    /// The modes side of a display in the flyout.
    pub(super) fn display_modes(&self, d: &mut crate::contract::Display) {
        let data = &self.app.data;
        d.panel = self.read(&d.gdi).map(|p| Mode {
            width: p.target.0,
            height: p.target.1,
            hz: 0,
        });
        d.current = resolution::current(data, &d.gdi);
        d.inches = resolution::inches(data, &d.gdi);
        d.modes = resolution::modes(data, &d.gdi);
        d.nvidia = nvidia::scaling(data, &d.gdi) >= 0;
    }

    /// The display the competitive mode is on, as the flyout names its monitor.
    pub(super) fn res_display(&self) -> Option<Display> {
        let r = self.res.as_ref()?;
        hdr::all(&self.app.data).into_iter().find(|d| d.gdi == r.gdi)
    }

    /// The scaling setting this app still has to put back.
    pub(super) fn scaling_stray(&self) -> bool {
        self.stray_scaling >= 0
    }
}

/// Gives up a mode's stretch: the desktop goes to the plain area, 1:1 in the middle, at the same rate (or one Hz off
/// it). True if Windows took it; the mode is then a plain one. False: nothing was changed in it.
fn fall_back_to_area(app: &App, a: &mut Held, cds: &mut i32) -> bool {
    let Some(area) = a.area else { return false };
    let rates = resolution::rates(&app.data, &a.gdi, area.width, area.height);
    let hz = near(a.mode.hz, &rates);
    let game = a.game.as_str();
    if hz == 0 {
        let rates = if rates.is_empty() {
            "none".to_string()
        } else {
            resolution::join(&rates)
        };
        let outcome = format!("the plain area doesn't exist at {} Hz: not switched to", a.mode.hz);
        app.log.write(
            "fallback",
            &[
                kv("game", game),
                kv("display", &a.gdi),
                kv("area", area),
                kv("areaRates", &rates),
                then(&outcome),
            ],
        );
        return false;
    }
    let to = Mode { hz, ..area };
    *cds = resolution::apply(&app.data, &a.gdi, to);
    let ok = *cds == 0;
    let outcome = if ok {
        "the plain area is set, 1:1, without the stretch"
    } else {
        "FAILED (Windows refused the plain area too)"
    };
    app.log.write(
        "fallback",
        &[
            kv("game", game),
            kv("display", &a.gdi),
            kv("from", &ours_text(Some(a))),
            kv("to", &format!("{}x{}@{hz}", area.width, area.height)),
            kv("cds", &cds_name(*cds)),
            kv("now", resolution::current(&app.data, &a.gdi)),
            then(outcome),
        ],
    );
    if !ok {
        return false;
    }
    a.fell_back = Some(a.mode);
    (a.mode, a.area, a.unverified) = (to, None, false);
    true
}
