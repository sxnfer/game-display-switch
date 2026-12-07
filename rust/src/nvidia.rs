//! NVIDIA's own scaling setting ("Adjust desktop size and position" › Scaling in NVIDIA Control Panel), read and
//! switched through NVAPI: the documented NvAPI_DISP_GetDisplayConfig / NvAPI_DISP_SetDisplayConfig, with the function
//! ids and structure layouts of NVIDIA's public nvapi.h and nvapi_interface.h.
//!
//! Why: a game in exclusive fullscreen sets its own display mode without saying how to scale it, so the driver's
//! default decides. With Full screen the competitive resolution would be stretched over the whole panel; with No
//! scaling it stays centred. The app switches the default to No scaling only while a game with a competitive
//! resolution runs (engine/modes.rs decides when, and puts it back).
//!
//! The switch only takes hold as the default when it is saved (NV_DISPLAYCONFIG_SAVE_TO_PERSISTENCE, as Control Panel
//! does), so it survives a crash or reboot: resolution.state keeps the original value for the next start.
//! nvapi64.dll ships with the NVIDIA driver; it is loaded only for each call and unloaded right after, so there is no
//! idle cost and nothing happens on other GPUs. In a test run a made-up display's `nvidia=` word stands in (hdr.rs).

use crate::data::Data;
use crate::hdr;

/// NV_SCALING_GPU_SCANOUT_TO_NATIVE: No scaling, a smaller mode in the middle with black borders.
pub const NO_SCALING: i32 = 3;

/// The setting keeps a smaller mode in the middle (No scaling, done by the GPU or by the display).
pub fn centres(scaling: i32) -> bool {
    scaling == NO_SCALING || scaling == 7
}

/// The display's scaling setting, or -1: no NVIDIA driver, another GPU's display, or the driver answered with an error.
pub fn scaling(data: &Data, gdi: &str) -> i32 {
    hdr::fake_scaling(data, gdi).unwrap_or_else(|| win::scaling(gdi))
}

/// Saves a new scaling setting for the display, as Control Panel does. True if the driver took it.
pub fn set_scaling(data: &Data, gdi: &str, scaling: i32) -> bool {
    hdr::set_fake_scaling(data, gdi, scaling).unwrap_or_else(|| win::set_scaling(gdi, scaling))
}

/// Elsewhere than Windows there are only the made-up displays, so these are never reached.
#[cfg(not(windows))]
mod win {
    pub fn scaling(_: &str) -> i32 {
        -1
    }

    pub fn set_scaling(_: &str, _: i32) -> bool {
        false
    }
}

