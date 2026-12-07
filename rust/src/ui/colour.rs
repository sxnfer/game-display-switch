//! The flyout's colours: Windows 11's own flyout look. Solid, in the Windows mode (light or dark, the mode the
//! taskbar and the system flyouts use, not the apps' mode), with the user's accent colour for what is on, and
//! Windows' high-contrast colours when high contrast is on. The values are WinUI's theme resources (the names in the
//! comments).
//!
//! Amber keeps one meaning: HDR. It marks HDR only (the status card's marker), never something that is merely on.
//!
//! Text is drawn in the opaque colour a translucent token makes over what it sits on (`over`), worked out once per
//! surface, so a line of text looks the same whatever draws it.

/// Alpha, red, green, blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Colour {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

pub const fn rgb(r: u8, g: u8, b: u8) -> Colour {
    Colour { a: 255, r, g, b }
}

/// The tray icon's two colours (Theme.Amber, Theme.Grey): amber while HDR is on, grey in SDR.
pub const AMBER: Colour = rgb(255, 170, 0);
pub const GREY: Colour = rgb(142, 142, 147);

/// 0xAARRGGBB.
const fn argb(v: u32) -> Colour {
    Colour {
        a: (v >> 24) as u8,
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    }
}

/// .NET's `Color.Transparent`: clear, and white underneath, which shows while it is mixed with another colour.
const TRANSPARENT: Colour = argb(0x00FF_FFFF);

// Why: .NET's Math.Round, which the C# colours are worked out with, rounds a half to the even number.
fn channel(v: f64) -> u8 {
    v.round_ties_even() as u8
}

/// a → b as t goes 0 → 1, alpha included. A spring's overshoot (t past 1) is cut off.
pub fn mix(a: Colour, b: Colour, t: f64) -> Colour {
    let t = t.clamp(0.0, 1.0);
    let ch = |a: u8, b: u8| channel(f64::from(a) + (f64::from(b) - f64::from(a)) * t);
    Colour {
        a: ch(a.a, b.a),
        r: ch(a.r, b.r),
        g: ch(a.g, b.g),
        b: ch(a.b, b.b),
    }
}

pub fn fade(c: Colour, alpha: f64) -> Colour {
    Colour {
        a: channel(f64::from(c.a) * alpha.clamp(0.0, 1.0)),
        ..c
    }
}

/// A translucent colour over an opaque one: the opaque colour that shows.
pub fn over(top: Colour, under: Colour) -> Colour {
    let a = f64::from(top.a) / 255.0;
    let ch = |top: u8, under: u8| channel(f64::from(top) * a + f64::from(under) * (1.0 - a));
    rgb(ch(top.r, under.r), ch(top.g, under.g), ch(top.b, under.b))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dark,
    Light,
    HighContrast,
}

/// High contrast wins; otherwise SystemUsesLightTheme (a DWORD, 1 light, 0 dark). Missing, or not a DWORD (`None`):
/// light, Windows' default.
pub fn mode_for(high_contrast: bool, system_uses_light_theme: Option<u32>) -> Kind {
    match (high_contrast, system_uses_light_theme) {
        (true, _) => Kind::HighContrast,
        (false, Some(0)) => Kind::Dark,
        (false, _) => Kind::Light,
    }
}

/// Windows 11's default blue, as AccentPalette holds it: Light3, Light2, Light1, Accent, Dark1, Dark2, Dark3.
pub const DEFAULT_ACCENT: [Colour; 7] = [
    rgb(0x99, 0xEB, 0xFF),
    rgb(0x4C, 0xC2, 0xFF),
    rgb(0x00, 0x91, 0xF8),
    rgb(0x00, 0x78, 0xD4),
    rgb(0x00, 0x5F, 0xB8),
    rgb(0x00, 0x42, 0x75),
    rgb(0x00, 0x26, 0x42),
];

/// The 7 shades in AccentPalette (32 bytes: 8 entries of R, G, B, A; the last one unused), opaque. Missing or short
/// data: the default blue.
pub fn parse_accent(data: &[u8]) -> [Colour; 7] {
    if data.len() < 28 {
        return DEFAULT_ACCENT;
    }
    std::array::from_fn(|i| rgb(data[4 * i], data[4 * i + 1], data[4 * i + 2]))
}

