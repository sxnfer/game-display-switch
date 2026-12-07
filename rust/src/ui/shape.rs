//! The outlines the flyout is drawn with, as plain numbers: rounded rectangles (`Theme.Round`), a card row's hover
//! shape, circles and arcs. The painter turns them into Direct2D geometry; nothing here calls Windows.

use super::sizes::RectF;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Line(f32, f32),
    /// Two control points, then the end.
    Bezier([f32; 6]),
    /// A piece of an ellipse with these radii, to this point.
    Arc {
        x: f32,
        y: f32,
        rx: f32,
        ry: f32,
        large: bool,
        clockwise: bool,
    },
}

/// One figure: where it starts, what follows, and whether it closes back to its start.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub start: (f32, f32),
    pub segs: Vec<Seg>,
    pub closed: bool,
}

pub fn rect_f(x: f32, y: f32, width: f32, height: f32) -> RectF {
    RectF { x, y, width, height }
}

/// The rectangle with each side moved in by dx and dy (out, when they are negative): .NET's `RectangleF.Inflate`
/// the other way round.
pub fn inset(r: RectF, dx: f32, dy: f32) -> RectF {
    rect_f(r.x + dx, r.y + dy, r.width - 2.0 * dx, r.height - 2.0 * dy)
}

/// Straight lines from the first point through the others.
pub fn lines(points: &[(f32, f32)], closed: bool) -> Path {
    Path {
        start: points[0],
        segs: points[1..].iter().map(|&(x, y)| Seg::Line(x, y)).collect(),
        closed,
    }
}

fn quarter(x: f32, y: f32, r: f32) -> Seg {
    Seg::Arc {
        x,
        y,
        rx: r,
        ry: r,
        large: false,
        clockwise: true,
    }
}

/// A rounded rectangle. With the radius at half the height it is a true capsule (circular ends); below that the
/// corners are "continuous" ones, as on Apple's hardware: one Bézier per corner that starts 1.28 radii out and
/// passes through the same apex as the circle would, so the curve eases in instead of starting abruptly.
pub fn round(r: RectF, radius: f32) -> Path {
    let max = r.width.min(r.height) / 2.0;
    let (l, t, rt, b) = (r.x, r.y, r.x + r.width, r.y + r.height);
    if radius < 0.01 || max < 0.01 {
        return lines(&[(l, t), (rt, t), (rt, b), (l, b)], true);
    }
    let segs = if radius >= max - 0.01 {
        vec![
            quarter(l + max, t, max),
            Seg::Line(rt - max, t),
            quarter(rt, t + max, max),
            Seg::Line(rt, b - max),
            quarter(rt - max, b, max),
            Seg::Line(l + max, b),
            quarter(l, b - max, max),
        ]
    } else {
        let e = (radius * 1.28).min(max);
        let c = e * 0.2766;
        vec![
            Seg::Bezier([l, t + c, l + c, t, l + e, t]),
            Seg::Line(rt - e, t),
            Seg::Bezier([rt - c, t, rt, t + c, rt, t + e]),
            Seg::Line(rt, b - e),
            Seg::Bezier([rt, b - c, rt - c, b, rt - e, b]),
            Seg::Line(l + e, b),
            Seg::Bezier([l + c, b, l, b - c, l, b - e]),
        ]
    };
    let corner = if radius >= max - 0.01 { max } else { (radius * 1.28).min(max) };
    Path {
        start: (l, t + corner),
        segs,
        closed: true,
    }
}

/// A rectangle with round corners at the top, the bottom, both or neither.
pub fn corners(r: RectF, radius: f32, top: bool, bottom: bool) -> Path {
    let c = (2.0 * radius).min(r.width.min(r.height)) / 2.0;
    let (l, t, rt, b) = (r.x, r.y, r.x + r.width, r.y + r.height);
    let mut segs = Vec::new();
    let start = if top {
        segs.extend([quarter(l + c, t, c), Seg::Line(rt - c, t), quarter(rt, t + c, c)]);
        (l, t + c)
    } else {
        segs.push(Seg::Line(rt, t));
        (l, t)
    };
    if bottom {
        segs.extend([
            Seg::Line(rt, b - c),
            quarter(rt - c, b, c),
            Seg::Line(l + c, b),
            quarter(l, b - c, c),
        ]);
    } else {
        segs.extend([Seg::Line(rt, b), Seg::Line(l, b)]);
    }
    Path { start, segs, closed: true }
}

