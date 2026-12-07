//! Text that changes in place – a status, a count, a countdown, a button going busy – rolls to its new value one
//! character at a time: what changed slides out while the new character slides in, each a moment after the one
//! before it. Whatever stays the same stays put, so "SDR in 3s" → "SDR in 2s" moves only the digit. New text comes
//! in from below and leaves upwards; a number that counts down turns the other way, like a counter.
//!
//! This only does the motion: where each character is, how visible, how far it is smeared along its way, and how
//! wide the whole text is right now (a pill around it can follow that). The drawing is the caller's, and so is the
//! measuring: `snap` and `set` are handed the advance width of one character, in pixels.
//!
//! With Windows' "Animation effects" off it simply shows the new text (the springs snap, see `Spring::to`).

use super::motion::{self, Spring};

struct Slot {
    from: Option<char>, // None: nothing there before (the text grew)
    to: Option<char>,   // None: nothing there after
    w_from: f32,
    w_to: f32,
    w: Spring,           // the slot's width, from the old character's to the new one's
    roll_in: Spring,     // in lines: the new character ±1 → 0
    out: Option<Spring>, // the old one 0 → ∓1 (None: unchanged)
    start: f64,          // seconds after `set` when it starts to move
    dir: i32,            // 1: in from below, out upwards; -1: the other way
    started: bool,
}

const STAGGER: f64 = 0.026; // between one changed character and the next
const TRAVEL: f32 = 0.8; // how far a character moves, in lines

#[derive(Default)]
pub struct RollText {
    slots: Vec<Slot>,
    clock: f64,
    text: String,
    /// For owners that keep them by key across a rebuild: still in use.
    pub seen: bool,
}

// A character's advance. Why a string: text is measured as strings, and a character outside the BMP is one.
fn advance(measure: &dyn Fn(&str) -> f32, ch: Option<char>) -> f32 {
    ch.map_or(0.0, |c| measure(c.encode_utf8(&mut [0; 4])))
}

fn fresh(measure: &dyn Fn(&str) -> f32, ch: char) -> Slot {
    let w = advance(measure, Some(ch));
    Slot {
        from: Some(ch),
        to: Some(ch),
        w_from: w,
        w_to: w,
        w: motion::shape(f64::from(w), 0.1),
        roll_in: motion::roll(0.0),
        out: None,
        start: 0.0,
        dir: 0,
        started: true,
    }
}

/// The number these characters spell, if they are 1 to 15 digits.
fn number(chars: &[char]) -> Option<i64> {
    if chars.is_empty() || chars.len() > 15 {
        return None;
    }
    chars.iter().try_fold(0, |v, c| c.to_digit(10).map(|d| v * 10 + i64::from(d)))
}

impl RollText {
    #[cfg(test)] // what the checks look at; the window draws the characters
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Shows this text at once, without rolling.
    pub fn snap(&mut self, text: &str, measure: &dyn Fn(&str) -> f32) {
        self.text = text.to_string();
        self.slots = text.chars().map(|ch| fresh(measure, ch)).collect();
    }

    /// Rolls to this text. The same text again does nothing, so it is safe to call on every rebuild.
    pub fn set(&mut self, text: &str, measure: &dyn Fn(&str) -> f32) {
        if text == self.text {
            return;
        }
        if motion::reduced() || self.slots.is_empty() {
            return self.snap(text, measure);
        }
        // Why chars: a character outside the BMP (two units in the C# string) is one character on screen.
        let (a, b): (Vec<char>, Vec<char>) = (self.text.chars().collect(), text.chars().collect());
        self.text = text.to_string();

        // What both share at the start and at the end stays; the middle rolls, character by character.
        let p = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
        let s = a[p..].iter().rev().zip(b[p..].iter().rev()).take_while(|(x, y)| x == y).count();
        let (ma, mb) = (&a[p..a.len() - s], &b[p..b.len() - s]);
        let n = ma.len().max(mb.len());

        // Numbers line up from the right, like a counter, and turn downwards when they count down.
        let numbers = number(ma).zip(number(mb));
        let dir = if numbers.is_some_and(|(na, nb)| nb < na) { -1 } else { 1 };
        let (pad_a, pad_b) = if numbers.is_some() { (n - ma.len(), n - mb.len()) } else { (0, 0) };

        // The slots of the characters on screen now: one per character of the old text, in its order. An unchanged
        // character keeps its slot, so one still rolling in from the last change finishes its way.
        let mut old = std::mem::take(&mut self.slots).into_iter().filter(|sl| sl.to.is_some());
        let mut slots: Vec<Slot> = old.by_ref().take(p).collect();
        for i in 0..n {
            let from = i.checked_sub(pad_a).and_then(|k| ma.get(k)).copied();
            let to = i.checked_sub(pad_b).and_then(|k| mb.get(k)).copied();
            if let (true, Some(ch)) = (from == to, to) {
                slots.push(fresh(measure, ch));
                continue;
            }
            let (w_from, w_to) = (advance(measure, from), advance(measure, to));
            slots.push(Slot {
                from,
                to,
                w_from,
                w_to,
                w: motion::shape(f64::from(w_from), 0.1),
                roll_in: motion::roll(f64::from(dir)),
                out: Some(motion::roll(0.0)),
                start: self.clock + i as f64 * STAGGER,
                dir,
                started: false,
            });
        }
        slots.extend(old.skip(ma.len()));
        self.slots = slots;
    }

