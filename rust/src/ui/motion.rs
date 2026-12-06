//! Motion for the flyout: damped springs instead of fixed-length eases, so a target that changes half-way (a hover
//! that leaves, a card that grows again) just bends the movement instead of restarting it. A spring is stepped by
//! the time a frame really took, handed in by whoever drives the frames; nothing here has a clock or a thread.

use std::cell::Cell;

thread_local! {
    /// Windows' "Animation effects" setting is off: everything snaps. The flyout's own thread sets it when it opens.
    static REDUCED: Cell<bool> = const { Cell::new(false) };
}

pub fn reduced() -> bool {
    REDUCED.get()
}

pub fn set_reduced(on: bool) {
    REDUCED.set(on);
}

/// A damped spring (mass 1), stepped by real elapsed time.
#[derive(Clone, Debug)]
pub struct Spring {
    pub value: f64,
    pub velocity: f64,
    pub target: f64,
    pub stiffness: f64,
    pub damping: f64,
    rest: f64, // closer to the target than this, and slow: it stops
}

impl Spring {
    pub fn new(stiffness: f64, damping: f64, value: f64, rest: f64) -> Spring {
        Spring {
            value,
            velocity: 0.0,
            target: value,
            stiffness,
            damping,
            rest,
        }
    }

    pub fn moving(&self) -> bool {
        self.value != self.target || self.velocity != 0.0
    }

    /// A new target. With Windows animations switched off it is simply there.
    pub fn to(&mut self, target: f64) {
        self.target = target;
        if reduced() {
            self.snap(target);
        }
    }

    pub fn snap(&mut self, value: f64) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    /// Advances by dt seconds. True while it is still moving.
    pub fn step(&mut self, mut dt: f64) -> bool {
        // Why: a frame time that is not a number of seconds would never count down to zero below.
        if !self.moving() || !dt.is_finite() {
            return self.moving();
        }
        // Semi-implicit Euler in steps of 4 ms at most: stable for every spring used here.
        while dt > 0.0 {
            let h = dt.min(0.004);
            self.velocity += (self.stiffness * (self.target - self.value) - self.damping * self.velocity) * h;
            self.value += self.velocity * h;
            dt -= h;
        }
        if (self.target - self.value).abs() < self.rest && self.velocity.abs() < self.rest * 20.0 {
            self.snap(self.target);
        }
        self.moving()
    }
}

// The feel, in one place. Damping 2·√stiffness is critical: as fast as it goes without overshoot.

/// A shape that changes size (a card, a button, a character's width): a little bounce (damping ratio 0.68, ~5 %
/// overshoot, ~0.36 s).
pub fn shape(v: f64, rest: f64) -> Spring {
    Spring::new(260.0, 22.0, v, rest)
}

/// Opacity, 0…1 (~0.25 s).
pub fn fade(v: f64) -> Spring {
    Spring::new(300.0, 35.0, v, 0.004)
}

/// Hover and press crossfades, 0…1 (~0.15 s).
pub fn control(v: f64) -> Spring {
    Spring::new(1600.0, 80.0, v, 0.004)
}

/// A switch's thumb and track, 0…1 (~0.22 s).
pub fn thumb(v: f64) -> Spring {
    Spring::new(700.0, 53.0, v, 0.004)
}

/// The flyout sliding in, 0…1 (~0.28 s); `closing` makes the same spring leave faster (~0.2 s).
pub fn open(v: f64) -> Spring {
    Spring::new(420.0, 41.0, v, 0.002)
}

pub fn closing(s: &mut Spring) {
    (s.stiffness, s.damping) = (800.0, 57.0);
}

pub fn opening(s: &mut Spring) {
    (s.stiffness, s.damping) = (420.0, 41.0);
}

/// A character rolling in or out of changing text, in lines (damping ratio 0.88, a hint of overshoot, ~0.3 s).
pub fn roll(v: f64) -> Spring {
    Spring::new(520.0, 40.0, v, 0.004)
}

