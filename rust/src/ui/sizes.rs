//! Resolutions as the flyout says and draws them: a size's text and shape, how much of the panel it covers, the
//! to-scale picture of a competitive area, and the rows of a game's size lists.

use crate::contract::{fits, near, Mode};

/// "2368 × 1332" (`Resolution.Mode.Text`).
pub fn mode_text(m: Mode) -> String {
    format!("{} × {}", m.width, m.height)
}

/// A number with this many decimals, as the C# app writes it with "0.0" and "0.00".
// Why: .NET Framework first rounds a double to 15 significant digits and then rounds a half away from zero, so
// 23.85 (stored as 23.849999…) is "23.9" there and "23.8" with Rust's exact rounding. Always with a point: the C#
// app follows the Windows region here (a comma in German), this does not.
fn fixed(v: f64, decimals: u32) -> String {
    if !v.is_finite() {
        return if v.is_nan() {
            "NaN"
        } else if v > 0.0 {
            "Infinity"
        } else {
            "-Infinity"
        }
        .to_string();
    }
    let sci = format!("{:.14e}", v.abs()); // "2.38500000000000e1"
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: u64 = mantissa.replace('.', "").parse().unwrap_or(0);
    // The value is digits × 10^(exponent − 14); `scaled` is that × 10^decimals, rounded, as a whole number.
    let shift = exponent.parse::<i32>().unwrap_or(0) - 14 + decimals as i32;
    let scaled = match shift {
        0.. => format!("{digits}{}", "0".repeat(shift as usize)),
        -17..0 => {
            let cut = 10u64.pow(shift.unsigned_abs());
            ((digits + cut / 2) / cut).to_string()
        }
        _ => "0".to_string(),
    };
    let sign = if v < 0.0 && scaled.bytes().any(|b| b != b'0') { "-" } else { "" };
    let scaled = format!("{scaled:0>width$}", width = decimals as usize + 1);
    let (whole, part) = scaled.split_at(scaled.len() - decimals as usize);
    format!("{sign}{whole}.{part}")
}

fn diagonal(m: Mode) -> f64 {
    (f64::from(m.width) * f64::from(m.width) + f64::from(m.height) * f64::from(m.height)).sqrt()
}

/// "92.5 % · 24.6″": how much of the panel a mode covers when shown 1:1 in the middle. "": the panel's size is
/// unknown.
pub fn size_text(m: Mode, full: Option<Mode>, inches: f64) -> String {
    let Some(full) = full.filter(|f| f.width != 0) else {
        return String::new();
    };
    let ratio = diagonal(m) / diagonal(full);
    let share = format!("{} %", fixed(ratio * 100.0, 1));
    if inches > 0.0 {
        format!("{share} · {}″", fixed(inches * ratio, 1))
    } else {
        share
    }
}

/// The picture's label: "2368 × 1332 · 24.5″" (the area's diagonal), or "· 92.5 %" when the panel's size in inches
/// is unknown.
pub fn area_label(area: Option<Mode>, full: Option<Mode>, inches: f64) -> String {
    let Some(area) = area else {
        return String::new();
    };
    let Some(full) = full.filter(|f| f.width != 0) else {
        return mode_text(area);
    };
    let ratio = diagonal(area) / diagonal(full);
    let size = if inches > 0.0 {
        format!("{}″", fixed(inches * ratio, 1))
    } else {
        format!("{} %", fixed(ratio * 100.0, 1))
    };
    format!("{} · {size}", mode_text(area))
}

/// "4:3", "16:10", "16:9" … or "1.78:1" for a shape without a short name.
pub fn aspect_text(m: Mode) -> String {
    // Why wrapping: the one division that can overflow (the lowest number by -1) must not end the app.
    let (mut a, mut b) = (m.width, m.height);
    while b != 0 {
        (a, b) = (b, a.wrapping_rem(b));
    }
    if a == 0 {
        return String::new();
    }
    let (w, h) = (m.width.wrapping_div(a), m.height.wrapping_div(a));
    if (w, h) == (8, 5) {
        return "16:10".to_string();
    }
    if w <= 21 && h <= 10 {
        format!("{w}:{h}")
    } else {
        format!("{}:1", fixed(f64::from(m.width) / f64::from(m.height), 2))
    }
}