/// The point of the ellipse in r at this angle: degrees clockwise from three o'clock, as GDI+ counts them.
fn at_angle(r: RectF, degrees: f32) -> (f32, f32) {
    let a = degrees.to_radians();
    (r.x + r.width / 2.0 * (1.0 + a.cos()), r.y + r.height / 2.0 * (1.0 + a.sin()))
}

/// A piece of the ellipse in r, from an angle on through sweep degrees (`Graphics.DrawArc`): clockwise when sweep
/// is positive.
pub fn arc(r: RectF, start: f32, sweep: f32) -> Path {
    let (x, y) = at_angle(r, start + sweep);
    Path {
        start: at_angle(r, start),
        segs: vec![Seg::Arc {
            x,
            y,
            rx: r.width / 2.0,
            ry: r.height / 2.0,
            large: sweep.abs() > 180.0,
            clockwise: sweep > 0.0,
        }],
        closed: false,
    }
}

/// The whole ellipse in r.
pub fn ellipse(r: RectF) -> Path {
    let mut path = arc(r, 180.0, 180.0);
    let (x, y) = path.start;
    path.segs.push(Seg::Arc {
        x,
        y,
        rx: r.width / 2.0,
        ry: r.height / 2.0,
        large: false,
        clockwise: true,
    });
    path.closed = true;
    path
}

/// A slice of the ellipse in r, from its middle (`Graphics.FillPie`).
pub fn pie(r: RectF, start: f32, sweep: f32) -> Path {
    let mut path = arc(r, start, sweep);
    path.segs.insert(0, Seg::Line(path.start.0, path.start.1));
    path.start = (r.x + r.width / 2.0, r.y + r.height / 2.0);
    path.closed = true;
    path
}

/// One stroke of a line icon, or one filled part.
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Stroke(Path),
    Fill(Path),
}