    /// One frame. True while something still moves or waits for its turn.
    pub fn step(&mut self, dt: f64) -> bool {
        self.clock += dt;
        let mut moving = false;
        for sl in &mut self.slots {
            if !sl.started {
                if self.clock < sl.start {
                    moving = true;
                    continue;
                }
                sl.started = true;
                sl.w.to(f64::from(sl.w_to));
                sl.roll_in.to(0.0);
                if let Some(out) = &mut sl.out {
                    out.to(f64::from(-sl.dir));
                }
            }
            moving |= sl.w.step(dt) | sl.roll_in.step(dt);
            if let Some(out) = &mut sl.out {
                moving |= out.step(dt);
            }
        }
        moving
    }

    pub fn moving(&self) -> bool {
        self.slots
            .iter()
            .any(|sl| !sl.started || sl.w.moving() || sl.roll_in.moving() || sl.out.as_ref().is_some_and(Spring::moving))
    }

    /// How wide it is right now, while the characters change.
    pub fn width(&self) -> f32 {
        self.slots.iter().map(|sl| sl.w.value as f32).sum()
    }

    /// How wide it will be once it has rolled.
    #[cfg(test)]
    pub fn target_width(&self) -> f32 {
        self.slots.iter().map(|sl| sl.w_to).sum()
    }