/// Windows' system colours, which a contrast theme sets: all that high contrast is drawn with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SystemColours {
    pub window: Colour,
    pub window_text: Colour,
    pub highlight: Colour,
    pub highlight_text: Colour,
    pub gray_text: Colour,
    pub button_face: Colour,
    pub control_text: Colour,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub mode: Kind,
    pub surface: Colour, // the flyout itself (the solid fallback of its acrylic)
    pub stroke: Colour,  // SurfaceStrokeColorFlyout: its 1 px border where Windows doesn't draw one
    pub text1: Colour,   // TextFillColorPrimary … Disabled
    pub text2: Colour,
    pub text3: Colour,
    pub text_disabled: Colour,
    pub card: Colour, // CardBackgroundFillColorDefault, CardStrokeColorDefault
    pub card_stroke: Colour,
    pub control_fill: Colour, // ControlFillColor Default, Secondary (hover), Tertiary (pressed)
    pub control_fill2: Colour,
    pub control_fill3: Colour,
    pub control_stroke: Colour, // ControlStrokeColorDefault, ControlStrongStrokeColorDefault
    pub control_strong: Colour,
    pub subtle_hover: Colour, // SubtleFillColor Secondary, Tertiary
    pub subtle_press: Colour,
    pub divider: Colour,     // DividerStrokeColorDefault
    pub focus_outer: Colour, // FocusStrokeColor Outer, Inner
    pub focus_inner: Colour,
    pub success: Colour, // SystemFillColor …
    pub caution: Colour,
    pub critical: Colour,
    pub on_accent: Colour, // TextOnAccentFillColorPrimary
    pub accent: Colour,    // AccentFillColorDefault, AccentTextFillColorPrimary
    pub accent_text: Colour,
    pub hdr_dot: Colour, // the HDR marker: dot, text, and the fill behind the text
    pub hdr_text: Colour,
    pub hdr_soft: Colour,
    pub hover_stroke: Colour, // high contrast only: what hover draws instead of a fill
    pub stroke_width: f32,    // 1, or 2 in high contrast
    // Opaque, for text: a card on the surface, and the footer bar on it.
    pub card_solid: Colour,
    pub foot_solid: Colour,
}

impl Palette {
    pub fn high_contrast(&self) -> bool {
        self.mode == Kind::HighContrast
    }

    pub fn accent_hover(&self) -> Colour {
        fade(self.accent, 0.9)
    }

    pub fn accent_press(&self) -> Colour {
        fade(self.accent, 0.8)
    }

    /// A text token as an opaque colour over this (opaque) background.
    pub fn ink(&self, token: Colour, under: Colour) -> Colour {
        over(token, under)
    }