/// The list's scroll position, in pixels (~0.26 s).
pub fn scroll(v: f64) -> Spring {
    Spring::new(500.0, 45.0, v, 0.4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop::for_all;

    /// Steps until it rests, like the motion driver does, for at most 5 s.
    fn settle(s: &mut Spring) -> f64 {
        let mut t = 0.0;
        while s.step(1.0 / 120.0) && t < 5.0 {
            t += 1.0 / 120.0;
        }
        t
    }

    #[test]
    fn spring_rests_on_target() {
        for mut s in [shape(0.0, 0.1), fade(0.0), control(0.0), thumb(0.0), open(0.0), roll(0.0)] {
            s.to(1.0);
            let t = settle(&mut s);
            assert!(t < 2.0, "settles within 2 s");
            assert_eq!(1.0, s.value, "rests exactly on the target");
            assert!(!s.moving(), "stops moving");
        }
    }

    #[test]
    fn spring_overshoot_stays_small() {
        let mut s = shape(0.0, 0.001);
        s.to(1.0);
        let mut peak: f64 = 0.0;
        for _ in 0..600 {
            if !s.step(1.0 / 240.0) {
                break;
            }
            peak = peak.max(s.value);
        }
        assert!(peak > 1.0 && peak < 1.1, "a shape overshoots a little (got {peak})");
    }

    #[test]
    fn with_animations_off_a_spring_is_simply_there() {
        set_reduced(true);
        let mut s = open(0.0);
        s.to(1.0);
        assert!(s.value == 1.0 && !s.moving() && !s.step(1.0 / 60.0), "no movement at all");
        set_reduced(false);
        s.to(0.0);
        assert!(s.moving() && s.value == 1.0, "switched on again: it moves");
        let mut leaving = s.clone();
        closing(&mut leaving);
        let (slow, fast) = (settle(&mut s), settle(&mut leaving));
        assert!(fast < slow, "closing leaves faster: {fast} s against {slow} s");
        opening(&mut leaving);
        assert_eq!((420.0, 41.0), (leaving.stiffness, leaving.damping), "and opens as before");
    }

    #[test]
    fn a_frame_time_that_is_no_number_moves_nothing() {
        let mut s = thumb(0.0);
        s.to(1.0);
        assert!(s.step(f64::NAN) && s.step(f64::INFINITY) && s.step(-1.0), "still to move");
        assert_eq!((0.0, 0.0), (s.value, s.velocity), "and nothing moved");
    }

    const NAMES: [&str; 10] = [
        "Shape 0.1",
        "Shape 0.5",
        "Shape 0.001",
        "Fade",
        "Control",
        "Thumb",
        "Open",
        "Closing",
        "Roll",
        "Scroll",
    ];

    fn spring(kind: usize, v: f64) -> Spring {
        match kind {
            0 => shape(v, 0.1),
            1 => shape(v, 0.5),
            2 => shape(v, 0.001),
            3 => fade(v),
            4 => control(v),
            5 => thumb(v),
            6 => open(v),
            7 => {
                let mut s = open(v);
                closing(&mut s);
                s
            }
            8 => roll(v),
            _ => scroll(v),
        }
    }

    /// Steps at 120 a second until it rests; false if it still moves after this many seconds.
    fn settles(s: &mut Spring, seconds: u32) -> bool {
        (0..seconds * 120).any(|_| !s.step(1.0 / 120.0))
    }

    // Everything that moves is a damped spring stepped by the time a frame really took (5759316). Whatever the
    // frames are – none at all, a long stall, a target that changes on the way – a spring never leaves the
    // numbers, never runs away, and comes to rest exactly on its target, where it stops asking for frames.
    #[test]
    fn prop_ui_spring_always_comes_to_rest() {
        for_all(
            "every spring, stepped by any frame times and sent to any targets on the way, stays finite and rests exactly on its last target within 5 s",
            0,
            |g| {
                let kind = g.int(0, NAMES.len() as i64 - 1) as usize;
                let any = g.double(-5000.0, 5000.0);
                let start = g.pick(&[0.0, 1.0, any]);
                let steps = g.list(1, 30, |x| {
                    let dt = x.pick(&[0.0, 0.0001, 1.0 / 240.0, 1.0 / 120.0, 1.0 / 60.0, 0.0333, 0.05, 0.05, 0.4, 3.0]);
                    let target = if x.one_in(3) {
                        let any = x.double(-5000.0, 5000.0);
                        x.pick(&[0.0, 1.0, any])
                    } else {
                        f64::NAN
                    };
                    (dt, target)
                });
                (NAMES[kind], kind, start, steps)
            },
            |(_, kind, start, steps)| {
                let start = *start;
                let mut s = spring(*kind, start);
                if s.moving() || s.step(1.0 / 60.0) || s.value != start {
                    return Some("moves before it has anywhere to go".to_string());
                }
                let (mut target, mut reach) = (start, start.abs());
                for (i, &(dt, to)) in steps.iter().enumerate() {
                    let to = if i == 0 && to.is_nan() { start + 1.0 } else { to };
                    if !to.is_nan() {
                        s.to(to);
                        target = to;
                        reach = reach.max(target.abs());
                    }
                    let moving = s.step(dt);
                    if !s.value.is_finite() || !s.velocity.is_finite() {
                        return Some(format!("value {}, velocity {}", s.value, s.velocity));
                    }
                    if moving != s.moving() {
                        return Some(format!("Step said {moving} and Moving {}", s.moving()));
                    }
                    if !moving && s.value != target {
                        return Some(format!("stopped at {}, not on {target}", s.value));
                    }
                    // It may overshoot, a little; it never flies off.
                    if s.value.abs() > 3.0 * reach + 10.0 {
                        return Some(format!("ran away to {}", s.value));
                    }
                }
                if !settles(&mut s, 5) {
                    return Some(format!("still moving after 5 s, at {} for {target}", s.value));
                }
                if s.value != target || s.velocity != 0.0 || s.moving() {
                    return Some(format!("rests at {}, velocity {}, not on {target}", s.value, s.velocity));
                }
                (s.step(0.05) || s.value != target).then(|| "moves again by itself".to_string())
            },
        );
    }

    // The same bounds as the check above, for frames of one length each: a 1000 Hz mouse-driven redraw, a 240 Hz
    // monitor, a 10 fps remote desktop. The frame's length must not change where a spring ends or let it fly off.
    #[test]
    fn every_named_spring_reaches_its_target_at_frame_times_from_1_ms_to_100_ms() {
        for_all(
            "every named spring, from any start to any target, at frames of 1 ms to 100 ms, stays finite and within bounds and rests exactly on its target within 5 s",
            0,
            |g| {
                let kind = g.int(0, NAMES.len() as i64 - 1) as usize;
                let (start, target) = (g.double(-5000.0, 5000.0), g.double(-5000.0, 5000.0));
                let frames = g.list(1, 8, |x| x.double(0.001, 0.1));
                (NAMES[kind], kind, start, target, frames)
            },
            |(_, kind, start, target, frames)| {
                let (start, target) = (*start, *target);
                let mut s = spring(*kind, start);
                s.to(target);
                let reach = start.abs().max(target.abs());
                let (mut t, mut i) = (0.0, 0);
                while s.moving() {
                    if t > 5.0 {
                        return Some(format!("still moving after 5 s, at {} for {target}", s.value));
                    }
                    let dt = frames[i % frames.len()];
                    let moving = s.step(dt);
                    (t, i) = (t + dt, i + 1);
                    if !s.value.is_finite() || !s.velocity.is_finite() {
                        return Some(format!("value {}, velocity {}", s.value, s.velocity));
                    }
                    if moving != s.moving() {
                        return Some(format!("Step said {moving} and Moving {}", s.moving()));
                    }
                    if s.value.abs() > 3.0 * reach + 10.0 {
                        return Some(format!("ran away to {}", s.value));
                    }
                    // Past its target by no more than a spring overshoots: the bounciest (Shape) by about 5 %.
                    let (travel, past) = ((target - start).abs(), (s.value - target) * (target - start).signum());
                    if past > 0.1 * travel + 1e-9 {
                        return Some(format!("{past} past its target, of {travel} to travel"));
                    }
                }
                if s.value != target || s.velocity != 0.0 {
                    return Some(format!("rests at {}, velocity {}, not on {target}", s.value, s.velocity));
                }
                (s.step(0.05) || s.value != target).then(|| "moves again by itself".to_string())
            },
        );
    }
}