/// A 16 px line icon, drawn like Segoe Fluent's: the five layers (hdr, bright, area, stretch, scaling), the
/// settings (clock, rec, pause, power, update, log) and the small signs (chev, back, down, up, search, clear,
/// info, check). Drawn rather than taken from the icon font, which has no symbol for most of them. Its 16 × 16
/// grid starts at (ox, oy), u pixels a unit. An unknown key: nothing.
pub fn icon(key: &str, ox: f32, oy: f32, u: f32) -> Vec<Mark> {
    let p = |x: f32, y: f32| (ox + x * u, oy + y * u);
    let r = |x: f32, y: f32, w: f32, h: f32| rect_f(ox + x * u, oy + y * u, w * u, h * u);
    let line = |x1, y1, x2, y2| Mark::Stroke(lines(&[p(x1, y1), p(x2, y2)], false));
    let poly = |points: &[(f32, f32)]| Mark::Stroke(lines(&points.iter().map(|&(x, y)| p(x, y)).collect::<Vec<_>>(), false));
    let boxed = |x, y, w, h, radius: f32| Mark::Stroke(round(r(x, y, w, h), radius * u));
    let ring = |x, y, w, h| Mark::Stroke(ellipse(r(x, y, w, h)));
    match key {
        "hdr" => vec![
            ring(5.0, 5.0, 6.0, 6.0),
            line(8.0, 1.5, 8.0, 3.0),
            line(8.0, 13.0, 8.0, 14.5),
            line(1.5, 8.0, 3.0, 8.0),
            line(13.0, 8.0, 14.5, 8.0),
            line(3.4, 3.4, 4.4, 4.4),
            line(11.6, 11.6, 12.6, 12.6),
            line(3.4, 12.6, 4.4, 11.6),
            line(11.6, 4.4, 12.6, 3.4),
        ],
        "bright" => vec![ring(2.5, 2.5, 11.0, 11.0), Mark::Fill(pie(r(2.5, 2.5, 11.0, 11.0), -90.0, 180.0))],
        "area" => vec![boxed(1.5, 3.0, 13.0, 10.0, 1.0), boxed(4.0, 5.0, 8.0, 6.0, 0.5)],
        "stretch" => vec![
            boxed(1.5, 3.0, 13.0, 10.0, 1.0),
            line(4.5, 8.0, 11.5, 8.0),
            line(4.5, 8.0, 6.1, 6.4),
            line(4.5, 8.0, 6.1, 9.6),
            line(11.5, 8.0, 9.9, 6.4),
            line(11.5, 8.0, 9.9, 9.6),
        ],
        "scaling" => vec![
            boxed(1.5, 4.0, 13.0, 8.0, 1.0),
            ring(8.0, 6.0, 4.0, 4.0),
            line(4.0, 7.0, 6.0, 7.0),
            line(4.0, 9.0, 6.0, 9.0),
            line(3.0, 12.0, 3.0, 13.5),
            line(6.0, 12.0, 6.0, 13.5),
        ],
        "rec" => vec![
            boxed(1.5, 4.0, 10.0, 8.0, 1.0),
            poly(&[(11.5, 7.0), (14.5, 5.0), (14.5, 11.0), (11.5, 9.0)]),
        ],
        "clock" => vec![ring(2.0, 2.0, 12.0, 12.0), poly(&[(8.0, 4.5), (8.0, 8.0), (10.5, 9.5)])],
        "pause" => vec![line(5.5, 3.5, 5.5, 12.5), line(10.5, 3.5, 10.5, 12.5)],
        "power" => vec![line(8.0, 2.0, 8.0, 8.0), Mark::Stroke(arc(r(3.0, 2.87, 10.0, 10.0), 227.2, -274.4))],
        "update" => vec![
            line(8.0, 2.0, 8.0, 10.0),
            poly(&[(4.5, 6.5), (8.0, 10.0), (11.5, 6.5)]),
            line(2.5, 13.5, 13.5, 13.5),
        ],
        // A page of lines.
        "log" => vec![
            boxed(2.5, 1.5, 11.0, 13.0, 1.0),
            line(5.0, 5.0, 11.0, 5.0),
            line(5.0, 8.0, 11.0, 8.0),
            line(5.0, 11.0, 9.0, 11.0),
        ],
        // A row that opens a page or a list.
        "chev" => vec![poly(&[(6.0, 3.5), (10.5, 8.0), (6.0, 12.5)])],
        "back" => vec![poly(&[(10.0, 3.5), (5.5, 8.0), (10.0, 12.5)])],
        // A card that opens below itself.
        "down" => vec![poly(&[(3.5, 6.0), (8.0, 10.5), (12.5, 6.0)])],
        "up" => vec![poly(&[(3.5, 10.0), (8.0, 5.5), (12.5, 10.0)])],
        "search" => vec![ring(2.5, 2.5, 9.0, 9.0), line(10.5, 10.5, 14.0, 14.0)],
        "clear" => vec![line(4.5, 4.5, 11.5, 11.5), line(11.5, 4.5, 4.5, 11.5)],
        "info" => vec![
            ring(1.5, 1.5, 13.0, 13.0),
            line(8.0, 7.5, 8.0, 11.5),
            Mark::Fill(ellipse(r(7.2, 4.2, 1.6, 1.6))),
        ],
        "check" => vec![poly(&[(3.5, 8.5), (6.5, 11.5), (12.5, 4.5)])],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ends(path: &Path) -> Vec<(f32, f32)> {
        let end = |s: &Seg| match *s {
            Seg::Line(x, y) | Seg::Arc { x, y, .. } => (x, y),
            Seg::Bezier(p) => (p[4], p[5]),
        };
        std::iter::once(path.start).chain(path.segs.iter().map(end)).collect()
    }

    fn inside(path: &Path, r: RectF) -> bool {
        ends(path)
            .iter()
            .all(|&(x, y)| x >= r.x - 0.001 && x <= r.x + r.width + 0.001 && y >= r.y - 0.001 && y <= r.y + r.height + 0.001)
    }

    #[test]
    fn a_rounded_rectangle_is_a_capsule_at_half_its_height_and_eases_in_below_that() {
        let r = rect_f(10.0, 20.0, 40.0, 20.0);
        let square = round(r, 0.0);
        assert_eq!(vec![(10.0, 20.0), (50.0, 20.0), (50.0, 40.0), (10.0, 40.0)], ends(&square));
        let capsule = round(r, 10.0);
        assert_eq!((10.0, 30.0), capsule.start, "it starts at the middle of its left end");
        assert_eq!(
            4,
            capsule
                .segs
                .iter()
                .filter(|s| matches!(s, Seg::Arc { rx, .. } if *rx == 10.0))
                .count()
        );
        assert_eq!(capsule, round(r, 99.0), "a larger radius is the same capsule");
        let eased = round(r, 4.0);
        assert_eq!((10.0, 20.0 + 4.0 * 1.28), eased.start, "the curve starts 1.28 radii out");
        assert_eq!(4, eased.segs.iter().filter(|s| matches!(s, Seg::Bezier(_))).count());
        for path in [&square, &capsule, &eased] {
            assert!(path.closed && inside(path, r), "{path:?}");
        }
    }

    #[test]
    fn a_hover_shape_keeps_its_groups_outer_corners() {
        let r = rect_f(0.0, 0.0, 100.0, 52.0);
        assert_eq!(7, corners(r, 4.0, true, true).segs.len(), "four arcs and the three sides between");
        assert_eq!(3, corners(r, 4.0, false, false).segs.len(), "a plain rectangle");
        let top = corners(r, 4.0, true, false);
        assert_eq!((0.0, 4.0), top.start);
        assert_eq!(Seg::Line(0.0, 52.0), *top.segs.last().unwrap(), "square at the bottom");
        assert!(inside(&top, r));
    }

    #[test]
    fn arcs_run_clockwise_from_three_o_clock_as_gdi_plus_counts_them() {
        let r = rect_f(0.0, 0.0, 10.0, 10.0);
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.001 && (a.1 - b.1).abs() < 0.001;
        let quarter = arc(r, -90.0, 90.0);
        assert!(near(quarter.start, (5.0, 0.0)), "from twelve o'clock: {quarter:?}");
        assert!(matches!(quarter.segs[0], Seg::Arc { x, y, large: false, clockwise: true, .. } if near((x, y), (10.0, 5.0))));
        let back = arc(r, 227.2, -274.4);
        assert!(
            matches!(
                back.segs[0],
                Seg::Arc {
                    large: true,
                    clockwise: false,
                    ..
                }
            ),
            "the power symbol's ring"
        );
        let whole = ellipse(r);
        assert!(whole.closed && near(whole.start, (0.0, 5.0)) && whole.segs.len() == 2);
        let half = pie(r, -90.0, 180.0);
        assert!(
            half.closed && near(half.start, (5.0, 5.0)),
            "a slice starts in the middle: {half:?}"
        );
        assert!(matches!(half.segs[0], Seg::Line(x, y) if near((x, y), (5.0, 0.0))));
    }

    #[test]
    fn every_icon_stays_on_its_16_px_grid() {
        const KEYS: [&str; 19] = [
            "hdr", "bright", "area", "stretch", "scaling", "rec", "clock", "pause", "power", "update", "log", "chev", "back", "down", "up",
            "search", "clear", "info", "check",
        ];
        for key in KEYS {
            let marks = icon(key, 100.0, 200.0, 1.5);
            assert!(!marks.is_empty(), "{key} is drawn");
            for mark in &marks {
                let (Mark::Stroke(path) | Mark::Fill(path)) = mark;
                assert!(inside(path, rect_f(100.0, 200.0, 24.0, 24.0)), "{key}: {path:?}");
            }
        }
        assert!(icon("nothing", 0.0, 0.0, 1.0).is_empty());
    }
}