    /// The tokens for a mode. accent: the 7 shades (`parse_accent`; fewer: the default blue); high contrast takes
    /// Windows' system colours instead.
    pub fn for_mode(mode: Kind, accent: &[Colour], system: &SystemColours) -> Palette {
        let accent = if accent.len() < 7 { &DEFAULT_ACCENT } else { accent };
        let h = argb;
        let mut p = match mode {
            Kind::HighContrast => return Palette::high_contrast_from(system),
            Kind::Dark => Palette {
                mode,
                surface: h(0xFF2C_2C2C),
                stroke: h(0x3300_0000),
                text1: h(0xFFFF_FFFF),
                text2: h(0xC5FF_FFFF),
                text3: h(0x87FF_FFFF),
                text_disabled: h(0x5DFF_FFFF),
                card: h(0x0DFF_FFFF),
                card_stroke: h(0x1900_0000),
                control_fill: h(0x0FFF_FFFF),
                control_fill2: h(0x15FF_FFFF),
                control_fill3: h(0x08FF_FFFF),
                control_stroke: h(0x12FF_FFFF),
                control_strong: h(0x8BFF_FFFF),
                subtle_hover: h(0x0FFF_FFFF),
                subtle_press: h(0x0AFF_FFFF),
                divider: h(0x15FF_FFFF),
                focus_outer: h(0xFFFF_FFFF),
                focus_inner: h(0xB300_0000),
                success: h(0xFF6C_CB5F),
                caution: h(0xFFFC_E100),
                critical: h(0xFFFF_99A4),
                on_accent: h(0xFF00_0000),
                accent: accent[1], // Light2, Light3
                accent_text: accent[0],
                hdr_dot: h(0xFFF0_A020),
                hdr_text: h(0xFFFF_C35C),
                hdr_soft: h(0x24F0_A020),
                hover_stroke: Colour::default(),
                stroke_width: 1.0,
                card_solid: Colour::default(),
                foot_solid: Colour::default(),
            },
            Kind::Light => Palette {
                mode,
                surface: h(0xFFF9_F9F9),
                stroke: h(0x0F00_0000),
                text1: h(0xE400_0000),
                text2: h(0x9E00_0000),
                text3: h(0x7200_0000),
                text_disabled: h(0x5C00_0000),
                card: h(0xB3FF_FFFF),
                card_stroke: h(0x0F00_0000),
                control_fill: h(0xB3FF_FFFF),
                control_fill2: h(0x80F9_F9F9),
                control_fill3: h(0x4DF9_F9F9),
                control_stroke: h(0x0F00_0000),
                control_strong: h(0x7200_0000),
                subtle_hover: h(0x0900_0000),
                subtle_press: h(0x0600_0000),
                divider: h(0x0F00_0000),
                focus_outer: h(0xE400_0000),
                focus_inner: h(0xB3FF_FFFF),
                success: h(0xFF0F_7B0F),
                caution: h(0xFF9D_5D00),
                critical: h(0xFFC4_2B1C),
                on_accent: h(0xFFFF_FFFF),
                accent: accent[4], // Dark1, Dark2
                accent_text: accent[5],
                hdr_dot: h(0xFFF0_A020),
                hdr_text: h(0xFF9D_5D00),
                hdr_soft: h(0x2EF0_A020),
                hover_stroke: Colour::default(),
                stroke_width: 1.0,
                card_solid: Colour::default(),
                foot_solid: Colour::default(),
            },
        };
        p.card_solid = over(p.card, p.surface);
        p.foot_solid = over(p.control_fill2, p.surface);
        p
    }

    /// High contrast: Windows' system colours only, 2 px borders, no accent and no amber: the highlight colour
    /// marks what is on, words mark HDR.
    pub fn high_contrast_from(s: &SystemColours) -> Palette {
        let (win, text) = (s.window, s.window_text);
        Palette {
            mode: Kind::HighContrast,
            surface: win,
            stroke: text,
            text1: text,
            text2: text,
            text3: text,
            text_disabled: s.gray_text,
            card: win,
            card_stroke: text,
            control_fill: s.button_face,
            control_fill2: s.button_face,
            control_fill3: s.button_face,
            control_stroke: s.control_text,
            control_strong: text,
            subtle_hover: TRANSPARENT,
            subtle_press: TRANSPARENT,
            divider: text,
            focus_outer: text,
            focus_inner: win,
            success: text,
            caution: text,
            critical: text,
            on_accent: s.highlight_text,
            accent: s.highlight,
            accent_text: s.highlight,
            hdr_dot: text,
            hdr_text: text,
            hdr_soft: TRANSPARENT, // HDR says so in words ("HDR ON")
            hover_stroke: s.highlight,
            stroke_width: 2.0,
            card_solid: over(win, win),
            foot_solid: over(s.button_face, win),
        }
    }

    /// The render harness's made-up Windows (`--render-flyout`): "dark", "light" or "hc" (a contrast theme like
    /// Windows' "Night sky"), with the default accent.
    pub fn sample(theme: &str) -> Palette {
        match theme {
            "hc" => Palette::high_contrast_from(&NIGHT_SKY),
            "light" => Palette::for_mode(Kind::Light, &DEFAULT_ACCENT, &NIGHT_SKY),
            _ => Palette::for_mode(Kind::Dark, &DEFAULT_ACCENT, &NIGHT_SKY),
        }
    }
}