/// `near` for any rate at all.
// Why: the contract's `near` adds one to the wanted rate, which the highest number can't take (C# wraps there). No
// display has such a rate, so the one below it is asked for instead.
pub fn rate_near(hz: i32, rates: &[i32]) -> i32 {
    near(hz.min(i32::MAX - 1), rates)
}

/// The same shape as the panel, to within a hundredth of its area.
pub fn same_aspect(m: Mode, full: Mode) -> bool {
    let (w, h, fw, fh) = (
        i64::from(m.width),
        i64::from(m.height),
        i64::from(full.width),
        i64::from(full.height),
    );
    // Why wrapping: C# long arithmetic wraps; sizes near the ends of the range must not end the app either.
    (w * fh).wrapping_sub(h * fw).wrapping_abs().wrapping_mul(100) < fw * fh
}

/// x, y, width and height as fractions of the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// A competitive area drawn to scale: where it and the stretched resolution sit on the screen, as fractions of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AreaPicture {
    pub area: RectF,    // the area, 1:1 in the middle of the screen
    pub stretch: RectF, // the game's own resolution at its own size (1:1), in the middle; empty when not stretched
}

/// The page's picture of the screen: the area shown 1:1 in the middle (2368 × 1332 on 2560 × 1440: 92.5 % each
/// way), and inside it the game's own resolution at its own size, which the GPU stretches over the area.
pub fn area_preview(full: Option<Mode>, area: Option<Mode>, stretch: Option<Mode>) -> AreaPicture {
    let (Some(full), Some(area)) = (full.filter(|f| f.width > 0 && f.height > 0), area) else {
        return AreaPicture::default();
    };
    let centred = |m: Mode| {
        let w = (m.width as f32 / full.width as f32).min(1.0);
        let h = (m.height as f32 / full.height as f32).min(1.0);
        RectF {
            x: (1.0 - w) / 2.0,
            y: (1.0 - h) / 2.0,
            width: w,
            height: h,
        }
    };
    AreaPicture {
        area: centred(area),
        stretch: stretch.map(centred).unwrap_or_default(),
    }
}

/// A row of a page's size list: the size, at the rate it is switched at – or, with `only` set, a size the display
/// has at other rates only.
#[derive(Clone, Debug, PartialEq)]
pub struct SizeRow {
    pub mode: Mode,           // hz: the rate the display has it at (the wanted one, or one Hz off it); 0 with `only`
    pub only: Option<String>, // "only at 60 Hz", "only at 60, 120 Hz" – None: it can be picked
}

