//! The render harness: `HdrSwitch.exe --render-flyout out.png [--theme dark|light|hc] [--tab live|games|settings]
//! [--state running|stretch|grace|recording|paused|idle] [--view games|add|game|res|stretch] [--game exe]
//! [--search text] [--expand brightness] [--notice text] [--no-nvidia] [--scale 1.5] [--focus key] [--hover key]
//! [--win10] [--no-update] [--dump-items items.txt]` draws the flyout over made-up state into a PNG and exits, so
//! its look can be checked without a game, an HDR display or a tray. Never part of a normal run. The arguments
//! are the C# harness's (`TrayApp.RenderFlyout`); `--dump-items` also writes the layout as numbers.

use super::layout::{Layout, Role, Sub, View};
use super::live::Tab;
use super::sample::sample;
use crate::contract::Snapshot;

/// The value after a flag, as the C# harness reads it: the token after the flag's first appearance, whatever it
/// is; None when the flag is absent or last.
pub fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == name)?;
    args.get(at + 1).map(String::as_str)
}

pub fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// `--scale`: a number above 0, with a point whatever the Windows region; anything else is 1.
// Why trimmed: .NET's float.TryParse with NumberStyles.Float takes spaces round the number. Unlike it, "NaN" and
// "Infinity" are not a scale here: no picture has that size.
pub fn scale(args: &[String]) -> f32 {
    let given = arg(args, "--scale").and_then(|s| s.trim().parse::<f32>().ok());
    given.filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0)
}

/// The made-up state and the view the arguments ask for.
pub fn scene(args: &[String]) -> (Snapshot, View) {
    let mut snap = sample(arg(args, "--state").unwrap_or("running"));
    dress(&mut snap, args);
    let shown = arg(args, "--view").unwrap_or("games");
    let view = View {
        tab: match arg(args, "--tab") {
            Some("live") => Tab::Live,
            Some("settings") => Tab::Settings,
            _ => Tab::Games,
        },
        picking: shown == "add",
        page: matches!(shown, "game" | "res" | "stretch").then(|| arg(args, "--game").unwrap_or("cs2").to_string()),
        sub: match shown {
            "res" => Some(Sub::Res),
            "stretch" => Some(Sub::Stretch),
            _ => None,
        },
        search: arg(args, "--search").unwrap_or("").to_string(),
        bright_open: arg(args, "--expand") == Some("brightness"),
        focus: arg(args, "--focus").map(String::from),
        hover: arg(args, "--hover").map(String::from),
        ..View::default()
    };
    (snap, view)
}

/// What the arguments change in the made-up state: no NVIDIA driver, no update waiting, a setup hint.
pub fn dress(snap: &mut Snapshot, args: &[String]) {
    if has(args, "--no-nvidia") {
        for display in &mut snap.displays {
            display.nvidia = false;
        }
    }
    if has(args, "--no-update") {
        snap.update = None;
    }
    snap.notice = arg(args, "--notice").map(String::from);
}

/// The layout as numbers, one line per item: key, x, y, width, height (where it is on the panel), role, what it
/// is called, `in`, or `out` for a list row scrolled wholly out of the list (a click there doesn't reach it), and
/// the item's MSAA child id (`-`: not told to a screen reader). Child ids count the told items in line order.
pub fn dump(layout: &Layout) -> String {
    let mut told = 0;
    let line = |it: &super::layout::Item| {
        let r = layout.on_screen(it);
        let c = layout.list_clip;
        let seen = !it.scrolls || (r.y < c.bottom() && r.bottom() > c.y && r.x < c.right() && r.right() > c.x);
        let place = if seen { "in" } else { "out" };
        let role = match it.role {
            Role::Button if it.key.is_none() && it.click.is_none() => "paint", // a background: nothing to press
            Role::Button => "button",
            Role::Tab => "tab",
            Role::Text => "text",
            Role::Check => "check",
            Role::Radio => "radio",
            Role::Edit => "edit",
            Role::Slider => "slider",
        };
        let (key, text) = (
            it.key.as_deref().unwrap_or(""),
            it.name.as_deref().or(it.tip.as_deref()).unwrap_or(""),
        );
        let child = if it.accessible() {
            told += 1;
            told.to_string()
        } else {
            "-".to_string()
        };
        format!(
            "{key}\t{}\t{}\t{}\t{}\t{role}\t{text}\t{place}\t{child}\r\n",
            r.x, r.y, r.width, r.height
        )
    };
    layout.items.iter().map(line).collect()
}

#[cfg(windows)]
pub use on_windows::render;