/// The palette Windows asks for now: high contrast, the Windows (not app) mode and the accent colour (C#
/// `Palette.Load`). What can't be read is Windows' default.
#[cfg(windows)]
pub fn load() -> Palette {
    use std::ffi::c_void;
    use windows::core::w;
    use windows::Win32::Graphics::Gdi::{
        GetSysColor, COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT,
        SYS_COLOR_INDEX,
    };
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD};
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};

    /// HIGHCONTRASTW, declared here: its own feature of the windows crate would bring all of UI Accessibility.
    #[repr(C)]
    struct HighContrast {
        size: u32,
        flags: u32,
        scheme: *mut u16,
    }
    let mut hc = HighContrast {
        size: size_of::<HighContrast>() as u32,
        flags: 0,
        scheme: std::ptr::null_mut(),
    };
    // SAFETY: SPI_GETHIGHCONTRAST fills the structure it is given, a local of the size it says.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.size,
            Some(&mut hc as *mut HighContrast as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    let high_contrast = read.is_ok() && hc.flags & 1 != 0; // HCF_HIGHCONTRASTON

    let (mut light, mut size) = (0u32, 4u32);
    // SAFETY: a DWORD is written into the local, whose size is given; the key and value names are constants.
    let light = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut light as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    }
    .is_ok()
    .then_some(light);
    let (mut accent, mut size) = ([0u8; 64], 64u32);
    // SAFETY: at most the buffer's size is written into the local buffer; the names are constants.
    let got = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent"),
            w!("AccentPalette"),
            RRF_RT_REG_BINARY,
            None,
            Some(accent.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    }
    .is_ok();
    let accent = parse_accent(if got { &accent[..size.min(64) as usize] } else { &[] });

    let sys = |i: SYS_COLOR_INDEX| {
        // SAFETY: reads one of Windows' system colours; no pointers.
        let v = unsafe { GetSysColor(i) };
        rgb(v as u8, (v >> 8) as u8, (v >> 16) as u8) // COLORREF: 0x00BBGGRR
    };
    let system = SystemColours {
        window: sys(COLOR_WINDOW),
        window_text: sys(COLOR_WINDOWTEXT),
        highlight: sys(COLOR_HIGHLIGHT),
        highlight_text: sys(COLOR_HIGHLIGHTTEXT),
        gray_text: sys(COLOR_GRAYTEXT),
        button_face: sys(COLOR_BTNFACE),
        control_text: sys(COLOR_BTNTEXT),
    };
    Palette::for_mode(mode_for(high_contrast, light), &accent, &system)
}

/// What a caution bar is filled with (WinUI's SystemFillColorCautionBackground); in high contrast the window's
/// own colour.
pub fn caution_fill(p: &Palette) -> Colour {
    match p.mode {
        Kind::HighContrast => p.surface,
        Kind::Light => rgb(0xFF, 0xF4, 0xCE),
        Kind::Dark => rgb(0x43, 0x35, 0x19),
    }
}

// The picture of the screen on a game's page: dark in every mode, as a screen is, with its lines in white.
pub const SCREEN: Colour = rgb(0x0B, 0x0B, 0x0D);
pub const SCREEN_LINE: Colour = argb(0xCCFF_FFFF);
pub const SCREEN_STRIPE: Colour = argb(0x14FF_FFFF);

