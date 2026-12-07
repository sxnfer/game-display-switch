//! The flyout painted: every item of a layout drawn onto a Direct2D render target, as the C# flyout's `Paint`
//! callbacks draw it with GDI+ (`Flyout.cs`, `FlyoutGames.cs`, `Theme.cs`) – WinUI's controls in the palette's
//! colours. The render harness paints onto a bitmap with it; the window will paint itself with it.
//!
//! Text is DirectWrite's, laid out with GDI's metrics and without pair kerning: the C# flyout measures and draws
//! with GDI's `TextRenderer`, so a line is then as wide here as it is there, and is shortened or wrapped at the
//! same place.

use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1PathGeometry, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_FLAT, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_CUSTOM, D2D1_DASH_STYLE_SOLID, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_LINE_JOIN_MITER,
    D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteInlineObject, IDWriteTextFormat, IDWriteTextLayout, IDWriteTypography,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_KERNING, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};

use std::collections::HashMap;

use super::colour::{caution_fill, fade, mix, over, Colour, Palette, SCREEN, SCREEN_LINE, SCREEN_STRIPE, WHITE};
use super::games::{brightness_desc, brightness_nits, brightness_text, slider_fraction, step_brightness};
use super::layout::{Align, Bg, Draw, Font, Ink, Item, Layout, Look, View};
use super::live::NO_VALUE;
use super::panel::Rect;
use super::roll::RollText;
use super::shape::{arc, corners, ellipse, icon, inset, lines, rect_f, round, Mark, Path, Seg};
use super::sizes::RectF;

/// What a frame shows beyond the layout: whether Windows draws the window's corners and border (Windows 11), how
/// visible the scroll bar is (0…1), how far round the spinners are (0…1), and the text that is rolling to a new
/// value, by name (`flyout::roll_texts`); text that isn't rolling is drawn as it is in the layout.
pub struct Frame<'a> {
    pub win11: bool,
    pub thumb: f64,
    pub turn: f64,
    pub rolls: Option<&'a HashMap<String, RollText>>,
}

/// The fonts and stroke styles at one scale. A window makes its own and replaces it when its monitor's scale
/// changes.
pub struct Painter {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    faces: [(IDWriteTextFormat, IDWriteInlineObject); 7], // in `Font`'s order, each with its "…"
    no_kerning: IDWriteTypography,
    round_stroke: ID2D1StrokeStyle,
    dashed: ID2D1StrokeStyle,
    k: f32,
}

fn rf(r: Rect) -> RectF {
    rect_f(r.x as f32, r.y as f32, r.width as f32, r.height as f32)
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect { x, y, width, height }
}

fn point(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

fn unit(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

impl Painter {
    /// The Direct2D factory the painter draws with: whoever makes the render target makes it from this one.
    pub fn factory(&self) -> &ID2D1Factory {
        &self.d2d
    }

    pub fn new(k: f32) -> Result<Painter> {
        // SAFETY: plain factory and object creation; every pointer handed over outlives its call, and the
        // interfaces release themselves when dropped.
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut installed = None;
            dwrite.GetSystemFontCollection(&mut installed, false)?;
            let has = |family: PCWSTR| {
                let (mut index, mut found) = (0, BOOL(0));
                installed
                    .as_ref()
                    .is_some_and(|fonts| fonts.FindFamilyName(family, &mut index, &mut found).is_ok() && found.as_bool())
            };
            // Windows 11's fonts when installed, else Windows 10's. DirectWrite files the semibold under its
            // family as a weight, where GDI has a family of its own for it ("Segoe UI Variable Text Semibold").
            let pick = |wanted: PCWSTR, fallback: PCWSTR| if has(wanted) { wanted } else { fallback };
            let text = pick(w!("Segoe UI Variable Text"), w!("Segoe UI"));
            let display = pick(w!("Segoe UI Variable Display"), w!("Segoe UI"));
            let icons = pick(w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets"));
            let face = |family: PCWSTR, weight: DWRITE_FONT_WEIGHT, font: Font| -> Result<(IDWriteTextFormat, IDWriteInlineObject)> {
                let format = dwrite.CreateTextFormat(
                    family,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    font.px() * k,
                    w!("en-us"),
                )?;
                let ellipsis = dwrite.CreateEllipsisTrimmingSign(&format)?;
                Ok((format, ellipsis))
            };
            let (regular, strong) = (DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD);
            let faces = [
                face(text, regular, Font::Body)?,
                face(text, strong, Font::Strong)?,
                face(text, regular, Font::Caption)?,
                face(text, strong, Font::Label)?,
                face(display, strong, Font::Title)?,
                face(icons, regular, Font::Glyph)?,
                face(icons, regular, Font::GlyphSmall)?,
            ];
            let no_kerning = dwrite.CreateTypography()?;
            no_kerning.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_KERNING,
                parameter: 0,
            })?;
            let round_ends = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
            };
            // GDI+'s DashStyle.Dash: three pen widths drawn, one left out.
            let dashes = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_FLAT,
                endCap: D2D1_CAP_STYLE_FLAT,
                dashCap: D2D1_CAP_STYLE_FLAT,
                lineJoin: D2D1_LINE_JOIN_MITER,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_CUSTOM,
                dashOffset: 0.0,
            };
            Ok(Painter {
                round_stroke: d2d.CreateStrokeStyle(&round_ends, None)?,
                dashed: d2d.CreateStrokeStyle(&dashes, Some(&[3.0, 1.0]))?,
                d2d,
                dwrite,
                faces,
                no_kerning,
                k,
            })
        }
    }

    fn face(&self, font: Font) -> &(IDWriteTextFormat, IDWriteInlineObject) {
        let index = match font {
            Font::Body => 0,
            Font::Strong => 1,
            Font::Caption => 2,
            Font::Label => 3,
            Font::Title => 4,
            Font::Glyph => 5,
            Font::GlyphSmall => 6,
        };
        &self.faces[index]
    }

    /// The text laid out in a box this size, with GDI's widths and no pair kerning.
    fn text_layout(&self, text: &str, font: Font, width: f32, height: f32, wraps: bool) -> Result<IDWriteTextLayout> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: the string and the format outlive the calls; the layout owns its own copy of the text.
        unsafe {
            let layout =
                self.dwrite
                    .CreateGdiCompatibleTextLayout(&wide, &self.face(font).0, width.max(0.0), height.max(0.0), 1.0, None, false)?;
            let all = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: wide.len() as u32,
            };
            layout.SetTypography(&self.no_kerning, all)?;
            layout.SetWordWrapping(if wraps {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            })?;
            Ok(layout)
        }
    }

    /// How wide and high a text is, in whole pixels as GDI gives them: on one line, or wrapped into wrap pixels
    /// (0: one line). A text that can't be measured takes no room.
    pub fn measure(&self, text: &str, font: Font, wrap: i32) -> (i32, i32) {
        let Ok(layout) = self.text_layout(text, font, if wrap > 0 { wrap as f32 } else { 100_000.0 }, 100_000.0, wrap > 0) else {
            return (0, 0);
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: the metrics are written into a local that lives through the call.
        if unsafe { layout.GetMetrics(&mut m) }.is_err() {
            return (0, 0);
        }
        // Why rounded per line: GDI's lines are a whole number of pixels high each.
        let lines = m.lineCount.max(1) as f32;
        (
            m.widthIncludingTrailingWhitespace.ceil() as i32,
            (lines * (m.height / lines).round()) as i32,
        )
    }

    /// Paints the whole panel: the surface, every item where it is now, the scroll bar, the keyboard's focus ring
    /// and (where Windows doesn't draw one) the border. Between the target's BeginDraw and EndDraw.
    pub fn paint(
        &self,
        rt: &ID2D1RenderTarget,
        layout: &Layout,
        view: &View,
        p: &Palette,
        frame: &Frame,
        look: &dyn Fn(&Item) -> Look,
    ) -> Result<()> {
        let none = D2D1_COLOR_F::default();
        // SAFETY: the render target is the caller's and alive; the brush is made for it and dropped with `c`.
        let brush = unsafe {
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.Clear(Some(&colour_f(p.surface)));
            rt.CreateSolidColorBrush(&none, None)?
        };
        let c = Canvas {
            painter: self,
            rt,
            brush,
            p,
            k: self.k,
            turn: frame.turn,
            rolls: frame.rolls,
            searching: view.focus.as_deref() == Some("search"),
        };
        for it in layout.items.iter().filter(|it| !it.scrolls) {
            c.item(it, layout.on_screen(it), look(it));
        }
        // The list scrolls inside a clip that keeps a half-scrolled row in its place.
        let list = layout.list_clip;
        if list.width > 0 && list.height > 0 {
            c.clip(rf(list));
            for it in layout.items.iter().filter(|it| it.scrolls) {
                let r = layout.on_screen(it);
                if r.bottom() > list.y && r.y < list.bottom() {
                    c.item(it, r, look(it));
                }
            }
            c.unclip();
        }
        if layout.scroll_max > 0 && frame.thumb > 0.01 {
            // A thin bar that is only there while the list moves.
            let content = list.height + layout.scroll_max;
            let track_h = list.height - c.s(8);
            let thumb_h = c.s(24).max(track_h * list.height / content);
            let at = layout.scroll as f32 / layout.scroll_max as f32;
            let y = (list.y + c.s(4)) as f32 + (track_h - thumb_h) as f32 * at;
            let bar = rect_f((list.right() - c.s(2) - c.s(2)) as f32, y, c.sf(2), thumb_h as f32);
            c.fill(bar, c.sf(1), fade(p.control_strong, frame.thumb));
        }
        if let Some(it) = view.focus.as_ref().and_then(|key| layout.find(key)) {
            c.focus_ring(it, layout.on_screen(it), list);
        }
        c.border(layout.width, layout.height, frame.win11);
        Ok(())
    }
}