#[cfg(windows)]
mod on_windows {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    use windows::core::{Result, HSTRING};
    use windows::Win32::Foundation::{GENERIC_WRITE, RECT};
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT};
    use windows::Win32::Graphics::Direct2D::D2D1_RENDER_TARGET_PROPERTIES;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA, IWICBitmap,
        IWICImagingFactory, WICBitmapCacheOnLoad, WICBitmapEncoderNoCache,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};

    use super::{arg, dump, has, scale, scene};
    use crate::ui::colour::Palette;
    use crate::ui::layout::{build, Look, Metrics};
    use crate::ui::paint::{Frame, Painter};
    use crate::ui::sample::sample_programs;

    /// The height of the primary monitor's working area: the panel is made to fit above the taskbar, as the C#
    /// harness makes it fit the screen it runs on. Unknown: no limit.
    fn work_area_height() -> i32 {
        let mut area = RECT::default();
        // SAFETY: SPI_GETWORKAREA writes one RECT to the pointer, which is a local that lives through the call.
        let read = unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut area as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        if read.is_ok() && area.bottom > area.top {
            area.bottom - area.top
        } else {
            i32::MAX / 2
        }
    }

    /// Writes the bitmap as a 32-bit PNG.
    fn save_png(wic: &IWICImagingFactory, bitmap: &IWICBitmap, width: u32, height: u32, path: &str) -> Result<()> {
        // SAFETY: every pointer handed over is a local or a constant that outlives its call; the stream, the
        // encoder and the frame are released when they go out of scope.
        unsafe {
            let stream = wic.CreateStream()?;
            stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
            let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            encoder.CreateNewFrame(&mut frame, null_mut())?;
            let frame = frame.ok_or_else(windows::core::Error::empty)?;
            frame.Initialize(None)?;
            frame.SetSize(width, height)?;
            // The picture is opaque all over, so straight alpha says the same as the bitmap's premultiplied.
            let mut format = GUID_WICPixelFormat32bppBGRA;
            frame.SetPixelFormat(&mut format)?;
            frame.WriteSource(bitmap, null())?;
            frame.Commit()?;
            encoder.Commit()
        }
    }

    fn draw(args: &[String]) -> std::result::Result<(), String> {
        let k = scale(args);
        // Why a limit: a panel wider than this is no bitmap Direct2D can paint on, and its lengths no longer fit.
        if !(0.25..=16.0).contains(&k) {
            return Err(format!("--scale {k}: the picture can be drawn at scales 0.25 to 16"));
        }
        let failed = |what: &str| {
            let what = what.to_string();
            move |e: windows::core::Error| format!("{what}: {e}")
        };
        // SAFETY: plain COM initialisation of this thread, which lives until the process exits.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(failed("COM"))?;
        let painter = Painter::new(k).map_err(failed("Direct2D and DirectWrite"))?;
        let (snap, mut view) = scene(args);
        let measure = |text: &str, font, wrap| painter.measure(text, font, wrap);
        let metrics = Metrics {
            k,
            work_area_h: work_area_height(),
            measure: &measure,
        };
        let programs = sample_programs();
        let mut layout = build(&snap, &view, &programs, &metrics);
        // A row further down a list: scrolled to, as the keyboard would.
        if let Some(scroll) = view.focus.as_ref().and_then(|key| layout.scroll_for(key)) {
            view.scroll = scroll;
            layout = build(&snap, &view, &programs, &metrics);
        }
        if let Some(path) = arg(args, "--dump-items") {
            std::fs::write(path, dump(&layout)).map_err(|e| format!("Writing {path}: {e}"))?;
        }

        let (width, height) = (layout.width.max(0) as u32, layout.height.max(0) as u32);
        let palette = Palette::sample(arg(args, "--theme").unwrap_or("dark"));
        let frame = Frame {
            win11: !has(args, "--win10"),
            thumb: 0.0,
            turn: 0.0,
            rolls: None,
        };
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let hovered = |key: &Option<String>| key.is_some() && *key == view.hover;
        // SAFETY: the factory, the bitmap and the render target are alive for every call on them; the structures
        // passed by pointer are locals. A bitmap render target is drawn in software: no GPU or desktop needed.
        let painted = unsafe {
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(failed("WIC"))?;
            let bitmap = wic
                .CreateBitmap(width, height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)
                .map_err(failed(&format!("A {width} × {height} bitmap")))?;
            let target = painter
                .factory()
                .CreateWicBitmapRenderTarget(&bitmap, &props)
                .map_err(failed("A render target"))?;
            target.BeginDraw();
            let painted = painter.paint(&target, &layout, &view, &palette, &frame, &|it| Look::rest(it, hovered(&it.key)));
            let ended = target.EndDraw(None, None);
            painted.and(ended).map(|()| (wic, bitmap))
        };
        let (wic, bitmap) = painted.map_err(failed("Painting"))?;
        let path = arg(args, "--render-flyout").unwrap_or("flyout.png");
        save_png(&wic, &bitmap, width, height, path).map_err(failed(&format!("Writing {path}")))
    }

    /// Draws the picture. 0: written. 1: not, and error.log says why. Prints nothing: a GUI exe has no console.
    pub fn render(args: &[String]) -> i32 {
        match crate::carry_on(|| draw(args)) {
            Some(Ok(())) => 0,
            Some(Err(reason)) => {
                crate::app().guard.error("Rendering the flyout", &reason);
                1
            }
            None => 1, // a panic: the hook has logged it
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split(' ').filter(|a| !a.is_empty()).map(String::from).collect()
    }

    #[test]
    fn the_harness_reads_its_arguments_as_the_csharp_one_does() {
        let (snap, view) = scene(&args("--render-flyout out.png"));
        assert_eq!(Some("cs2"), snap.live.game.as_deref(), "no --state: running");
        assert_eq!(
            (Tab::Games, None, false),
            (view.tab, view.page.clone(), view.picking),
            "no --tab: Games"
        );
        assert!(snap.update.is_some() && snap.notice.is_none() && snap.displays[0].nvidia);
        assert_eq!(
            (None, None, "", false),
            (view.focus.clone(), view.hover.clone(), &*view.search, view.bright_open)
        );

        let line = "--render-flyout out.png --tab live --state paused --no-update --no-nvidia --focus pause --hover resume";
        let (snap, view) = scene(&args(line));
        assert!(snap.live.paused && snap.update.is_none() && !snap.displays[0].nvidia);
        assert_eq!(Tab::Live, view.tab);
        assert_eq!((Some("pause"), Some("resume")), (view.focus.as_deref(), view.hover.as_deref()));

        let (_, view) = scene(&args("--view game --game valorant --expand brightness --tab settings"));
        assert_eq!((Some("valorant"), None, true), (view.page.as_deref(), view.sub, view.bright_open));
        let (_, view) = scene(&args("--view stretch"));
        assert_eq!(
            (Some("cs2"), Some(Sub::Stretch)),
            (view.page.as_deref(), view.sub),
            "no --game: cs2"
        );
        let (_, view) = scene(&args("--view res --game r5apex"));
        assert_eq!((Some("r5apex"), Some(Sub::Res)), (view.page.as_deref(), view.sub));
        let (_, view) = scene(&args("--view add"));
        assert!(view.picking && view.page.is_none());

        let mut with_text = args("--tab games --search");
        with_text.push("counter 2".to_string());
        with_text.extend(args("--notice"));
        with_text.push("A notice to show".to_string());
        let (snap, view) = scene(&with_text);
        assert_eq!(("counter 2", Some("A notice to show")), (&*view.search, snap.notice.as_deref()));
    }

    #[test]
    fn odd_arguments_fall_back_instead_of_failing() {
        let (snap, view) = scene(&args(
            "--state nonsense --tab nonsense --view nonsense --theme --bogus --expand all",
        ));
        assert!(snap.live.game.is_none(), "an unknown state is idle");
        assert_eq!(
            (Tab::Games, None, None, false),
            (view.tab, view.page.clone(), view.sub, view.picking)
        );
        assert!(!view.bright_open);
        let (snap, view) = scene(&args("--no-update --state"));
        assert_eq!(
            Some("cs2"),
            snap.live.game.as_deref(),
            "a flag without its value is as if not given"
        );
        assert!(snap.update.is_none() && view.focus.is_none());
        let (_, view) = scene(&args("--tab --win10 --focus --hover x"));
        assert_eq!(Tab::Games, view.tab, "the token after a flag is its value, even another flag");
        assert_eq!((Some("--hover"), Some("x")), (view.focus.as_deref(), view.hover.as_deref()));
        let (_, view) = scene(&args("--view game --game nosuchgame --focus nosuchkey"));
        assert_eq!(Some("nosuchgame"), view.page.as_deref(), "an unknown game still has a page");
        assert_eq!((None, None), (arg(&[], "--scale"), arg(&args("--scale"), "--scale")));
    }

    #[test]
    fn the_scale_is_a_number_above_zero_or_one() {
        for (given, wanted) in [
            ("1.5", 1.5),
            ("2", 2.0),
            (" 1.25 ", 1.25),
            ("1e0", 1.0),
            (".5", 0.5),
            ("0", 1.0),
            ("-2", 1.0),
            ("abc", 1.0),
            ("1,5", 1.0),
            ("", 1.0),
            ("NaN", 1.0),
            ("inf", 1.0),
            ("Infinity", 1.0),
        ] {
            let line = vec!["--scale".to_string(), given.to_string()];
            assert_eq!(wanted, scale(&line), "--scale {given:?}");
        }
        assert_eq!(1.0, scale(&args("--scale")), "no value");
        assert_eq!(1.0, scale(&args("--tab live")), "not given");
    }
}