const BLACK: Colour = rgb(0, 0, 0);
pub const WHITE: Colour = rgb(255, 255, 255);
const NIGHT_SKY: SystemColours = SystemColours {
    window: BLACK,
    window_text: WHITE,
    highlight: rgb(0x1A, 0xEB, 0xFF),
    highlight_text: BLACK,
    gray_text: rgb(0x3F, 0xF2, 0x3F),
    button_face: BLACK,
    control_text: WHITE,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop::{for_all, Gen};

    fn hex(c: Colour) -> String {
        format!("{:02X}{:02X}{:02X}{:02X}", c.a, c.r, c.g, c.b)
    }

    fn dark() -> Palette {
        Palette::for_mode(Kind::Dark, &DEFAULT_ACCENT, &SystemColours::default())
    }

    fn light() -> Palette {
        Palette::for_mode(Kind::Light, &DEFAULT_ACCENT, &SystemColours::default())
    }

    #[test]
    fn colour_mix() {
        // The tray icon's amber and grey (Theme.Amber, Theme.Grey), as the C# check mixes them.
        let (amber, grey) = (AMBER, GREY);
        assert_eq!(amber, mix(amber, grey, 0.0), "t = 0 is the first colour");
        assert_eq!(grey, mix(amber, grey, 1.0), "t = 1 is the second");
        assert_eq!(grey, mix(amber, grey, 1.08), "a spring's overshoot is clamped");
    }

    #[test]
    fn a_half_rounds_to_the_even_number_as_in_dot_net() {
        let (clear, white) = (argb(0), argb(0xFFFF_FFFF));
        assert_eq!("80808080", hex(mix(clear, white, 0.5)), "127.5 → 128");
        assert_eq!("02020202", hex(mix(argb(0x0101_0101), argb(0x0404_0404), 0.5)), "2.5 → 2");
        assert_eq!("02FFFFFF", hex(fade(argb(0x05FF_FFFF), 0.5)), "2.5 → 2");
        assert_eq!("FF808080", hex(over(argb(0x80FF_FFFF), rgb(0, 0, 0))), "128 of 255 of white");
        assert_eq!(clear, mix(clear, white, f64::NAN), "not a number: no panic, the first colour");
    }

    #[test]
    fn palette_dark_tokens() {
        let p = dark();
        let tokens = [
            ("FF2C2C2C", p.surface, "surface"),
            ("33000000", p.stroke, "flyout stroke"),
            ("FFFFFFFF", p.text1, "text primary"),
            ("C5FFFFFF", p.text2, "text secondary"),
            ("87FFFFFF", p.text3, "text tertiary"),
            ("5DFFFFFF", p.text_disabled, "text disabled"),
            ("0DFFFFFF", p.card, "card"),
            ("19000000", p.card_stroke, "card stroke"),
            ("0FFFFFFF", p.control_fill, "control fill"),
            ("15FFFFFF", p.control_fill2, "control fill secondary"),
            ("12FFFFFF", p.control_stroke, "control stroke"),
            ("8BFFFFFF", p.control_strong, "control strong stroke"),
            ("0FFFFFFF", p.subtle_hover, "subtle hover"),
            ("0AFFFFFF", p.subtle_press, "subtle pressed"),
            ("15FFFFFF", p.divider, "divider"),
            ("FFFFFFFF", p.focus_outer, "focus outer"),
            ("B3000000", p.focus_inner, "focus inner"),
            ("FF6CCB5F", p.success, "success"),
            ("FFFCE100", p.caution, "caution"),
            ("FFFF99A4", p.critical, "critical"),
            ("FF000000", p.on_accent, "text on accent"),
            ("FF4CC2FF", p.accent, "accent fill: Light2"),
            ("FF99EBFF", p.accent_text, "accent text: Light3"),
            ("E64CC2FF", p.accent_hover(), "accent hover: 90 %"),
            ("CC4CC2FF", p.accent_press(), "accent pressed: 80 %"),
            ("FFF0A020", p.hdr_dot, "HDR dot"),
            ("FFFFC35C", p.hdr_text, "HDR text"),
            ("24F0A020", p.hdr_soft, "HDR fill"),
        ];
        for (want, colour, what) in tokens {
            assert_eq!(want, hex(colour), "{what}");
        }
        assert_eq!(1.0, p.stroke_width, "1 px strokes");
    }

    #[test]
    fn palette_light_tokens() {
        let p = light();
        let tokens = [
            ("FFF9F9F9", p.surface, "surface"),
            ("0F000000", p.stroke, "flyout stroke"),
            ("E4000000", p.text1, "text primary"),
            ("9E000000", p.text2, "text secondary"),
            ("72000000", p.text3, "text tertiary"),
            ("5C000000", p.text_disabled, "text disabled"),
            ("B3FFFFFF", p.card, "card"),
            ("0F000000", p.card_stroke, "card stroke"),
            ("B3FFFFFF", p.control_fill, "control fill"),
            ("80F9F9F9", p.control_fill2, "control fill secondary"),
            ("0F000000", p.control_stroke, "control stroke"),
            ("72000000", p.control_strong, "control strong stroke"),
            ("09000000", p.subtle_hover, "subtle hover"),
            ("06000000", p.subtle_press, "subtle pressed"),
            ("0F000000", p.divider, "divider"),
            ("E4000000", p.focus_outer, "focus outer"),
            ("B3FFFFFF", p.focus_inner, "focus inner"),
            ("FF0F7B0F", p.success, "success"),
            ("FF9D5D00", p.caution, "caution"),
            ("FFC42B1C", p.critical, "critical"),
            ("FFFFFFFF", p.on_accent, "text on accent"),
            ("FF005FB8", p.accent, "accent fill: Dark1"),
            ("FF004275", p.accent_text, "accent text: Dark2"),
            ("FFF0A020", p.hdr_dot, "HDR dot"),
            ("FF9D5D00", p.hdr_text, "HDR text"),
            ("2EF0A020", p.hdr_soft, "HDR fill"),
        ];
        for (want, colour, what) in tokens {
            assert_eq!(want, hex(colour), "{what}");
        }
    }

    #[test]
    fn palette_opaque_text() {
        // Text has no alpha of its own: a translucent token becomes the colour it shows over its background.
        let red = rgb(255, 0, 0);
        assert_eq!(
            "FFCFCFCF",
            hex(over(argb(0xC5FF_FFFF), rgb(0x2C, 0x2C, 0x2C))),
            "dark secondary text on the surface"
        );
        assert_eq!(
            "FF1A1A1A",
            hex(over(argb(0xE400_0000), rgb(0xF9, 0xF9, 0xF9))),
            "light primary text on the surface"
        );
        assert_eq!("FF00FF00", hex(over(argb(0xFF00_FF00), red)), "opaque stays itself");
        assert_eq!("FFFF0000", hex(over(argb(0x0000_FF00), red)), "transparent shows what is under it");
        let d = dark();
        assert_eq!("FF373737", hex(d.card_solid), "dark card on the surface");
        assert_eq!("FFD2D2D2", hex(d.ink(d.text2, d.card_solid)), "dark secondary text on a card");
        let l = light();
        assert_eq!("FFFDFDFD", hex(l.card_solid), "light card on the surface");
        assert_eq!(255, l.ink(l.text3, l.card_solid).a, "always opaque");
    }

    #[test]
    fn palette_accent_from_registry() {
        let mut bytes = [0u8; 32];
        for i in 0..8 {
            let n = 10 * i as u8;
            bytes[4 * i..4 * i + 4].copy_from_slice(&[n, n + 1, n + 2, 0]);
        }
        let c = parse_accent(&bytes);
        assert_eq!(7, c.len(), "seven shades");
        assert_eq!("FF000102", hex(c[0]), "Light3, opaque whatever its alpha byte");
        assert_eq!("FF1E1F20", hex(c[3]), "Accent");
        assert_eq!("FF3C3D3E", hex(c[6]), "Dark3");
        let system = SystemColours::default();
        let p = Palette::for_mode(Kind::Dark, &c, &system);
        assert_eq!("FF0A0B0C", hex(p.accent), "dark uses Light2");
        assert_eq!("FF000102", hex(p.accent_text), "dark text uses Light3");
        let p = Palette::for_mode(Kind::Light, &c, &system);
        assert_eq!("FF28292A", hex(p.accent), "light uses Dark1");
        assert_eq!("FF323334", hex(p.accent_text), "light text uses Dark2");

        let blue = ["FF99EBFF", "FF4CC2FF", "FF0091F8", "FF0078D4", "FF005FB8", "FF004275", "FF002642"];
        // The C# check's null (no registry value) is the empty slice here.
        for bad in [&[][..], &[0u8; 27][..]] {
            let d = parse_accent(bad);
            assert_eq!(7, d.len(), "missing or short: seven shades");
            for i in 0..7 {
                assert_eq!(blue[i], hex(d[i]), "missing or short: default blue {i}");
            }
        }
        assert_eq!(
            "FF4CC2FF",
            hex(Palette::for_mode(Kind::Dark, &[], &system).accent),
            "no shades: default blue"
        );
    }

    #[test]
    fn palette_follows_windows() {
        assert_eq!(Kind::Light, mode_for(false, Some(1)), "SystemUsesLightTheme 1: light");
        assert_eq!(Kind::Dark, mode_for(false, Some(0)), "SystemUsesLightTheme 0: dark");
        assert_eq!(Kind::Light, mode_for(false, None), "missing: light, Windows' default");
        // "Not a DWORD: light" is the same `None`: whoever reads the registry gives None for a value of another type.
        assert_eq!(Kind::HighContrast, mode_for(true, Some(0)), "high contrast wins over dark");
        assert_eq!(Kind::HighContrast, mode_for(true, Some(1)), "high contrast wins over light");

        // The C# check reads SystemColors; here they are handed in, so the check makes its own.
        let s = SystemColours {
            window: rgb(1, 2, 3),
            window_text: rgb(4, 5, 6),
            highlight: rgb(7, 8, 9),
            highlight_text: rgb(10, 11, 12),
            gray_text: rgb(13, 14, 15),
            button_face: rgb(16, 17, 18),
            control_text: rgb(19, 20, 21),
        };
        let hc = Palette::for_mode(Kind::HighContrast, &DEFAULT_ACCENT, &s);
        assert!(hc.high_contrast(), "high contrast palette");
        assert_eq!(s.window, hc.surface, "surface: Window");
        assert_eq!(s.window_text, hc.text1, "text: WindowText");
        assert_eq!(s.window_text, hc.text2, "secondary text: WindowText too");
        assert_eq!(s.gray_text, hc.text_disabled, "disabled: GrayText");
        assert_eq!(s.highlight, hc.accent, "on: Highlight, not the accent");
        assert_eq!(s.highlight_text, hc.on_accent, "on it: HighlightText");
        assert_eq!(s.button_face, hc.control_fill, "buttons: ButtonFace");
        assert_eq!(2.0, hc.stroke_width, "2 px borders");
        assert!(hc.hdr_soft.a == 0 && hc.hdr_text == s.window_text, "no amber: HDR in words");
        assert_eq!(s.control_text, hc.control_stroke, "button borders: ControlText");
        assert_eq!(s.button_face, hc.foot_solid, "the footer bar, opaque");
    }

    #[test]
    fn the_harness_themes_are_the_c_sharp_ones() {
        assert_eq!(dark(), Palette::sample("dark"));
        assert_eq!(dark(), Palette::sample("anything else"), "an unknown theme: dark");
        assert_eq!(light(), Palette::sample("light"));
        let hc = Palette::sample("hc");
        assert_eq!(
            ["FF000000", "FFFFFFFF", "FF1AEBFF", "FF000000", "FF3FF23F", "FF000000", "FFFFFFFF"],
            [
                hc.surface,
                hc.text1,
                hc.accent,
                hc.on_accent,
                hc.text_disabled,
                hc.control_fill,
                hc.control_stroke
            ]
            .map(hex),
            "window, text, highlight, its text, grey text, button face, button text"
        );
        assert_eq!("00FFFFFF", hex(hc.subtle_hover), "no hover fill: .NET's Color.Transparent");
        assert_eq!("FF1AEBFF", hex(hc.hover_stroke), "hover draws the highlight colour instead");
    }

    fn any_colour(g: &mut Gen, opaque: bool) -> Colour {
        let a = if opaque {
            255
        } else {
            let any = g.int(0, 255);
            g.pick(&[0, 1, 127, 128, 254, 255, any])
        };
        Colour {
            a: a as u8,
            r: g.int(0, 255) as u8,
            g: g.int(0, 255) as u8,
            b: g.int(0, 255) as u8,
        }
    }

    fn between(v: u8, a: u8, b: u8) -> bool {
        v >= a.min(b) && v <= a.max(b)
    }

    // Crossfades are driven by springs, which overshoot (the island's dot from amber to grey, 4a7899c): a mix at
    // 1.08 gave channels past the colour it was heading for, or outside 0…255. A mix never leaves the range
    // between its two colours, whatever t is.
    #[test]
    fn prop_ui_colour_mix_stays_between_its_colours() {
        for_all(
            "a mix of two colours has every channel between theirs for any t, is the first colour at or below 0 and the second at or above 1",
            0,
            |g| {
                let (a, b) = (any_colour(g, false), any_colour(g, false));
                let (unit, wide) = (g.double(0.0, 1.0), g.double(-3.0, 4.0));
                let t = [
                    0.0,
                    1.0,
                    1.08,
                    -0.05,
                    0.5,
                    unit,
                    wide,
                    1e9,
                    -1e9,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::MAX,
                    5e-324,
                ];
                (a, b, g.pick(&t))
            },
            |&(a, b, t)| {
                let m = mix(a, b, t);
                if !between(m.a, a.a, b.a) || !between(m.r, a.r, b.r) || !between(m.g, a.g, b.g) || !between(m.b, a.b, b.b) {
                    return Some(format!("gives {}", hex(m)));
                }
                if t <= 0.0 && m != a {
                    return Some(format!("gives {}, not the first colour", hex(m)));
                }
                if t >= 1.0 && m != b {
                    return Some(format!("gives {}, not the second colour", hex(m)));
                }
                let f = fade(a, t);
                if f.a > a.a || f.r != a.r || f.g != a.g || f.b != a.b {
                    return Some(format!("faded to {}", hex(f)));
                }
                if t >= 1.0 && f.a != a.a {
                    return Some(format!("faded to {} at full strength", hex(f)));
                }
                (t <= 0.0 && f.a != 0).then(|| format!("faded to {} at none", hex(f)))
            },
        );
    }

    // A translucent text token came out at full strength. Text is drawn in the opaque colour the token makes over
    // what it sits on: always opaque, between the two, the token itself when it is opaque and the background when
    // it is clear (0d500b5, acefeb5).
    #[test]
    fn prop_ui_text_tokens_become_opaque() {
        for_all(
            "a text colour of any alpha over any opaque background is an opaque colour between the two: itself at full alpha, the background at none",
            0,
            |g| (any_colour(g, false), any_colour(g, true)),
            |&(top, under)| {
                let o = over(top, under);
                if o.a != 255 {
                    return Some(format!("alpha {}", o.a));
                }
                if !between(o.r, top.r, under.r) || !between(o.g, top.g, under.g) || !between(o.b, top.b, under.b) {
                    return Some(format!("gives {}", hex(o)));
                }
                if top.a == 255 && (o.r != top.r || o.g != top.g || o.b != top.b) {
                    return Some(format!("opaque, and it gives {}", hex(o)));
                }
                if top.a == 0 && o != under {
                    return Some(format!("clear, and it gives {}", hex(o)));
                }
                // More alpha is never further from the token.
                if top.a < 255 {
                    let more = over(Colour { a: top.a + 1, ..top }, under);
                    let away = |c: u8, token: u8| (i32::from(c) - i32::from(token)).abs();
                    if away(more.r, top.r) > away(o.r, top.r) || away(more.g, top.g) > away(o.g, top.g) || away(more.b, top.b) > away(o.b, top.b)
                    {
                        return Some(format!(
                            "one more step of alpha gives {}, further from the token than {}",
                            hex(more),
                            hex(o)
                        ));
                    }
                }
                for p in [dark(), light()] {
                    if p.ink(top, under) != o || p.card_solid.a != 255 || p.foot_solid.a != 255 {
                        return Some("the palette's ink differs, or its card is translucent".to_string());
                    }
                }
                None
            },
        );
    }

    // The accent colour comes from a registry value this app doesn't own. Whatever bytes it holds – none, too few,
    // anything – there is a whole palette: the seven shades as stored, opaque, or Windows' default blue (0d500b5).
    #[test]
    fn prop_ui_accent_from_any_bytes() {
        let system = SystemColours::default();
        for_all(
            "any bytes in the accent's registry value give seven opaque shades – the stored ones, or the default blue when there are too few – and a whole palette",
            0,
            |g| {
                if g.one_in(12) {
                    Vec::new() // no value at all: the C# check's null
                } else if g.one_in(4) {
                    g.bytes(28, 32)
                } else {
                    g.bytes(0, 64)
                }
            },
            |data| {
                let c = parse_accent(data);
                let stored = data.len() >= 28;
                for i in 0..7 {
                    let want = if stored {
                        rgb(data[4 * i], data[4 * i + 1], data[4 * i + 2])
                    } else {
                        DEFAULT_ACCENT[i]
                    };
                    if c[i] != want {
                        return Some(format!("shade {i} is {}, not {}", hex(c[i]), hex(want)));
                    }
                }
                let (dark, light) = (
                    Palette::for_mode(Kind::Dark, &c, &system),
                    Palette::for_mode(Kind::Light, &c, &system),
                );
                if dark.accent != c[1] || dark.accent_text != c[0] {
                    return Some(format!("dark takes {}", hex(dark.accent)));
                }
                if light.accent != c[4] || light.accent_text != c[5] {
                    return Some(format!("light takes {}", hex(light.accent)));
                }
                (dark.accent.a != 255 || light.accent.a != 255 || dark.accent_hover().a == 255).then(|| "a translucent accent".to_string())
            },
        );

        for_all(
            "a palette asked for with too few shades, or none, has the default blue",
            0,
            |g| {
                if g.one_in(5) {
                    Vec::new()
                } else {
                    g.list(0, 6, |x| any_colour(x, true))
                }
            },
            |shades| {
                for (kind, at) in [(Kind::Dark, 1), (Kind::Light, 4)] {
                    let p = Palette::for_mode(kind, shades, &system);
                    if p.accent != DEFAULT_ACCENT[at] {
                        return Some(format!("{kind:?} takes {}", hex(p.accent)));
                    }
                }
                None
            },
        );
    }
}