fn colour_f(c: Colour) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: f32::from(c.a) / 255.0,
    }
}

/// What lights a card row's icon: the accent colour, HDR's amber, or – while a recorder runs – red, with a dot.
#[derive(Clone, Copy, PartialEq)]
enum Lit {
    Accent,
    Hdr,
    Recording,
}

/// One paint: the target, a brush for it, and the colours.
struct Canvas<'a> {
    painter: &'a Painter,
    rt: &'a ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    p: &'a Palette,
    k: f32,
    turn: f64,
    rolls: Option<&'a HashMap<String, RollText>>,
    searching: bool, // the keyboard is in the search box
}

impl Canvas<'_> {
    fn s(&self, v: i32) -> i32 {
        (f64::from(v) * f64::from(self.k)).round_ties_even() as i32
    }

    fn sf(&self, v: i32) -> f32 {
        self.s(v) as f32
    }

    // ---- the primitives: all the Direct2D there is ----

    /// The outline as Direct2D geometry. None: it couldn't be made, and is left out of the picture.
    fn geometry(&self, path: &Path) -> Option<ID2D1PathGeometry> {
        // SAFETY: the sink is opened, written and closed here; the structures passed by pointer are locals.
        unsafe {
            let geometry = self.painter.d2d.CreatePathGeometry().ok()?;
            let sink = geometry.Open().ok()?;
            sink.BeginFigure(point(path.start.0, path.start.1), D2D1_FIGURE_BEGIN_FILLED);
            for seg in &path.segs {
                match *seg {
                    Seg::Line(x, y) => sink.AddLine(point(x, y)),
                    Seg::Bezier(b) => sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: point(b[0], b[1]),
                        point2: point(b[2], b[3]),
                        point3: point(b[4], b[5]),
                    }),
                    Seg::Arc {
                        x,
                        y,
                        rx,
                        ry,
                        large,
                        clockwise,
                    } => sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: point(x, y),
                        size: D2D_SIZE_F { width: rx, height: ry },
                        rotationAngle: 0.0,
                        sweepDirection: if clockwise {
                            D2D1_SWEEP_DIRECTION_CLOCKWISE
                        } else {
                            D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                        },
                        arcSize: if large { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                    }),
                }
            }
            sink.EndFigure(if path.closed {
                D2D1_FIGURE_END_CLOSED
            } else {
                D2D1_FIGURE_END_OPEN
            });
            sink.Close().ok()?;
            Some(geometry)
        }
    }

    fn fill_path(&self, path: &Path, c: Colour) {
        if c.a == 0 {
            return;
        }
        if let Some(geometry) = self.geometry(path) {
            // SAFETY: the brush, the geometry and the target are alive; the colour is a local.
            unsafe {
                self.brush.SetColor(&colour_f(c));
                self.rt.FillGeometry(&geometry, &self.brush, None);
            }
        }
    }

    fn stroke_path(&self, path: &Path, c: Colour, width: f32, style: Option<&ID2D1StrokeStyle>) {
        if c.a == 0 {
            return;
        }
        if let Some(geometry) = self.geometry(path) {
            // SAFETY: the brush, the geometry, the style and the target are alive; the colour is a local.
            unsafe {
                self.brush.SetColor(&colour_f(c));
                self.rt.DrawGeometry(&geometry, &self.brush, width, style);
            }
        }
    }

    /// What is drawn until `unclip` shows only inside r.
    fn clip(&self, r: RectF) {
        let r = D2D_RECT_F {
            left: r.x,
            top: r.y,
            right: r.x + r.width,
            bottom: r.y + r.height,
        };
        // SAFETY: the rectangle is a local; every clip pushed is popped by `unclip` before the paint ends.
        unsafe { self.rt.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED) };
    }

    fn unclip(&self) {
        // SAFETY: pops the clip the matching `clip` pushed.
        unsafe { self.rt.PopAxisAlignedClip() };
    }

    /// A line of text in r, shortened with "…" when it is too wide, or a wrapped paragraph. Nothing shows
    /// outside r. c must be opaque, as GDI's text is in the C# flyout: a translucent one is put over the surface.
    fn text(&self, s: &str, font: Font, c: Colour, r: Rect, align: Align) {
        if s.is_empty() || r.width <= 0 || r.height <= 0 {
            return;
        }
        let wraps = matches!(align, Align::Wrap | Align::WrapMiddle);
        let Ok(layout) = self.painter.text_layout(s, font, r.width as f32, r.height as f32, wraps) else {
            return;
        };
        let c = if c.a < 255 { over(c, self.p.surface) } else { c };
        let across = match align {
            Align::Centre => DWRITE_TEXT_ALIGNMENT_CENTER,
            Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            _ => DWRITE_TEXT_ALIGNMENT_LEADING,
        };
        let down = if align == Align::Wrap {
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR
        } else {
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER
        };
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        // SAFETY: the layout, the ellipsis sign, the brush and the target are alive; the rest are locals. A
        // setting that fails leaves the layout's default, which still draws.
        unsafe {
            let _ = layout.SetTextAlignment(across);
            let _ = layout.SetParagraphAlignment(down);
            if !wraps {
                let _ = layout.SetTrimming(&trimming, &self.painter.face(font).1);
            }
            self.brush.SetColor(&colour_f(c));
            self.rt
                .DrawTextLayout(point(r.x as f32, r.y as f32), &layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
    }

    /// A line of text that may be rolling to a new value under this name: while it rolls, each character where
    /// it is on its way, fading towards the colour under it (and its fainter trailing copy, the motion blur); at
    /// rest, the text as `text` draws it.
    fn rolled(&self, name: &str, s: &str, font: Font, (c, under): (Colour, Colour), r: Rect, align: Align) {
        let Some(roll) = self.rolls.and_then(|m| m.get(name)).filter(|roll| roll.moving()) else {
            return self.text(s, font, c, r, align);
        };
        let (c, under) = (over(c, self.p.surface), over(under, self.p.surface));
        let w = roll.width();
        let x = match align {
            Align::Right => r.right() as f32 - w,
            Align::Centre => r.x as f32 + (r.width as f32 - w) / 2.0,
            _ => r.x as f32,
        };
        let line_h = self.painter.measure("Ag", font, 0).1;
        let y = r.y as f32 + (r.height - line_h) as f32 / 2.0;
        self.clip(rf(r));
        roll.draw(x, y, line_h as f32, &mut |ch, gx, gy, alpha, smear| {
            let ch = ch.to_string();
            let cell = rect(
                gx.round() as i32,
                gy.round() as i32,
                self.painter.measure(&ch, font, 0).0 + 2,
                line_h,
            );
            if smear != 0.0 {
                let trail = rect(cell.x, cell.y + smear.round() as i32, cell.width, cell.height);
                self.text(&ch, font, mix(under, c, alpha * 0.35), trail, Align::Left);
            }
            self.text(&ch, font, mix(under, c, alpha), cell, Align::Left);
        });
        self.unclip();
    }

    // ---- shapes ----

    /// A filled rounded rectangle (`Theme.Fill`).
    fn fill(&self, r: RectF, radius: f32, c: Colour) {
        if r.width > 0.0 && r.height > 0.0 {
            self.fill_path(&round(r, radius), c);
        }
    }

    fn bar(&self, x: i32, y: i32, width: i32, height: i32, c: Colour) {
        self.fill(rf(rect(x, y, width, height)), 0.0, c);
    }

    fn dot(&self, cx: f32, cy: f32, d: f32, c: Colour) {
        if d > 0.0 {
            self.fill_path(&ellipse(rect_f(cx - d / 2.0, cy - d / 2.0, d, d)), c);
        }
    }

    /// The thickness of a card's outline and of a divider: 1 px, 2 px in high contrast.
    fn divider_width(&self) -> i32 {
        if self.p.high_contrast() {
            self.s(2).max(2)
        } else {
            1
        }
    }

    /// An outline just inside the shape, as thick as `divider_width`.
    fn outline(&self, r: RectF, radius: f32, c: Colour) {
        let w = self.divider_width() as f32;
        if r.width > w && r.height > w {
            self.stroke_path(&round(inset(r, w / 2.0, w / 2.0), (radius - w / 2.0).max(0.0)), c, w, None);
        }
    }

    /// A 16 px line icon, centred in the box.
    fn icon(&self, key: &str, b: Rect, c: Colour) {
        let u = self.sf(16) / 16.0;
        let (ox, oy) = (
            b.x as f32 + (b.width - self.s(16)) as f32 / 2.0,
            b.y as f32 + (b.height - self.s(16)) as f32 / 2.0,
        );
        for mark in icon(key, ox, oy, u) {
            match mark {
                Mark::Stroke(path) => self.stroke_path(&path, c, (1.3 * u).max(1.0), Some(&self.painter.round_stroke)),
                Mark::Fill(path) => self.fill_path(&path, c),
            }
        }
    }

    /// Busy: a faint ring with a quarter arc that turns, centred on (cx, cy), d across. alpha fades it in and out.
    fn spinner(&self, cx: f32, cy: f32, d: f32, stroke: f32, fg: Colour, alpha: f64) {
        if alpha <= 0.01 || d < 1.0 {
            return;
        }
        let r = rect_f(cx - d / 2.0, cy - d / 2.0, d, d);
        self.stroke_path(&ellipse(r), fade(fg, 0.2 * alpha), stroke, None);
        let quarter = arc(r, (self.turn * 360.0 - 90.0) as f32, 90.0);
        self.stroke_path(&quarter, fade(fg, alpha), stroke, Some(&self.painter.round_stroke));
    }

    // ---- the controls: WinUI's, drawn with the palette ----

    fn bg(&self, on: Bg) -> Colour {
        match on {
            Bg::Surface => self.p.surface,
            Bg::Card => self.p.card_solid,
            Bg::Foot if self.p.high_contrast() => self.p.surface,
            Bg::Foot => self.p.foot_solid,
            Bg::Caution => caution_fill(self.p),
        }
    }

    /// A card: its fill and its outline, 4 px corners.
    fn card_box(&self, rc: Rect) {
        // Why the solid colour: a card is always on the surface, and this way it is the palette's colour to the
        // last bit, whatever the rasteriser's rounding.
        self.fill(rf(rc), self.sf(4), self.p.card_solid);
        self.outline(rf(rc), self.sf(4), self.p.card_stroke);
    }

    /// What a subtle control shows under the mouse: a faint fill, or in high contrast an outline.
    fn subtle(&self, r: RectF, lk: Look) {
        let p = self.p;
        if lk.hover <= 0.01 {
            return;
        }
        if p.high_contrast() {
            if lk.hover > 0.5 {
                self.outline(r, self.sf(4), p.hover_stroke);
            }
        } else {
            self.fill(r, self.sf(4), fade(mix(p.subtle_hover, p.subtle_press, lk.press), lk.hover));
        }
    }

    /// A card row under the mouse: a subtle fill (its group's outer corners kept), or in high contrast an outline.
    fn card_hover(&self, rc: Rect, lk: Look, first: bool, last: bool) {
        let p = self.p;
        if lk.hover < 0.01 {
            return;
        }
        if p.high_contrast() {
            if lk.hover > 0.5 {
                self.outline(rf(rc), if first || last { self.sf(4) } else { 0.0 }, p.hover_stroke);
            }
            return;
        }
        let c = fade(mix(p.subtle_hover, p.subtle_press, lk.press), lk.hover);
        self.fill_path(&corners(rf(rc), self.sf(4), first, last), c);
    }

    /// A card row's left side: a 16 px icon in a 20 px column, the title and a description. on 0 → 1 lights the
    /// icon in the accent colour (amber for HDR). right: what the row's control takes on the right. recording: a
    /// recorder is running – the icon and a dot before the description in red.
    fn row_text(&self, rc: Rect, icon: &str, (title, desc): (&str, &str), on: f64, right: i32, lit: Lit) {
        let p = self.p;
        let (recording, hdr) = (lit == Lit::Recording, lit == Lit::Hdr);
        let bg = p.card_solid;
        let ix = rc.x + self.s(14);
        let tx = ix + self.s(20) + self.s(12);
        let tw = rc.right() - right - tx;
        let red = if p.high_contrast() { p.text1 } else { p.critical };
        let lit = if hdr && !p.high_contrast() { p.hdr_dot } else { p.accent };
        let ic = if recording { red } else { mix(p.ink(p.text2, bg), lit, on) };
        self.icon(icon, rect(ix, rc.y + (rc.height - self.s(20)) / 2, self.s(20), self.s(20)), ic);
        let top = rc.y + (rc.height - self.s(36)) / 2;
        self.text(title, Font::Body, p.ink(p.text1, bg), rect(tx, top, tw, self.s(20)), Align::Left);
        let mut dx = 0;
        if recording {
            self.dot((tx + self.s(3)) as f32, (top + self.s(28)) as f32, self.sf(6), red);
            dx = self.s(10);
        }
        let r = rect(tx + dx, top + self.s(20), tw - dx, self.s(16));
        self.text(desc, Font::Caption, p.ink(p.text2, bg), r, Align::Left);
    }

    /// WinUI's ToggleSwitch, 40 × 20: off, an outline with a 12 px knob on the left; on, the accent colour with
    /// the knob on the right. on runs 0 → 1 as it moves; hover makes the knob 14 px.
    fn toggle(&self, r: RectF, lk: Look, bg: Colour) {
        let p = self.p;
        let t = unit(lk.on);
        let radius = r.height / 2.0;
        if t < 0.99 {
            let edge = round(inset(r, 0.5, 0.5), radius - 0.5);
            self.stroke_path(&edge, fade(p.control_strong, 1.0 - t), self.sf(1).max(1.0), None);
        }
        if t > 0.01 {
            self.fill(r, radius, fade(mix(p.accent, p.accent_hover(), lk.hover), t));
        }
        let d = self.sf(12) + (self.sf(14) - self.sf(12)) * unit(lk.hover) as f32;
        let (x0, x1) = (r.x + self.sf(10), r.x + r.width - self.sf(10));
        let cx = x0 + (x1 - x0) * lk.on.clamp(-0.05, 1.05) as f32;
        self.dot(cx, r.y + r.height / 2.0, d, mix(p.ink(p.text2, bg), p.on_accent, t));
    }

    /// One item of a segmented control: the chosen one raised (ControlFill, an outline, semibold).
    fn segment(&self, rc: Rect, lk: Look, text: &str) {
        let p = self.p;
        let under = over(p.control_fill2, p.card_solid);
        let t = unit(lk.on);
        let (r, radius) = (rf(rc), self.sf(3));
        if t < 0.99 && lk.hover > 0.01 {
            if p.high_contrast() {
                if lk.hover > 0.5 {
                    self.outline(r, radius, p.hover_stroke);
                }
            } else {
                let c = fade(mix(p.subtle_hover, p.subtle_press, lk.press), lk.hover * (1.0 - t));
                self.fill(r, radius, c);
            }
        }
        if p.high_contrast() {
            if t > 0.5 {
                self.fill(r, radius, p.accent);
            }
        } else if t > 0.01 {
            self.fill(r, radius, fade(p.control_fill, t));
            let edge = round(inset(r, 0.5, 0.5), radius - 0.5);
            self.stroke_path(&edge, fade(p.control_stroke, t), 1.0, None);
        }
        let chosen = if p.high_contrast() {
            p.on_accent
        } else {
            p.ink(p.text1, over(p.control_fill, under))
        };
        let font = if t >= 0.5 { Font::Label } else { Font::Caption };
        self.text(text, font, mix(p.ink(p.text2, under), chosen, t), rc, Align::Centre);
    }

    /// WinUI's standard button: ControlFill with an outline, 4 px corners, Body text.
    fn button(&self, rc: Rect, lk: Look, bg: Colour, text: &str) {
        let p = self.p;
        let fill = mix(mix(p.control_fill, p.control_fill2, lk.hover), p.control_fill3, lk.press);
        self.fill(rf(rc), self.sf(4), fill);
        let edge = if p.high_contrast() && lk.hover > 0.5 {
            p.hover_stroke
        } else {
            p.control_stroke
        };
        self.outline(rf(rc), self.sf(4), edge);
        let under = over(fill, bg);
        let fg = mix(p.ink(p.text1, under), p.ink(p.text2, under), lk.press);
        self.text(text, Font::Body, fg, rc, Align::Centre);
    }

    /// A list row: a subtle fill under the mouse, 2 px apart from the next one. selected: WinUI's selection – a
    /// subtle fill and a 3 × 16 accent pill on its left.
    fn row_bg(&self, rc: Rect, lk: Look, selected: bool) {
        let p = self.p;
        let r = rect_f(
            rc.x as f32,
            (rc.y + self.s(2)) as f32,
            rc.width as f32,
            (rc.height - self.s(4)) as f32,
        );
        if selected {
            if p.high_contrast() {
                self.outline(r, self.sf(4), p.accent);
            } else {
                self.fill(r, self.sf(4), p.subtle_hover);
            }
            let pill = rect_f(r.x + self.sf(1), r.y + (r.height - self.sf(16)) / 2.0, self.sf(3), self.sf(16));
            self.fill(pill, self.sf(3) / 2.0, p.accent);
        }
        if lk.hover < 0.01 {
            return;
        }
        if p.high_contrast() {
            if lk.hover > 0.5 && !selected {
                self.outline(r, self.sf(4), p.hover_stroke);
            }
            return;
        }
        self.fill(r, self.sf(4), fade(mix(p.subtle_hover, p.subtle_press, lk.press), lk.hover));
    }

    /// A box of this size in the middle of rc's height, at x.
    fn mid(&self, rc: Rect, x: i32, size: i32) -> Rect {
        rect(x, rc.y + (rc.height - size) / 2, size, size)
    }

    // ---- the items ----

    fn item(&self, it: &Item, rc: Rect, lk: Look) {
        let p = self.p;
        let s = |v: i32| self.s(v);
        let sf = |v: i32| self.sf(v);
        let sbg = p.surface;
        let card = p.card_solid;
        let (t1, t2, t3) = (p.ink(p.text1, sbg), p.ink(p.text2, sbg), p.ink(p.text3, sbg));
        let caption = Font::Caption;
        match &it.draw {
            Draw::Tab { name, selected } => {
                self.subtle(rf(rc), lk);
                let fg = if *selected { t1 } else { mix(t2, t1, lk.hover * 0.6) };
                let font = if *selected { Font::Strong } else { Font::Body };
                self.text(name, font, fg, rect(rc.x, rc.y + s(6), rc.width, s(20)), Align::Centre);
                if lk.on > 0.01 {
                    // The pill grows in from the middle as a tab is chosen.
                    let pw = sf(16) * lk.on.min(1.0) as f32;
                    let pill = rect_f(
                        rc.x as f32 + (rc.width as f32 - pw) / 2.0,
                        (rc.bottom() - s(2) - s(3)) as f32,
                        pw,
                        sf(3),
                    );
                    self.fill(pill, 1.5 * self.k, p.accent);
                }
            }
            Draw::Glyph { glyph, font, on, lights } => {
                self.subtle(rf(rc), lk);
                let bg = self.bg(*on);
                let dim = p.ink(p.text2, bg);
                // Busy, the symbol fades out and a spinner takes its place.
                let fg = if *lights {
                    mix(dim, p.ink(p.text1, bg), lk.hover)
                } else {
                    mix(bg, dim, 1.0 - lk.busy)
                };
                self.text(glyph.encode_utf8(&mut [0; 4]), *font, fg, rc, Align::Centre);
                let (cx, cy) = (rc.x as f32 + rc.width as f32 / 2.0, rc.y as f32 + rc.height as f32 / 2.0);
                self.spinner(cx, cy, sf(13), (1.75 * self.k).max(1.5), dim, lk.busy);
            }
            Draw::Footer => {
                self.bar(rc.x, rc.y, rc.width, rc.height, self.bg(Bg::Foot));
                self.bar(rc.x, rc.y, rc.width, self.divider_width(), p.divider);
            }
            Draw::Section(text) => {
                self.text(
                    text,
                    Font::Strong,
                    t1,
                    rect(rc.x, rc.bottom() - s(24), rc.width, s(20)),
                    Align::Left,
                );
            }
            Draw::Status {
                title,
                sub,
                notice,
                text_w,
                notice_h,
            } => {
                let x = rc.x + s(4);
                self.rolled("title", title, Font::Title, (t1, sbg), rect(x, rc.y, *text_w, s(28)), Align::Left);
                self.rolled("sub", sub, caption, (t2, sbg), rect(x, rc.y + s(28), *text_w, s(16)), Align::Left);
                if let Some(notice) = notice {
                    self.text(notice, caption, t2, rect(x, rc.y + s(50), *text_w, *notice_h), Align::Wrap);
                }
            }
            Draw::Group { rows } => {
                self.card_box(rc);
                let (dw, rh) = (self.divider_width(), rc.height / rows.max(&1));
                for i in 1..*rows {
                    self.bar(rc.x + dw, rc.y + i * rh, rc.width - 2 * dw, dw, p.divider);
                }
            }
            Draw::Layer { layer, value_w } => {
                let (hdr, vw) = (layer.key == "hdr", *value_w);
                let marker = hdr && layer.active;
                let ix = rc.x + s(14);
                let tx = ix + s(20) + s(12);
                let tw = rc.right() - s(12) - vw - s(12) - tx;
                let on = unit(lk.on);
                let lit = if hdr && !p.high_contrast() { p.hdr_dot } else { p.accent };
                self.icon(layer.key, self.mid(rc, ix, s(20)), mix(p.ink(p.text3, card), lit, on));
                let ty = rc.y + (rc.height - s(36)) / 2;
                let title = mix(p.ink(p.text2, card), p.ink(p.text1, card), on);
                self.text(layer.title, Font::Body, title, rect(tx, ty, tw, s(20)), Align::Left);
                self.text(
                    &layer.desc,
                    caption,
                    p.ink(p.text2, card),
                    rect(tx, ty + s(20), tw, s(16)),
                    Align::Left,
                );
                let vx = rc.right() - s(12) - vw;
                if marker {
                    self.hdr_mark(rect(vx, rc.y + (rc.height - s(20)) / 2, vw, s(20)), card);
                } else {
                    let token = if layer.value == NO_VALUE { p.text3 } else { p.text2 };
                    self.text(
                        &layer.value,
                        caption,
                        p.ink(token, card),
                        rect(vx, rc.y, vw, rc.height),
                        Align::Right,
                    );
                }
            }
            Draw::Paused { hotkey, resume_w } => {
                let fill = caution_fill(p);
                let hc = p.high_contrast();
                self.fill(rf(rc), sf(4), fill);
                self.outline(rf(rc), sf(4), if hc { p.text1 } else { p.card_stroke });
                let ix = rc.x + s(14);
                let tx = ix + s(20) + s(12);
                let tw = rc.right() - s(12) - resume_w - s(12) - tx;
                self.icon("pause", self.mid(rc, ix, s(20)), if hc { p.text1 } else { p.caution });
                let ty = rc.y + (rc.height - s(36)) / 2;
                let strong = p.ink(p.text1, fill);
                self.text(
                    "Paused · nothing switches",
                    Font::Strong,
                    strong,
                    rect(tx, ty, tw, s(20)),
                    Align::Left,
                );
                let line = format!("{hotkey} resumes, from anywhere");
                self.text(&line, caption, p.ink(p.text2, fill), rect(tx, ty + s(20), tw, s(16)), Align::Left);
            }
            Draw::Button { text, on } => self.button(rc, lk, self.bg(*on), text),
            Draw::Tile {
                icon,
                label,
                desc,
                state,
                state_w,
                first,
                last,
                recording,
                hdr,
            } => {
                self.card_hover(rc, lk, *first, *last);
                let right = s(12) + s(40) + s(12) + state_w + s(4);
                let lit = match (*recording, *hdr) {
                    (true, _) => Lit::Recording,
                    (_, true) => Lit::Hdr,
                    _ => Lit::Accent,
                };
                self.row_text(rc, icon, (label, desc), lk.on, right, lit);
                let tg = rect_f(
                    (rc.right() - s(12) - s(40)) as f32,
                    rc.y as f32 + (rc.height - s(20)) as f32 / 2.0,
                    sf(40),
                    sf(20),
                );
                // The state in words too, as Windows' own settings do: a switch alone doesn't say which side is on.
                let words = rect(tg.x as i32 - s(12) - state_w, rc.y, *state_w, rc.height);
                let name = it.key.as_deref().unwrap_or("");
                self.rolled(name, state, Font::Body, (p.ink(p.text1, card), card), words, Align::Right);
                self.toggle(tg, lk, card);
            }
            Draw::Row {
                icon,
                title,
                desc,
                right,
                value,
            } => {
                self.row_text(rc, icon, (title, desc), 0.0, *right, Lit::Accent);
                if let Some((text, inset, width)) = value {
                    let r = rect(rc.right() - inset - width, rc.y, *width, rc.height);
                    self.text(text, caption, p.ink(p.text2, card), r, Align::Right);
                }
            }
            Draw::Trough => {
                self.fill(rf(rc), sf(4), p.control_fill2);
                self.outline(rf(rc), sf(4), p.control_stroke);
            }
            Draw::Segment(text) => self.segment(rc, lk, text),
            Draw::Note { text, w, h } => {
                let ink = p.ink(p.text2, self.bg(Bg::Foot));
                self.icon("update", self.mid(rc, rc.x, s(20)), ink);
                self.text(
                    text,
                    caption,
                    ink,
                    rect(rc.x + s(28), rc.y + (rc.height - h) / 2, *w, *h),
                    Align::Wrap,
                );
            }
            Draw::Label {
                text,
                font,
                ink,
                on,
                align,
            } => {
                let token = match ink {
                    Ink::Text2 => p.text2,
                    Ink::Text3 => p.text3,
                };
                // The footer's line rolls (the games counted, the file named).
                let (fg, under) = (p.ink(token, self.bg(*on)), self.bg(*on));
                let name = if *on == Bg::Foot { "foot" } else { "" };
                self.rolled(name, text, *font, (fg, under), rc, *align);
            }
            Draw::Update { label, on } => self.update_button(rc, lk, self.bg(*on), label),
            Draw::BackGames => {
                self.subtle(rf(rc), lk);
                let fg = mix(t2, t1, lk.hover);
                self.icon("back", self.mid(rc, rc.x + s(8), s(16)), fg);
                let r = rect(rc.x + s(8) + s(16) + s(6), rc.y, rc.width - s(30), rc.height);
                self.text("Games", Font::Body, fg, r, Align::Left);
            }
            Draw::BackArrow => {
                self.subtle(rf(rc), lk);
                self.icon("back", self.mid(rc, rc.x + (rc.width - s(16)) / 2, s(16)), t1);
            }
            Draw::Head { head, right, right_w } => {
                self.text(head, Font::Strong, t1, rect(rc.x, rc.y, rc.width - right_w, rc.height), Align::Left);
                let r = rect(rc.right() - right_w, rc.y, *right_w, rc.height);
                self.text(right, caption, t2, r, Align::Right);
            }
            Draw::Search {
                text,
                placeholder,
                clear_w,
                text_w,
            } => {
                let (active, hc) = (self.searching, p.high_contrast());
                let fill = match (active, hc) {
                    (true, true) => p.surface,
                    (true, false) => over(p.card, p.surface),
                    _ => mix(p.control_fill, p.control_fill2, lk.hover),
                };
                self.fill(rf(rc), sf(4), fill);
                let edge = if hc && (lk.hover > 0.5 || active) {
                    p.hover_stroke
                } else {
                    p.control_stroke
                };
                self.outline(rf(rc), sf(4), edge);
                // The underline: 1 px ControlStrongStroke, 2 px accent while typing into it. It follows the
                // box's round corners: the box's shape, shown only in the underline's strip.
                let uh = if active { s(2).max(2) } else { 1 };
                self.clip(rf(rect(rc.x, rc.bottom() - uh, rc.width, uh)));
                self.fill(rf(rc), sf(4), if active { p.accent } else { p.control_strong });
                self.unclip();
                let bg = over(fill, sbg);
                self.icon("search", self.mid(rc, rc.x + s(10), s(16)), p.ink(p.text3, bg));
                let tr = rect(rc.x + s(10) + s(16) + s(8), rc.y, rc.width - s(34) - s(10) - clear_w, rc.height - 1);
                if text.is_empty() {
                    self.text(placeholder, Font::Body, p.ink(p.text3, bg), tr, Align::Left);
                } else {
                    self.text(text, Font::Body, p.ink(p.text1, bg), tr, Align::Left);
                }
                if active {
                    let caret = tr.x + tr.width.min(*text_w) + 1;
                    self.bar(caret, rc.y + s(7), s(1).max(1), rc.height - s(14), p.ink(p.text1, bg));
                }
            }
            Draw::SearchClear => {
                self.subtle(inset(rf(rc), sf(4), sf(4)), lk);
                let ink = p.ink(p.text2, over(p.control_fill, sbg));
                self.icon("clear", self.mid(rc, rc.x + (rc.width - s(16)) / 2, s(16)), ink);
            }
            Draw::GameRow {
                name,
                recipe,
                name_w,
                run_w,
            } => {
                self.row_bg(rc, lk, false);
                let l = s(12);
                let chev_off = rc.width - l - s(16);
                let tw = chev_off - s(10) - s(40) - s(12) - l;
                let (tx, top) = (rc.x + l, rc.y + (rc.height - s(36)) / 2);
                self.text(name, Font::Body, t1, rect(tx, top, *name_w, s(20)), Align::Left);
                if *run_w > 0 {
                    let amber = p.ink(if p.high_contrast() { p.accent } else { p.hdr_text }, sbg);
                    let r = rect(tx + name_w, top + s(1), *run_w, s(20));
                    self.text(" · running", caption, amber, r, Align::Left);
                }
                self.text(recipe, caption, t2, rect(tx, top + s(20), tw, s(16)), Align::Left);
                self.icon("chev", self.mid(rc, rc.x + chev_off, s(16)), mix(t3, t1, lk.hover));
            }
            Draw::Switch => {
                let r = rect_f((rc.x + s(4)) as f32, rc.y as f32 + (rc.height - s(20)) as f32 / 2.0, sf(40), sf(20));
                self.toggle(r, lk, sbg);
            }
            Draw::Title {
                name,
                subline,
                sub_w,
                run_w,
            } => {
                let x = rc.x + s(4);
                self.text(name, Font::Title, t1, rect(x, rc.y, rc.width - s(8), s(28)), Align::Left);
                self.text(subline, caption, t2, rect(x, rc.y + s(28), *sub_w, s(16)), Align::Left);
                if *run_w > 0 {
                    let amber = p.ink(if p.high_contrast() { p.accent } else { p.hdr_text }, sbg);
                    let r = rect(x + sub_w, rc.y + s(28), *run_w, s(16));
                    self.text(" · running", caption, amber, r, Align::Left);
                }
            }
            Draw::Hint { text, text_h } => {
                let (fill, hc) = (caution_fill(p), p.high_contrast());
                self.fill(rf(rc), sf(4), fill);
                self.outline(rf(rc), sf(4), if hc { p.text1 } else { p.card_stroke });
                let sign = rect(rc.x + s(14), rc.y + s(12), s(20), s(20));
                self.icon("info", sign, if hc { p.text1 } else { p.caution });
                let tx = s(14) + s(20) + s(12);
                let r = rect(rc.x + tx, rc.y + (rc.height - text_h) / 2, rc.width - tx - s(12), *text_h);
                self.text(text, caption, p.ink(p.text1, fill), r, Align::Wrap);
            }
            Draw::PageRow { card: c, opens, value_w } => {
                let enabled = it.click.is_some();
                if enabled {
                    self.card_hover(rc, lk, true, true);
                }
                let chev_w = if *opens { s(16) + s(8) } else { 0 };
                let ix = rc.x + s(14);
                let tx = ix + s(20) + s(12);
                let tw = rc.right() - s(12) - chev_w - value_w - s(12) - tx;
                let dim = p.ink(p.text_disabled, card);
                let off = !enabled && *opens; // it can't be changed now: dimmed
                let ic = if off {
                    dim
                } else {
                    mix(p.ink(p.text2, card), p.accent, unit(lk.on))
                };
                self.icon(c.key, self.mid(rc, ix, s(20)), ic);
                let ty = rc.y + (rc.height - s(36)) / 2;
                let title = if off { dim } else { p.ink(p.text1, card) };
                self.text(c.title, Font::Body, title, rect(tx, ty, tw, s(20)), Align::Left);
                self.text(&c.desc, caption, p.ink(p.text2, card), rect(tx, ty + s(20), tw, s(16)), Align::Left);
                let value = if off { dim } else { p.ink(p.text2, card) };
                let vr = rect(rc.right() - s(12) - chev_w - value_w, rc.y, *value_w, rc.height);
                self.text(&c.value, caption, value, vr, Align::Right);
                if *opens {
                    let chev = if enabled {
                        mix(p.ink(p.text3, card), p.ink(p.text1, card), lk.hover)
                    } else {
                        dim
                    };
                    self.icon("chev", self.mid(rc, rc.right() - s(12) - s(16), s(16)), chev);
                }
            }
            Draw::OpenCard { row_h } => {
                self.card_box(rc);
                if rc.height > *row_h {
                    let dw = self.divider_width();
                    self.bar(rc.x + dw, rc.y + row_h, rc.width - 2 * dw, dw, p.divider);
                }
            }
            Draw::Bright { level, hdr, open, value_w } => {
                self.card_hover(rc, lk, true, !open);
                let right = s(12) + s(16) + s(8) + value_w + s(12);
                let own = if *level >= 0 { 1.0 } else { 0.0 };
                self.row_text(
                    rc,
                    "bright",
                    ("SDR brightness", brightness_desc(*level, *hdr)),
                    own,
                    right,
                    Lit::Accent,
                );
                let vr = rect(rc.right() - s(12) - s(16) - s(8) - value_w, rc.y, *value_w, rc.height);
                self.text(&brightness_text(*level), caption, p.ink(p.text2, card), vr, Align::Right);
                let chev = mix(p.ink(p.text3, card), p.ink(p.text1, card), lk.hover);
                let sign = if *open { "up" } else { "down" };
                self.icon(sign, self.mid(rc, rc.right() - s(12) - s(16), s(16)), chev);
            }
            Draw::Slider { level, windows, nits_w } => {
                let own = *level >= 0;
                let cy = rc.y as f32 + rc.height as f32 / 2.0;
                let (tx0, tw) = ((rc.x + s(9)) as f32, (rc.width - s(18)) as f32);
                let at = tx0 + tw * slider_fraction(*level, *windows) as f32;
                self.fill(rect_f(tx0, cy - sf(2), tw, sf(4)), sf(2), p.control_strong);
                if own {
                    self.fill(rect_f(tx0, cy - sf(2), at - tx0, sf(4)), sf(2), p.accent);
                }
                // The thumb's 1 px outline.
                let edge = if p.high_contrast() { p.text1 } else { over(p.control_stroke, card) };
                self.dot(at, cy, sf(18) + 2.0, edge);
                self.dot(at, cy, sf(18), p.surface);
                let inner = sf(12) + (sf(14) - sf(12)) * unit(lk.hover) as f32;
                self.dot(at, cy, inner, if own { p.accent } else { p.ink(p.text3, card) });
                // What the thumb's place means; for Windows' own, dimmed: the level Windows has now.
                let shown = if own { *level } else { step_brightness(-1, *windows, 0) };
                let ink = p.ink(if own { p.text2 } else { p.text3 }, card);
                let r = rect(rc.right() + s(8), rc.y, *nits_w, rc.height);
                self.text(&format!("{} nits", brightness_nits(shown)), caption, ink, r, Align::Right);
            }
            Draw::Check(label) => {
                // WinUI's CheckBox: a 20 px box (the accent with a tick when checked) and its label.
                let b = rect_f((rc.x + s(4)) as f32, rc.y as f32 + (rc.height - s(20)) as f32 / 2.0, sf(20), sf(20));
                let t = unit(lk.on);
                if t < 0.99 {
                    self.fill(b, sf(4), fade(mix(p.control_fill2, p.control_fill3, lk.hover), 1.0 - t));
                    let edge = round(inset(b, 0.5, 0.5), sf(4) - 0.5);
                    self.stroke_path(&edge, fade(p.control_strong, 1.0 - t), sf(1).max(1.0), None);
                }
                // Why ties to even: the tick's box is rounded with .NET's Rectangle.Round.
                let whole = rect(b.x as i32, b.y.round_ties_even() as i32, s(20), s(20));
                if t > 0.01 {
                    self.fill(b, sf(4), fade(mix(p.accent, p.accent_hover(), lk.hover), t));
                    self.icon("check", whole, mix(card, p.on_accent, t));
                }
                let x = whole.right() + s(8);
                self.text(
                    label,
                    Font::Body,
                    p.ink(p.text1, card),
                    rect(x, rc.y, rc.right() - x, rc.height),
                    Align::Left,
                );
            }
            Draw::Preview {
                picture,
                stretched,
                line1,
                line2,
            } => {
                // The screen: dark in every mode, as a screen is; in high contrast the window colours.
                let hc = p.high_contrast();
                let (screen, line, ink) = if hc {
                    (p.surface, p.accent, p.text1)
                } else {
                    (SCREEN, SCREEN_LINE, WHITE)
                };
                let r = rf(rc);
                self.fill(r, sf(4), screen);
                self.outline(r, sf(4), if hc { p.text1 } else { p.control_stroke });
                let on = |f: RectF| rect_f(r.x + f.x * r.width, r.y + f.y * r.height, f.width * r.width, f.height * r.height);
                let area = on(picture.area);
                if *stretched {
                    // The game's own resolution at its own size, which the GPU stretches over the area: stripes.
                    let own = on(picture.stretch);
                    let stripe = if hc { fade(p.text2, 0.3) } else { SCREEN_STRIPE };
                    self.clip(own);
                    let mut x = own.x;
                    while x < own.x + own.width {
                        self.fill(rect_f(x, own.y, sf(5), own.height), 0.0, stripe);
                        x += sf(10).max(1.0); // never 0: at a tiny scale the stripes would never end
                    }
                    self.unclip();
                    let (right, bottom) = (own.x + own.width - 1.0, own.y + own.height - 1.0);
                    let edge = lines(&[(own.x, own.y), (right, own.y), (right, bottom), (own.x, bottom)], true);
                    self.stroke_path(&edge, fade(line, 0.55), 1.0, Some(&self.painter.dashed));
                }
                if area.width > 1.0 && area.height > 1.0 {
                    let half = 0.75 * self.k;
                    self.stroke_path(&round(inset(area, half, half), sf(2)), line, (1.5 * self.k).max(1.5), None);
                }
                let lh = s(16);
                let ly = rc.y + (rc.height - if line2.is_some() { 2 * lh } else { lh }) / 2;
                self.text(line1, caption, ink, rect(rc.x, ly, rc.width, lh), Align::Centre);
                if let Some(line2) = line2 {
                    self.text(line2, caption, ink, rect(rc.x, ly + lh, rc.width, lh), Align::Centre);
                }
            }
            Draw::Pick(name) => {
                self.row_bg(rc, lk, false);
                let l = s(12);
                let r = rect(rc.x + l, rc.y, rc.width - 2 * l - s(24), rc.height);
                self.text(&format!("{name}.exe"), Font::Body, t1, r, Align::Left);
                self.icon("chev", self.mid(rc, rc.right() - l - s(16), s(16)), mix(t3, t1, lk.hover));
            }
            Draw::ModeRow {
                label,
                detail,
                selected,
                only,
            } => {
                // A size the display has at other rates only: shown, said, greyed.
                let off = p.ink(p.text_disabled, sbg);
                if !only {
                    self.row_bg(rc, lk, *selected);
                }
                let l = s(12);
                let (c1, c2) = if *only { (off, off) } else { (t1, t2) };
                self.text(label, Font::Body, c1, rect(rc.x + l, rc.y, s(130), rc.height), Align::Left);
                let r = rect(rc.x + l + s(130), rc.y, rc.width - 2 * l - s(130), rc.height);
                self.text(detail, caption, c2, r, Align::Right);
            }
        }
    }

    /// HDR's marker on Live's HDR layer: a small amber dot and "ON" in amber on a faint amber fill – the one place
    /// amber is used. In high contrast the word carries it, in an outline.
    fn hdr_mark(&self, r: Rect, bg: Colour) {
        let p = self.p;
        if p.high_contrast() {
            self.outline(rf(r), self.sf(4), p.text1);
        } else {
            self.fill(rf(r), self.sf(4), p.hdr_soft);
        }
        let under = over(p.hdr_soft, bg);
        let cx = (r.x + self.s(6) + self.s(3)) as f32;
        self.dot(cx, r.y as f32 + r.height as f32 / 2.0, self.sf(6), p.hdr_dot);
        let word = rect(r.x + self.s(6) + self.s(6) + self.s(5), r.y, r.width - self.s(17), r.height);
        self.text("ON", Font::Label, p.ink(p.hdr_text, under), word, Align::Left);
    }

    /// The update button, at the right of rc. An accent (primary) button while it waits for a click; once clicked
    /// a standard button around a spinner, its label the step of the update; a failure gives it a nudge.
    fn update_button(&self, rc: Rect, lk: Look, bg: Colour, label: &str) {
        let p = self.p;
        let (spin, gap) = (self.sf(16), self.sf(8));
        let b = unit(lk.busy) as f32;
        let text_w = self.painter.measure(label, Font::Strong, 0).0;
        // Busy, it is never narrower than its text is right now.
        let need = if lk.on > 0.01 {
            text_w as f32 + b * (spin + gap) + self.sf(36) - b * self.sf(6)
        } else {
            0.0
        };
        let w = (lk.width as f32).max(need).min(rc.width as f32).max(rc.height as f32);
        let pill = rect_f(rc.right() as f32 - w + lk.shake as f32, rc.y as f32, w, rc.height as f32);
        let primary = mix(mix(p.accent, p.accent_hover(), lk.hover), p.accent_press(), lk.press);
        let standard = mix(mix(p.control_fill, p.control_fill2, lk.hover), p.control_fill3, lk.press);
        let fill = mix(primary, standard, lk.on);
        self.fill(pill, self.sf(4), fill);
        self.outline(pill, self.sf(4), fade(p.control_stroke, lk.on));
        let under = over(fill, bg);
        let fg = mix(p.ink(p.on_accent, under), p.ink(p.text1, under), lk.on);
        let x = pill.x + (pill.width - (b * (spin + gap) + text_w as f32)) / 2.0;
        let cy = pill.y + pill.height / 2.0;
        self.spinner(
            x + spin / 2.0,
            cy,
            spin * (0.6 + 0.4 * b),
            (2.0 * self.k).max(1.5),
            fg,
            f64::from(b),
        );
        let tx = (x + b * (spin + gap)).round_ties_even() as i32;
        self.rolled(
            "update",
            label,
            Font::Strong,
            (fg, under),
            rect(tx, rc.y, text_w + 1, rc.height),
            Align::Left,
        );
    }

    /// Windows' focus visual round the item the keyboard is on: an outer 2 px ring in FocusOuter and an inner
    /// 1 px ring in FocusInner, so it shows on any background. Round a control, just outside it; on a row, just
    /// inside. A text box shows the focus with its accent underline and caret instead.
    fn focus_ring(&self, it: &Item, at: Rect, list: Rect) {
        let p = self.p;
        if (it.click.is_none() && !it.listed) || it.key.as_deref() == Some("search") {
            return;
        }
        let (o, i) = (self.sf(2).max(2.0), self.sf(1).max(1.0));
        let mut radius = if it.radius > 0 { it.radius as f32 } else { self.sf(4) };
        let mut edge = rf(at);
        if !it.ring_inside {
            edge = inset(edge, -(o + i), -(o + i));
            radius += o + i;
        }
        if it.scrolls {
            self.clip(rf(list));
        }
        let outer = round(inset(edge, o / 2.0, o / 2.0), (radius - o / 2.0).max(0.0));
        self.stroke_path(&outer, p.focus_outer, o, None);
        let inner = round(inset(edge, o + i / 2.0, o + i / 2.0), (radius - o - i / 2.0).max(0.0));
        self.stroke_path(&inner, p.focus_inner, i, None);
        if it.scrolls {
            self.unclip();
        }
    }

    /// Where Windows doesn't draw the border (Windows 10, square corners), a 1 px one in the flyout's stroke
    /// colour; in high contrast always, 2 px in the window text colour.
    fn border(&self, width: i32, height: i32, win11: bool) {
        let p = self.p;
        if win11 && !p.high_contrast() {
            return;
        }
        let (w, c) = if p.high_contrast() {
            (self.sf(2).max(2.0), p.stroke)
        } else {
            (1.0, over(p.stroke, p.surface))
        };
        let r = inset(rect_f(0.0, 0.0, width as f32, height as f32), w / 2.0, w / 2.0);
        let radius = if win11 { (self.sf(8) - w / 2.0).max(0.0) } else { 0.0 };
        self.stroke_path(&round(r, radius), c, w, None);
    }
}