    /// Hands every visible character to glyph, the text's left edge at x and its line from y to y + line_h. glyph
    /// draws one character with its left edge at x and its line's top at y; alpha 0…1; smear: where its trailing
    /// copy goes, in pixels (the motion blur: a second, fainter copy that trails a moving character).
    pub fn draw(&self, mut x: f32, y: f32, line_h: f32, glyph: &mut dyn FnMut(char, f32, f32, f64, f32)) {
        let mut put = |ch: char, gw: f32, x: f32, w: f32, at: &Spring| {
            let alpha = (1.0 - at.value.abs() * 1.4).max(0.0);
            if alpha <= 0.01 {
                return;
            }
            let smear = (-at.velocity * f64::from(line_h) * f64::from(TRAVEL) * 0.012).clamp(-4.0, 4.0) as f32;
            let smear = if smear.abs() < 0.4 { 0.0 } else { smear };
            glyph(ch, x + (w - gw) / 2.0, y + at.value as f32 * line_h * TRAVEL, alpha, smear);
        };
        for sl in &self.slots {
            let w = sl.w.value as f32;
            if let Some(ch) = sl.to {
                put(ch, sl.w_to, x, w, &sl.roll_in);
            }
            if let (Some(out), Some(ch)) = (&sl.out, sl.from) {
                put(ch, sl.w_from, x, w, out);
            }
            x += w;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop::{for_all, Gen};

    fn ten(ch: &str) -> f32 {
        match ch {
            "" => 0.0,
            "W" => 20.0,
            _ => 10.0,
        }
    }

    /// Every character drawn this frame: (character, alpha).
    fn drawn(r: &RollText) -> Vec<(char, f64)> {
        let mut list = Vec::new();
        r.draw(0.0, 0.0, 20.0, &mut |ch, _, _, alpha, _| list.push((ch, alpha)));
        list
    }

    fn drawn_text(r: &RollText) -> String {
        drawn(r).iter().map(|d| d.0).collect()
    }

    /// Steps until it rests, like the motion driver does, for at most 5 s.
    fn settle(r: &mut RollText) {
        let mut t = 0.0;
        while r.step(1.0 / 120.0) && t < 5.0 {
            t += 1.0 / 120.0;
        }
    }

    #[test]
    fn roll_snap_shows_text() {
        let mut r = RollText::default();
        r.snap("SDR in 3s", &ten);
        assert_eq!("SDR in 3s", r.text(), "text");
        assert_eq!(90.0, r.width(), "width: nine characters");
        assert!(!r.moving(), "nothing moves after a snap");
        assert_eq!("SDR in 3s", drawn_text(&r), "draws every character once");
    }

    #[test]
    fn roll_keeps_what_stays_the_same() {
        let mut r = RollText::default();
        r.snap("SDR in 3s", &ten);
        r.set("SDR in 2s", &ten);
        assert!(r.moving(), "starts moving");
        r.step(0.05);
        let drawn_now = drawn(&r);
        // The unchanged characters are drawn at full strength; only the digit has an old and a new copy.
        assert_eq!(10, drawn_now.len(), "nine characters plus the outgoing digit");
        assert!(
            drawn_now.iter().filter(|d| d.0 != '3' && d.0 != '2').all(|d| d.1 == 1.0),
            "unchanged characters stay put"
        );
        settle(&mut r);
        assert!(!r.moving(), "comes to rest");
        assert_eq!("SDR in 2s", drawn_text(&r), "ends on the new text");
    }

    #[test]
    fn roll_width_follows_text() {
        let mut r = RollText::default();
        r.snap("Downloading", &ten);
        r.set("Verifying", &ten);
        assert_eq!(90.0, r.target_width(), "target width is the new text's");
        assert!(r.width() > r.target_width(), "the current width starts at the old text's");
        settle(&mut r);
        assert!((90.0 - r.width()).abs() <= 0.2, "width once settled");
    }

    #[test]
    fn roll_same_text_does_nothing() {
        let mut r = RollText::default();
        r.snap("On", &ten);
        r.set("On", &ten);
        assert!(!r.moving(), "the same text again does not roll");
    }

    #[test]
    fn roll_from_empty_snaps() {
        let mut r = RollText::default();
        r.set("Off", &ten);
        assert!(!r.moving(), "the first text just shows");
        assert_eq!("Off", r.text(), "text");
    }

    #[test]
    fn roll_change_mid_roll() {
        let mut r = RollText::default();
        r.snap("3", &ten);
        r.set("2", &ten);
        r.step(0.03);
        r.set("1", &ten);
        settle(&mut r);
        assert_eq!("1", drawn_text(&r), "a change during a roll ends on the latest text");
    }

    #[test]
    fn roll_surrogate_pair_is_one_character() {
        let mut r = RollText::default();
        r.snap("a\u{1F3AE}b", &ten);
        assert_eq!(3, drawn(&r).len(), "a surrogate pair is drawn as one character");
    }

    #[test]
    fn a_number_counting_down_turns_the_other_way_and_lines_up_from_the_right() {
        /// Where the incoming copy of this character is, in pixels from its line's top.
        fn y_of(r: &RollText, ch: char) -> f32 {
            let mut found = f32::NAN;
            r.draw(0.0, 0.0, 20.0, &mut |c, _, y, _, _| {
                if c == ch {
                    found = y;
                }
            });
            found
        }
        let mut r = RollText::default();
        r.snap("in 3s", &ten);
        r.set("in 2s", &ten);
        r.step(0.08);
        assert!(y_of(&r, '2') < 0.0, "counting down: the new digit comes in from above");
        r.snap("in 2s", &ten);
        r.set("in 3s", &ten);
        r.step(0.08);
        assert!(y_of(&r, '3') > 0.0, "counting up: from below");
        r.snap("10s", &ten);
        r.set("9s", &ten);
        r.step(0.001);
        let still: String = drawn(&r).iter().filter(|d| d.1 == 1.0).map(|d| d.0).collect();
        assert_eq!(
            "0s", still,
            "10 → 9: the 1 leaves first, the 0 waits for its turn to become the 9, the s stays"
        );
        settle(&mut r);
        assert_eq!(
            ("9s", 20.0),
            (drawn_text(&r).as_str(), r.width()),
            "and it ends two characters wide"
        );
    }

    #[test]
    fn with_animations_off_new_text_simply_shows() {
        motion::set_reduced(true);
        let mut r = RollText::default();
        r.snap("Downloading", &ten);
        r.set("Verifying", &ten);
        assert!(!r.moving() && r.width() == 90.0 && drawn_text(&r) == "Verifying", "no roll");
        motion::set_reduced(false);
    }

    // ---- the property checks ----

    const UNITS: [&str; 23] = [
        "a",
        "b",
        "i",
        "W",
        "S",
        "D",
        "R",
        " ",
        " ",
        "s",
        "0",
        "1",
        "2",
        "3",
        "9",
        "0",
        "1",
        "2",
        "·",
        "é",
        "…",
        "\u{1F3AE}",
        "\u{1F600}",
    ];

    /// A character's made-up advance: by its code alone (its UTF-16 units, as the C# checks add them up), wide and
    /// narrow ones mixed. Nothing is measured.
    fn made_up(ch: &str) -> f32 {
        if ch.is_empty() {
            return 0.0;
        }
        let sum: u32 = ch.encode_utf16().map(u32::from).sum();
        (5 + 2 * (sum % 9)) as f32
    }

    fn advance_of(ch: char) -> f32 {
        made_up(ch.encode_utf8(&mut [0; 4]))
    }

    fn text_width(s: &str) -> f32 {
        s.chars().map(advance_of).sum()
    }

    fn roll_string(g: &mut Gen, min: i64, max: i64) -> String {
        g.list(min, max, |x| x.pick(&UNITS)).concat()
    }

    /// A text to roll to from this one: often the same but for its middle or a number in it, as a status changes.
    fn roll_next(g: &mut Gen, from: &str) -> String {
        let a: Vec<char> = from.chars().collect();
        if a.is_empty() || g.one_in(3) {
            return roll_string(g, 0, 12);
        }
        let p = g.int(0, a.len() as i64) as usize;
        let s = g.int(0, (a.len() - p) as i64) as usize;
        let middle = if g.bool() {
            g.int(0, 1200).to_string()
        } else {
            roll_string(g, 0, 5)
        };
        a[..p].iter().collect::<String>() + &middle + &a[a.len() - s..].iter().collect::<String>()
    }

    #[derive(Debug, Clone, Copy)]
    struct Glyph {
        ch: char,
        x: f32,
        y: f32,
        alpha: f64,
    }

    /// Every character drawn this frame, the text's left edge at 0 and its line 20 px high.
    fn frame(r: &RollText) -> Vec<Glyph> {
        let mut list = Vec::new();
        r.draw(0.0, 0.0, 20.0, &mut |ch, x, y, alpha, _| list.push(Glyph { ch, x, y, alpha }));
        list
    }

    /// What a frame at rest must be: each character of the text once, in its place, fully visible.
    fn at_rest(r: &RollText, text: &str) -> Option<String> {
        if r.moving() {
            return Some("still moving".to_string());
        }
        if r.text() != text {
            return Some(format!("its text is {:?}", r.text()));
        }
        let drawn = frame(r);
        if !drawn.iter().map(|d| d.ch).eq(text.chars()) {
            return Some(format!("draws {:?}", drawn.iter().map(|d| d.ch).collect::<String>()));
        }
        let mut x = 0.0;
        for d in &drawn {
            if d.alpha != 1.0 {
                return Some(format!("{:?} is drawn at alpha {}", d.ch, d.alpha));
            }
            if (d.x - x).abs() > 0.01 || d.y.abs() > 0.01 {
                return Some(format!("{:?} is drawn at {}, {}, not {x}, 0", d.ch, d.x, d.y));
            }
            x += advance_of(d.ch);
        }
        ((r.width() - x).abs() > 0.01 || (r.target_width() - x).abs() > 0.01)
            .then(|| format!("its width is {} (target {}), not {x}", r.width(), r.target_width()))
    }

    /// Steps at 120 a second until it rests; false if it still moves after this many seconds.
    fn settles(r: &mut RollText, seconds: u32) -> bool {
        (0..seconds * 120).any(|_| !r.step(1.0 / 120.0))
    }

    #[derive(Debug)]
    struct Case {
        from: String,
        to: Vec<String>,
        steps: Vec<Vec<f64>>, // the frames after each change
    }

    fn case(g: &mut Gen, changes: i64) -> Case {
        let mut c = Case {
            from: roll_string(g, 0, 12),
            to: Vec::new(),
            steps: Vec::new(),
        };
        let mut at = c.from.clone();
        for _ in 0..changes {
            at = roll_next(g, &at);
            c.to.push(at.clone());
            c.steps
                .push(g.list(0, 14, |x| x.pick(&[0.0, 1.0 / 240.0, 1.0 / 120.0, 1.0 / 60.0, 1.0 / 60.0, 0.05])));
        }
        c
    }

    // Text that changes rolls to its new value (089fe93). Whatever it rolls from and to, and however many times it
    // changes on the way, it comes to rest soon, on the latest text: every character once, in place, fully visible.
    #[test]
    fn prop_ui_roll_ends_on_the_latest_text() {
        for_all(
            "text that changes any number of times, at any moments of a roll, comes to rest within 3 s on the latest text, each character drawn once in its place",
            0,
            |g| {
                let changes = g.int(1, 5);
                case(g, changes)
            },
            |c| {
                let mut r = RollText::default();
                r.snap(&c.from, &made_up);
                if let Some(rest) = at_rest(&r, &c.from) {
                    return Some(format!("after Snap: {rest}"));
                }
                for (to, steps) in c.to.iter().zip(&c.steps) {
                    r.set(to, &made_up);
                    if r.text() != to {
                        return Some(format!("after Set its text is {:?}", r.text()));
                    }
                    if (r.target_width() - text_width(to)).abs() > 0.01 {
                        return Some(format!("heading for a width of {}, not {}", r.target_width(), text_width(to)));
                    }
                    for &dt in steps {
                        let moving = r.step(dt);
                        if moving != r.moving() {
                            return Some(format!("Step said {moving} and Moving {}", r.moving()));
                        }
                        if !r.width().is_finite() {
                            return Some(format!("its width is {}", r.width()));
                        }
                    }
                }
                if !settles(&mut r, 3) {
                    return Some("still rolling 3 s after the last change".to_string());
                }
                if let Some(rest) = at_rest(&r, c.to.last()?) {
                    return Some(format!("at rest: {rest}"));
                }
                r.step(1.0 / 120.0).then(|| "moves again by itself".to_string())
            },
        );
    }

    // The update pill (and the island's) took its width from the new text at once, so the characters still rolling
    // out were cut off by it. The roll's own width is what a pill follows: it starts at the old text's, never
    // jumps, never gives up the room of what stays the same, and every character drawn in a frame lies around a
    // place within it (4a7899c).
    #[test]
    fn prop_ui_roll_width_holds_what_is_drawn() {
        for_all(
            "through a roll between any two texts the width goes from the old text's to the new one's without a jump, and every character is drawn around a place inside it",
            0,
            |g| case(g, 1),
            |c| {
                let mut r = RollText::default();
                r.snap(&c.from, &made_up);
                let (was, will) = (text_width(&c.from), text_width(&c.to[0]));
                r.set(&c.to[0], &made_up);
                if c.from.is_empty() {
                    return at_rest(&r, &c.to[0]); // the first text just shows: nothing to roll from
                }
                if (r.width() - was).abs() > 0.01 {
                    return Some(format!(
                        "right after the change its width is {}, the old text's is {was}",
                        r.width()
                    ));
                }
                if (r.target_width() - will).abs() > 0.01 {
                    return Some(format!("it heads for {}, the new text's width is {will}", r.target_width()));
                }
                // What the two texts share at the start and at the end keeps its room; the middle's characters
                // change one after another, each slot from its old width to its new one, so the width lies
                // between the kept part alone and the kept part with both middles – and the slots' springs
                // overshoot by about 5 % of what each has to travel (motion::shape).
                let (a, b): (Vec<char>, Vec<char>) = (c.from.chars().collect(), c.to[0].chars().collect());
                let p = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
                let s = a[p..].iter().rev().zip(b[p..].iter().rev()).take_while(|(x, y)| x == y).count();
                let kept: f32 = a[..p].iter().chain(&a[a.len() - s..]).map(|&ch| advance_of(ch)).sum();
                let change = was - kept + will - kept;
                let (lo, hi, slack) = (kept, kept + change, 0.08 * change + 0.5);
                let mut before = r.width();
                for n in 1..=480 {
                    let moving = r.step(1.0 / 120.0);
                    let w = r.width();
                    if w < lo - slack || w > hi + slack {
                        return Some(format!("frame {n}: its width is {w}, outside {lo}…{hi}"));
                    }
                    if (w - before).abs() > 0.1 * change + 0.5 {
                        return Some(format!("frame {n}: its width jumps from {before} to {w}"));
                    }
                    before = w;
                    for d in frame(&r) {
                        if d.alpha <= 0.0 || d.alpha > 1.0 {
                            return Some(format!("frame {n}: {:?} at alpha {}", d.ch, d.alpha));
                        }
                        let half = advance_of(d.ch) / 2.0;
                        let centre = d.x + half;
                        // A character sits centred on its slot, and a slot still opening or closing is narrower
                        // than its character: so it is the character's middle that stays inside, and an edge
                        // sticks out by half the character at most (the pill's padding is for that).
                        if centre < -1.0 || centre > w + 1.0 {
                            return Some(format!(
                                "frame {n}: {:?} is drawn around {centre}, outside the text's width {w}",
                                d.ch
                            ));
                        }
                        if d.x < -half - 1.0 || d.x + 2.0 * half > w + half + 1.0 {
                            return Some(format!(
                                "frame {n}: {:?} from {} to {} leaves the width {w}",
                                d.ch,
                                d.x,
                                d.x + 2.0 * half
                            ));
                        }
                    }
                    if !moving {
                        return at_rest(&r, &c.to[0]);
                    }
                }
                Some("still rolling after 4 s".to_string())
            },
        );
    }

    // Rebuilding the flyout sets every text again, mostly to what it already shows: that must change nothing – not
    // start a roll at rest, and not disturb one under way (089fe93).
    #[test]
    fn prop_ui_roll_same_text_changes_nothing() {
        for_all(
            "setting the text it already has changes nothing, at rest or at any moment of a roll",
            0,
            |g| {
                let changes = g.int(0, 3);
                case(g, changes)
            },
            |c| {
                let mut r = RollText::default();
                r.snap(&c.from, &made_up);
                r.set(&c.from, &made_up);
                if r.moving() {
                    return Some("at rest, the same text started a roll".to_string());
                }
                for (to, steps) in c.to.iter().zip(&c.steps) {
                    r.set(to, &made_up);
                    for &dt in steps {
                        r.step(dt);
                        let (w, moving, drawn) = (r.width(), r.moving(), frame(&r));
                        r.set(to, &made_up);
                        let after = frame(&r);
                        if (r.width() - w).abs() > 0.001 || r.moving() != moving {
                            return Some(format!("the same text again changed the width from {w} to {}", r.width()));
                        }
                        if after.len() != drawn.len() {
                            return Some(format!(
                                "the same text again changed what is drawn: {} characters, then {}",
                                drawn.len(),
                                after.len()
                            ));
                        }
                        for (was, is) in drawn.iter().zip(&after) {
                            if (was.ch, was.x, was.y, was.alpha) != (is.ch, is.x, is.y, is.alpha) {
                                return Some(format!("the same text again moved {:?}", was.ch));
                            }
                        }
                    }
                }
                None
            },
        );
    }

    // A character outside the basic plane (a game's name with an emoji) is two units in a C# string and one on
    // screen: it is measured, drawn and rolled as one, never as two halves (089fe93). Here a `char` is the whole
    // character, so what is left to check is that each is measured whole and drawn once.
    #[test]
    fn prop_ui_roll_keeps_surrogate_pairs_whole() {
        for_all(
            "a surrogate pair is drawn as one character, at rest and in every frame of a roll",
            0,
            |g| {
                let mut c = case(g, 1);
                let emoji = g.pick(&['\u{1F3AE}', '\u{1F600}', '\u{20000}']);
                let mut a: Vec<char> = c.from.chars().collect();
                a.insert(g.int(0, a.len() as i64) as usize, emoji);
                c.from = a.into_iter().collect();
                if g.bool() {
                    c.to[0].push(g.pick(&['\u{1F3AE}', '\u{1F525}']));
                }
                c
            },
            |c| {
                let whole = |ch: &str| {
                    assert_eq!(1, ch.chars().count(), "measured in pieces: {ch:?}");
                    made_up(ch)
                };
                let mut r = RollText::default();
                r.snap(&c.from, &whole);
                let drawn = frame(&r);
                if drawn.len() != c.from.chars().count() {
                    return Some(format!("{} characters drawn for {}", drawn.len(), c.from.chars().count()));
                }
                r.set(&c.to[0], &whole);
                for n in 0..480 {
                    let moving = r.step(1.0 / 120.0);
                    for d in frame(&r) {
                        if !c.from.contains(d.ch) && !c.to[0].contains(d.ch) {
                            return Some(format!("frame {n}: {:?} is in neither text", d.ch));
                        }
                    }
                    if !moving {
                        break;
                    }
                }
                at_rest(&r, &c.to[0])
            },
        );
    }
}