/// NVAPI, loaded by hand: nvapi_QueryInterface hands out each function by its id.
#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    use windows::core::{s, PCWSTR};
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    type Query = unsafe extern "C" fn(u32) -> *mut c_void;
    type Call = unsafe extern "C" fn() -> i32;
    type GetConfig = unsafe extern "C" fn(*mut u32, *mut Path) -> i32;
    type SetConfig = unsafe extern "C" fn(u32, *mut Path, u32) -> i32;
    type DisplayId = unsafe extern "C" fn(*const u8, *mut u32) -> i32;

    const INITIALIZE: u32 = 0x0150_e828;
    const UNLOAD: u32 = 0xd22b_dd7e;
    const GET_DISPLAY_CONFIG: u32 = 0x11ab_ccf8;
    const SET_DISPLAY_CONFIG: u32 = 0x5d8c_f8de;
    const GET_DISPLAY_ID_BY_NAME: u32 = 0xae45_7190;
    const SAVE_TO_PERSISTENCE: u32 = 2;

    /// NV_DISPLAYCONFIG_PATH_INFO_V2 (48 bytes on 64 bits, 28 on 32).
    #[repr(C)]
    pub struct Path {
        version: u32,
        source_id: u32,
        target_count: u32,
        targets: *mut Target,
        source_mode: *mut SourceMode,
        flags: u32,
        os_adapter: *mut c_void,
    }

    /// NV_DISPLAYCONFIG_PATH_TARGET_INFO_V2.
    #[repr(C)]
    struct Target {
        display_id: u32,
        details: *mut Details,
        target_id: u32,
    }

    /// NV_DISPLAYCONFIG_PATH_ADVANCED_TARGET_INFO_V1: 128 bytes, the scaling setting at offset 8.
    #[repr(C)]
    struct Details {
        version: u32,
        rotation: u32,
        scaling: i32,
        rest: [u32; 29],
    }

    /// NV_DISPLAYCONFIG_SOURCE_MODE_INFO_V1: 32 bytes, only given to the driver to fill.
    #[repr(C)]
    struct SourceMode([u32; 8]);

    const NO_TARGET: Target = Target {
        display_id: 0,
        details: null_mut(),
        target_id: 0,
    };

    /// The functions of one session.
    struct Api {
        get: Option<GetConfig>,
        set: Option<SetConfig>,
        id: Option<DisplayId>,
    }

    /// The current display configuration, read in NVAPI's three passes, in memory of its own that lives as long as
    /// this does: the paths point into the other three.
    struct Config {
        count: u32,
        paths: Vec<Path>,
        _sources: Vec<SourceMode>,
        targets: Vec<Vec<Target>>,
        _details: Vec<Details>,
    }

    pub fn scaling(gdi: &str) -> i32 {
        session(|api| {
            let c = api.read()?;
            let details = c.details(api.display_id(gdi))?;
            // SAFETY: `details` points into `c`, which is alive here.
            Some(unsafe { (*details).scaling })
        })
        .unwrap_or(-1)
    }

    pub fn set_scaling(gdi: &str, scaling: i32) -> bool {
        session(|api| {
            let set = api.set?;
            let mut c = api.read()?;
            let details = c.details(api.display_id(gdi))?;
            // SAFETY: `details` points into `c`; the driver reads the whole configuration back, as it gave it.
            Some(unsafe {
                (*details).scaling = scaling;
                set(c.count, c.paths.as_mut_ptr(), SAVE_TO_PERSISTENCE) == 0
            })
        })
        .unwrap_or(false)
    }

    /// Loads NVAPI, initialises it, does the work and unloads it again. None: no NVIDIA driver, or it wouldn't start.
    fn session<R>(work: impl FnOnce(&Api) -> Option<R>) -> Option<R> {
        let name: Vec<u16> = (if cfg!(target_pointer_width = "64") {
            "nvapi64.dll"
        } else {
            "nvapi.dll"
        })
        .encode_utf16()
        .chain([0])
        .collect();
        // SAFETY: a NUL-terminated name that outlives the call.
        let lib = unsafe { LoadLibraryW(PCWSTR(name.as_ptr())) }.ok()?;
        // SAFETY: `lib` was loaded just above; the name is a constant C string.
        let result = unsafe { GetProcAddress(lib, s!("nvapi_QueryInterface")) }.and_then(|query| {
            // SAFETY: nvapi_QueryInterface takes a function id and gives that function's address, or null.
            let query: Query = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, Query>(query) };
            let function = |id: u32| {
                // SAFETY: nvapi_QueryInterface takes any id; one it doesn't know gives null, which is None here.
                let p = unsafe { query(id) };
                (!p.is_null()).then_some(p)
            };
            // SAFETY: as above: the address of a function of the type it is turned into.
            let (init, unload) = unsafe {
                (
                    function(INITIALIZE).map(|p| std::mem::transmute::<*mut c_void, Call>(p)),
                    function(UNLOAD).map(|p| std::mem::transmute::<*mut c_void, Call>(p)),
                )
            };
            // SAFETY: NvAPI_Initialize takes nothing and may be called before every other function.
            if init.is_none_or(|init| unsafe { init() } != 0) {
                return None;
            }
            // SAFETY: as above: each id is that of a function of the type it is turned into.
            let api = unsafe {
                Api {
                    get: function(GET_DISPLAY_CONFIG).map(|p| std::mem::transmute::<*mut c_void, GetConfig>(p)),
                    set: function(SET_DISPLAY_CONFIG).map(|p| std::mem::transmute::<*mut c_void, SetConfig>(p)),
                    id: function(GET_DISPLAY_ID_BY_NAME).map(|p| std::mem::transmute::<*mut c_void, DisplayId>(p)),
                }
            };
            let result = work(&api);
            if let Some(unload) = unload {
                // SAFETY: NvAPI_Unload takes nothing; nothing of the session is used after it.
                unsafe { unload() };
            }
            result
        });
        // SAFETY: loaded above, and nothing from it is used any more.
        let _ = unsafe { FreeLibrary(lib) };
        result
    }

    impl Api {
        /// NVAPI's display id for \\.\DISPLAYn, or 0.
        fn display_id(&self, gdi: &str) -> u32 {
            let Some(id) = self.id else { return 0 };
            let name: Vec<u8> = gdi.bytes().chain([0]).collect();
            let mut display = 0;
            // SAFETY: a NUL-terminated name and a number to fill, both alive for the call.
            if unsafe { id(name.as_ptr(), &mut display) } == 0 {
                display
            } else {
                0
            }
        }

        /// The configuration, read as Control Panel reads it: how many paths, the paths, then everything they hold.
        /// None: the driver answered with an error, or there are no paths, or it can't be set again.
        fn read(&self) -> Option<Config> {
            let (get, _) = (self.get?, self.set?);
            let mut count = 0;
            // SAFETY: a null array asks only for the count.
            if unsafe { get(&mut count, null_mut()) } != 0 || count == 0 {
                return None;
            }
            let version = size_of::<Path>() as u32 | (2 << 16);
            let mut paths: Vec<Path> = (0..count)
                .map(|_| Path {
                    version,
                    source_id: 0,
                    target_count: 0,
                    targets: null_mut(),
                    source_mode: null_mut(),
                    flags: 0,
                    os_adapter: null_mut(),
                })
                .collect();
            // SAFETY: `count` paths, each with its version, for the driver to fill in.
            if unsafe { get(&mut count, paths.as_mut_ptr()) } != 0 {
                return None;
            }
            count = count.min(paths.len() as u32);
            let mut sources: Vec<SourceMode> = (0..count).map(|_| SourceMode([0; 8])).collect();
            let mut targets: Vec<Vec<Target>> = Vec::new();
            let wanted: usize = paths.iter().take(count as usize).map(|p| p.target_count as usize).sum();
            let mut details: Vec<Details> = (0..wanted)
                .map(|_| Details {
                    version: size_of::<Details>() as u32 | (1 << 16),
                    rotation: 0,
                    scaling: 0,
                    rest: [0; 29],
                })
                .collect();
            let mut free = details.iter_mut();
            // Each Vec's heap block stays where it is when the Vec moves into the Config.
            for (path, source) in paths.iter_mut().zip(sources.iter_mut()) {
                let mut list: Vec<Target> = (0..path.target_count.max(1)).map(|_| NO_TARGET).collect();
                for (target, d) in list.iter_mut().take(path.target_count as usize).zip(free.by_ref()) {
                    target.details = d;
                }
                path.source_mode = source;
                path.targets = list.as_mut_ptr();
                targets.push(list);
            }
            // SAFETY: every path now points at room for its source mode, its targets and their details, all alive
            // as long as the Config that keeps them.
            if unsafe { get(&mut count, paths.as_mut_ptr()) } != 0 {
                return None;
            }
            Some(Config {
                count: count.min(paths.len() as u32),
                paths,
                _sources: sources,
                targets,
                _details: details,
            })
        }
    }

    impl Config {
        /// The advanced target info of this display's path, or None.
        fn details(&self, display_id: u32) -> Option<*mut Details> {
            if display_id == 0 {
                return None;
            }
            let paths = self.paths.iter().take(self.count as usize);
            // The driver says how many targets a path has; never more than there is room for.
            let mut all = paths
                .zip(&self.targets)
                .flat_map(|(p, list)| list.iter().take(p.target_count as usize));
            all.find(|t| t.display_id == display_id).map(|t| t.details).filter(|d| !d.is_null())
        }
    }

    #[test]
    fn nvapi_struct_sizes() {
        let p = size_of::<usize>();
        assert_eq!(
            (if p == 8 { 48 } else { 28 }, if p == 8 { 24 } else { 12 }, 128, 32),
            (
                size_of::<Path>(),
                size_of::<Target>(),
                size_of::<Details>(),
                size_of::<SourceMode>()
            ),
            "the layouts of nvapi.h, as the C# writes them out"
        );
        assert_eq!(
            8,
            std::mem::offset_of!(Details, scaling),
            "the scaling setting where the C# reads it"
        );
    }
}