/// The sizes of a game's list, from every mode the display offers (each size at each of its rates), for the rate hz
/// the game is switched at. One row per size, and a size counts as there at hz if the display has it at hz or one Hz
/// above or below it – Windows reports the same rate as 239 on one size and 240 on another (`near`, which is how
/// the switch looks for it too). Sizes the display has at other rates only come last, each saying at which, and
/// can't be picked.
///  - The area's list (area None): every size smaller than the panel (full) and not beyond it either way, the
///    panel's own shape first, then the largest first.
///  - The stretch's list (area set): the sizes that fit inside the area, the largest first.
pub fn size_rows(all: &[Mode], hz: i32, full: Option<Mode>, area: Option<Mode>) -> Vec<SizeRow> {
    let Some(within) = area.or(full) else {
        return Vec::new();
    };
    let mut sizes: Vec<(Mode, Vec<i32>)> = Vec::new();
    for m in all.iter().filter(|m| m.width > 0 && m.height > 0 && fits(**m, within)) {
        let at = sizes.iter().position(|(s, _)| (s.width, s.height) == (m.width, m.height));
        let at = at.unwrap_or_else(|| {
            sizes.push((*m, Vec::new()));
            sizes.len() - 1
        });
        if m.hz > 0 {
            sizes[at].1.push(m.hz);
        }
    }
    sizes.sort_by_key(|(m, _)| {
        let other_shape = area.is_none() && !same_aspect(*m, within);
        (other_shape, -i64::from(m.width) * i64::from(m.height), -i64::from(m.width))
    });
    let (mut rows, mut other) = (Vec::new(), Vec::new());
    for (m, mut rates) in sizes {
        rates.sort_unstable();
        rates.dedup();
        let (rate, size) = (rate_near(hz, &rates), Mode { hz: 0, ..m });
        if rate > 0 {
            rows.push(SizeRow {
                mode: Mode { hz: rate, ..size },
                only: None,
            });
        } else if !rates.is_empty() {
            let rates: Vec<String> = rates.iter().map(i32::to_string).collect();
            other.push(SizeRow {
                mode: size,
                only: Some(format!("only at {} Hz", rates.join(", "))),
            });
        }
    }
    rows.append(&mut other);
    rows
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::prop::{for_all, for_all_holds, Gen};

    pub fn m(width: i32, height: i32) -> Mode {
        Mode { width, height, hz: 0 }
    }

    pub fn at(width: i32, height: i32, hz: i32) -> Mode {
        Mode { width, height, hz }
    }

    /// "2368x1332@240 | 1280x720 (only at 60, 120 Hz)": the rows, as the C# checks write them.
    pub fn rows(rows: &[SizeRow]) -> String {
        let parts: Vec<String> = rows
            .iter()
            .map(|r| match &r.only {
                Some(only) => format!("{}x{} ({only})", r.mode.width, r.mode.height),
                None => format!("{}x{}@{}", r.mode.width, r.mode.height, r.mode.hz),
            })
            .collect();
        parts.join(" | ")
    }

    #[test]
    fn numbers_are_written_as_dot_net_framework_writes_them() {
        assert_eq!(
            "23.9",
            fixed(26.5 * 0.9, 1),
            "23.85 is stored a hair under: still a half, rounded up"
        );
        assert_eq!("92.5", fixed(92.5, 1));
        assert_eq!("0.3", fixed(0.25, 1), "a half goes away from zero, not to the even digit");
        assert_eq!("0.1", fixed(0.05, 1));
        assert_eq!("2.68", fixed(2.675, 2), "2.675 is stored a hair under: a half at 15 digits");
        assert_eq!("1.78", fixed(16.0 / 9.0, 2));
        assert_eq!("100.0", fixed(99.95, 1));
        assert_eq!("0.0", fixed(0.0, 1));
        assert_eq!("0.0", fixed(1e-30, 1));
        assert_eq!(
            "1234567890123460000.0",
            fixed(1.234_567_890_123_456_8e18, 1),
            "15 digits, then noughts"
        );
        assert_eq!(
            ["NaN", "Infinity", "-Infinity", "-1.5", "0.0"],
            [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.45, -0.01].map(|v| fixed(v, 1))
        );
        assert_eq!(303, fixed(1e300, 1).len(), "a number of 301 digits: all of them, no panic");
    }

    #[test]
    fn a_size_says_its_shape() {
        assert_eq!(
            ["4:3", "16:9", "16:10", "16:9", "1.60:1", "5:4", "2.39:1"],
            [
                m(1776, 1332),
                m(2560, 1440),
                m(1680, 1050),
                m(2368, 1332),
                m(2072, 1296),
                m(1280, 1024),
                m(3440, 1440)
            ]
            .map(aspect_text),
            "a short name where there is one, else the ratio to one"
        );
        assert_eq!(
            ["", "1:0", "0:1"],
            [m(0, 0), m(1920, 0), m(0, 1080)].map(aspect_text),
            "no size, no shape"
        );
        assert_eq!("-2147483648:1", aspect_text(m(i32::MIN, -1)), "the one division that overflows");
        assert!(same_aspect(m(2368, 1332), m(2560, 1440)) && same_aspect(m(1366, 768), m(1920, 1080)));
        assert!(!same_aspect(m(1920, 1440), m(2560, 1440)) && !same_aspect(m(i32::MAX, i32::MIN), m(i32::MIN, i32::MAX)));
        assert_eq!("92.5 % · 24.5″", size_text(m(2368, 1332), Some(m(2560, 1440)), 26.5));
        assert_eq!("92.5 %", size_text(m(2368, 1332), Some(m(2560, 1440)), 0.0), "inches unknown");
        assert_eq!("", size_text(m(2368, 1332), None, 26.5), "panel unknown");
        assert_eq!("", size_text(m(2368, 1332), Some(m(0, 1440)), 26.5), "a panel without a width");
        assert_eq!("0.0 % · 0.0″", size_text(m(0, 0), Some(m(2560, 1440)), 26.5), "an area of nothing");
        assert_eq!(
            "2368 × 1332",
            area_label(Some(m(2368, 1332)), None, 26.5),
            "panel unknown: the size alone"
        );
        assert_eq!("", area_label(None, Some(m(2560, 1440)), 26.5), "no area: no label");
        assert_eq!("0 × 0 · 0.0″", area_label(Some(m(0, 0)), Some(m(2560, 1440)), 26.5));
    }

    // ---- a page's size list ----

    #[test]
    fn games_size_list_area() {
        let full = Some(at(2560, 1440, 240));
        let all = [
            at(2560, 1440, 240),
            at(2560, 1440, 60),
            at(2368, 1332, 240),
            at(2368, 1332, 60),
            at(1920, 1440, 240),
            at(1920, 1080, 240),
            at(1280, 960, 240),
        ];
        assert_eq!(
            "2368x1332@240 | 1920x1080@240 | 1920x1440@240 | 1280x960@240",
            rows(&size_rows(&all, 240, full, None)),
            "at the exact rate: one row per size, not the panel's own, its shape first, then the largest first"
        );

        // The same rate as Windows rounds it for another size: 239 next to 240 is one row, and 239 alone counts.
        let all = [
            at(2368, 1332, 239),
            at(2368, 1332, 240),
            at(2072, 1296, 239),
            at(1920, 1080, 241),
            at(1600, 900, 238),
            at(1600, 900, 242),
        ];
        let list = size_rows(&all, 240, full, None);
        assert_eq!(
            "2368x1332@240 | 1920x1080@241 | 2072x1296@239 | 1600x900 (only at 238, 242 Hz)",
            rows(&list),
            "one Hz off counts, two don't; the exact rate wins"
        );
        assert_eq!(
            1,
            list.iter().filter(|r| r.mode.width == 2368).count(),
            "239 and 240 never make two rows"
        );
        assert_eq!(
            "2368x1332@239 | 2072x1296@239",
            rows(&size_rows(
                &[at(2368, 1332, 239), at(2368, 1332, 240), at(2072, 1296, 239)],
                239,
                full,
                None
            )),
            "asked at 239: the same"
        );
        assert_eq!(
            "2368x1332@144 | 2072x1296@143",
            rows(&size_rows(
                &[at(2368, 1332, 144), at(2368, 1332, 143), at(2072, 1296, 143)],
                144,
                full,
                None
            )),
            "at 144"
        );

        // Sizes the display has at other rates only: at the end, in the same order, saying at which, not to be picked.
        let all = [
            at(1024, 768, 60),
            at(1280, 720, 120),
            at(1280, 720, 60),
            at(2368, 1332, 240),
            at(1920, 1080, 60),
            at(1920, 1080, 240),
            at(800, 600, 60),
            at(800, 600, 75),
            at(800, 600, 120),
        ];
        let list = size_rows(&all, 240, full, None);
        assert_eq!(
            "2368x1332@240 | 1920x1080@240 | 1280x720 (only at 60, 120 Hz) | 1024x768 (only at 60 Hz) | 800x600 (only at 60, 75, 120 Hz)",
            rows(&list),
            "only at other rates: last"
        );
        assert!(
            list[0].only.is_none() && list[1].only.is_none() && list[2].only.is_some() && list[2].mode.hz == 0,
            "which rows can be picked"
        );
        assert_eq!(
            "1920x1080@60 | 1280x720@60 | 1024x768@60 | 800x600@60 | 2368x1332 (only at 240 Hz)",
            rows(&size_rows(&all, 60, full, None)),
            "the same display at 60 Hz"
        );

        // Nothing beyond the panel either way, and not the panel itself, at any rate.
        let all = [
            at(3840, 2160, 240),
            at(3840, 1080, 240),
            at(1920, 1600, 240),
            at(2560, 1440, 240),
            at(2560, 1440, 60),
            at(2560, 1080, 240),
            at(3840, 2160, 60),
        ];
        assert_eq!(
            "2560x1080@240",
            rows(&size_rows(&all, 240, full, None)),
            "larger than native in width or height: left out, also from the greyed rows"
        );

        assert_eq!("", rows(&size_rows(&[], 240, full, None)), "no modes");
        assert_eq!("", rows(&size_rows(&all, 240, None, None)), "no panel size");
        assert_eq!(
            "2560x1080 (only at 240 Hz)",
            rows(&size_rows(&all, 0, full, None)),
            "no rate: nothing can be picked"
        );
    }

    #[test]
    fn games_size_list_stretch() {
        let full = Some(at(2560, 1440, 240));
        let area = Some(m(2368, 1332));
        let all = [
            at(2560, 1440, 240),
            at(2368, 1332, 240),
            at(1920, 1440, 240),
            at(1920, 1080, 240),
            at(1776, 1332, 240),
            at(2368, 1080, 240),
            at(1280, 960, 239),
            at(1280, 960, 240),
            at(1440, 1080, 239),
            at(1024, 768, 60),
        ];
        assert_eq!(
            "2368x1080@240 | 1776x1332@240 | 1920x1080@240 | 1440x1080@239 | 1280x960@240 | 1024x768 (only at 60 Hz)",
            rows(&size_rows(&all, 240, full, area)),
            "the sizes inside the area – not the area itself, nothing taller or wider – the largest first, whatever their shape"
        );
        assert_eq!(
            "",
            rows(&size_rows(&[at(2368, 1332, 240), at(2560, 1440, 240)], 240, full, area)),
            "nothing fits inside"
        );
        assert_eq!(
            "1024x768@60 | 2368x1080 (only at 240 Hz) | 1776x1332 (only at 240 Hz) | 1920x1080 (only at 240 Hz) | 1440x1080 (only at 239 Hz) | 1280x960 (only at 239, 240 Hz)",
            rows(&size_rows(&all, 60, None, area)),
            "at 60 Hz, and without the panel's size"
        );
    }

    // ---- the competitive area's picture ----

    fn near_to(want: f64, got: f32, what: &str) {
        assert!(
            (want - f64::from(got)).abs() <= 1e-6,
            "{what}: expected {want} ± 0.000001, got {got}"
        );
    }

    fn empty(r: RectF) -> bool {
        r.width <= 0.0 || r.height <= 0.0
    }

    fn right(r: RectF) -> f32 {
        r.x + r.width
    }

    fn bottom(r: RectF) -> f32 {
        r.y + r.height
    }

    #[test]
    fn game_page_area_preview() {
        let full = Some(m(2560, 1440));
        let p = area_preview(full, Some(m(2368, 1332)), None);
        near_to(0.925, p.area.width, "2368 × 1332 on 2560 × 1440: 92.5 % wide");
        near_to(0.925, p.area.height, "… and 92.5 % high");
        near_to(0.0375, p.area.x, "centred: 3.75 % from the left");
        near_to(0.0375, p.area.y, "… and from the top");
        assert!(empty(p.stretch), "not stretched: no stretch rectangle");
        let p = area_preview(full, Some(m(2368, 1332)), Some(m(1776, 1332)));
        near_to(0.69375, p.stretch.width, "1776 × 1332 inside it: 69.4 % wide");
        near_to(0.925, p.stretch.height, "… as high as the area");
        near_to(0.153125, p.stretch.x, "… centred");
        let (a, s) = (p.area, p.stretch);
        assert!(
            a.x <= s.x && right(s) <= right(a) && a.y <= s.y && bottom(s) <= bottom(a),
            "the stretch lies inside the area"
        );
        let p = area_preview(Some(m(1920, 1080)), Some(m(1440, 1080)), None);
        near_to(0.75, p.area.width, "4:3 on 1080p: three quarters wide");
        near_to(1.0, p.area.height, "… full height");
        near_to(0.125, p.area.x, "… pillarboxed");
        let p = area_preview(Some(m(3440, 1440)), Some(m(2560, 1440)), Some(m(1920, 1440)));
        near_to(2560.0 / 3440.0, p.area.width, "16:9 on an ultrawide");
        near_to(1920.0 / 3440.0, p.stretch.width, "4:3 stretched over it");
        let p = area_preview(full, Some(m(3840, 2160)), None);
        near_to(1.0, p.area.width, "never bigger than the screen");
        assert!(
            empty(area_preview(None, Some(m(2368, 1332)), None).area),
            "panel unknown: nothing drawn"
        );
        assert_eq!(
            "2368 × 1332 · 24.5″",
            area_label(Some(m(2368, 1332)), full, 26.5),
            "the label: size and diagonal"
        );
        assert_eq!(
            "2368 × 1332 · 92.5 %",
            area_label(Some(m(2368, 1332)), full, 0.0),
            "panel size unknown: the share instead"
        );
    }

    // ---- the property checks ----

    pub const SIZES: [(i32, i32); 18] = [
        (3840, 2160),
        (3440, 1440),
        (2560, 1440),
        (2368, 1332),
        (2072, 1296),
        (1920, 1440),
        (1920, 1200),
        (1920, 1080),
        (1776, 1332),
        (1680, 1050),
        (1600, 900),
        (1440, 1080),
        (1280, 1024),
        (1280, 960),
        (1280, 720),
        (1024, 768),
        (800, 600),
        (640, 480),
    ];

    pub fn any_mode(g: &mut Gen) -> Mode {
        if g.one_in(3) {
            return m(2 * g.int(160, 1920) as i32, 2 * g.int(120, 1080) as i32);
        }
        let (w, h) = g.pick(&SIZES);
        m(w, h)
    }

    // The to-scale picture of a competitive area: whatever the sizes, the area lies inside the screen, centred, and
    // a stretch (a size that fits the area) inside the area (c20e740).
    #[test]
    fn prop_ui_area_picture_stays_inside_the_screen() {
        for_all(
            "the picture's area lies inside the screen, centred, and a stretched size inside the area, for any sizes",
            0,
            |g| {
                let full = any_mode(g);
                // Any area, also one larger than the panel; a stretch no larger than the area either way.
                let area = if g.one_in(4) {
                    any_mode(g)
                } else {
                    m(g.int(1, full.width.into()) as i32, g.int(1, full.height.into()) as i32)
                };
                let stretch = if g.one_in(4) {
                    None
                } else {
                    Some(m(g.int(1, area.width.into()) as i32, g.int(1, area.height.into()) as i32))
                };
                (full, area, stretch)
            },
            |&(full, area, stretch)| {
                let p = area_preview(Some(full), Some(area), stretch);
                let e = 1e-5;
                let a = p.area;
                if empty(a) {
                    return Some("no area drawn".to_string());
                }
                if a.x < -e || a.y < -e || right(a) > 1.0 + e || bottom(a) > 1.0 + e {
                    return Some(format!("the area {a:?} leaves the screen"));
                }
                if (a.x + a.width / 2.0 - 0.5).abs() > e || (a.y + a.height / 2.0 - 0.5).abs() > e {
                    return Some(format!("the area {a:?} is not centred"));
                }
                if area.width <= full.width && (a.width - area.width as f32 / full.width as f32).abs() > e {
                    return Some(format!("the area is {} of the screen's width", a.width));
                }
                let s = p.stretch;
                if stretch.is_none() {
                    return (!empty(s)).then(|| "a stretch drawn for a game without one".to_string());
                }
                if s.x < a.x - e || s.y < a.y - e || right(s) > right(a) + e || bottom(s) > bottom(a) + e {
                    return Some(format!("the stretch {s:?} leaves the area {a:?}"));
                }
                ((s.x + s.width / 2.0 - 0.5).abs() > e || (s.y + s.height / 2.0 - 0.5).abs() > e)
                    .then(|| format!("the stretch {s:?} is not centred"))
            },
        );

        for_all_holds(
            "no picture is drawn without a panel size or without an area",
            0,
            |g| {
                let full = if g.one_in(3) {
                    None
                } else {
                    Some(m(g.pick(&[0, 2560]), g.pick(&[0, 1440])))
                };
                let area = if g.bool() { Some(any_mode(g)) } else { None };
                let stretch = if g.bool() { Some(any_mode(g)) } else { None };
                (full, area, stretch)
            },
            |&(full, area, stretch)| {
                let can = full.is_some_and(|f| f.width > 0 && f.height > 0) && area.is_some();
                let p = area_preview(full, area, stretch);
                can || (empty(p.area) && empty(p.stretch))
            },
        );
    }

    // A size made with the creator could be missing from a game's list: Windows reported it at 239 Hz next to a
    // native 240, and the list asked for exactly 240. A size counts at the game's rate or one Hz off it, each
    // size has one row, and sizes the display has at other rates only come last and can't be picked (4ead73a).
    #[test]
    fn prop_ui_size_list_counts_a_rate_one_hz_off() {
        for_all(
            "a game's size list has one row for every size that fits, to pick exactly when the display has it within 1 Hz of the rate, the others last",
            0,
            |g| {
                let (fw, fh) = g.pick(&SIZES[..8]);
                let hz = g.pick(&[60, 120, 144, 239, 240, 240, 0]);
                let all = g.list(0, 24, |x| {
                    let (w, h) = x.pick(&SIZES);
                    at(w, h, x.pick(&[0, 59, 60, 61, 119, 120, 143, 144, 145, 238, 239, 240, 241, 242]))
                });
                let area = if g.one_in(3) {
                    let (w, h) = g.pick(&SIZES);
                    Some(m(w, h))
                } else {
                    None
                };
                (all, hz, at(fw, fh, 240), area)
            },
            |(all, hz, full, area)| {
                let hz = *hz;
                let list = size_rows(all, hz, Some(*full), *area);
                let within = area.unwrap_or(*full);
                let fits = |m: Mode| m.width <= within.width && m.height <= within.height && (m.width < within.width || m.height < within.height);
                let same = |a: Mode, b: Mode| a.width == b.width && a.height == b.height;
                let mut greyed = false;
                for (i, r) in list.iter().enumerate() {
                    let rates: Vec<i32> = all.iter().filter(|m| same(**m, r.mode) && m.hz > 0).map(|m| m.hz).collect();
                    let text = mode_text(r.mode);
                    if list[..i].iter().any(|o| same(o.mode, r.mode)) {
                        return Some(format!("{text} has two rows"));
                    }
                    if !fits(r.mode) {
                        return Some(format!("{text} doesn't fit inside {}", mode_text(within)));
                    }
                    let near = hz > 0 && rates.iter().any(|rate| (rate - hz).abs() <= 1);
                    match &r.only {
                        None => {
                            if greyed {
                                return Some(format!("{text} can be picked, below a row that can't"));
                            }
                            if !near {
                                return Some(format!("{text} can be picked, and the display has it at {rates:?} only"));
                            }
                            if !rates.contains(&r.mode.hz) || (r.mode.hz - hz).abs() > 1 {
                                return Some(format!("{text} is listed at {} Hz", r.mode.hz));
                            }
                            if rates.contains(&hz) && r.mode.hz != hz {
                                return Some(format!(
                                    "{text} is listed at {} Hz, and the display has it at the rate itself",
                                    r.mode.hz
                                ));
                            }
                        }
                        Some(only) => {
                            greyed = true;
                            if near {
                                return Some(format!("{text} can't be picked, and the display has it at {rates:?}"));
                            }
                            if r.mode.hz != 0 {
                                return Some(format!("{text} can't be picked, and has a rate"));
                            }
                            let said = format!(" {} ", only.replace(',', ""));
                            if let Some(rate) = rates.iter().find(|rate| !said.contains(&format!(" {rate} "))) {
                                return Some(format!("{text} says \"{only}\", and the display has it at {rate}"));
                            }
                        }
                    }
                }
                all.iter()
                    .find(|m| m.hz > 0 && fits(**m) && !list.iter().any(|r| same(r.mode, **m)))
                    .map(|m| format!("{} at {} Hz is missing from the list", mode_text(*m), m.hz))
            },
        );
    }
}
