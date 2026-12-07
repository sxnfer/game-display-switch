//! NVIDIA's own scaling setting ("Adjust desktop size and position"), which decides whether a game in exclusive
//! fullscreen stays in the middle of the panel. The C# app reads and sets it through NVAPI; that part is not ported
//! yet, so here the setting reads as unknown (no NVIDIA driver) and can't be set. Everything that decides around it
//! (resolution.rs `took`, `restore_scaling`, the engine's take and put back) is the C#'s, so the log reads as the
//! C# app's does on a PC without an NVIDIA driver.

/// NV_SCALING_GPU_SCANOUT_TO_NATIVE: No scaling, a smaller mode in the middle with black borders.
pub const NO_SCALING: i32 = 3;

/// The setting keeps a smaller mode in the middle (No scaling, done by the GPU or by the display).
pub fn centres(scaling: i32) -> bool {
    scaling == NO_SCALING || scaling == 7
}

/// The display's scaling setting, or -1: not an NVIDIA display, or unreadable.
pub fn scaling(_gdi: &str) -> i32 {
    -1
}

/// Sets the display's scaling setting. False: refused, or no NVIDIA driver.
pub fn set_scaling(_gdi: &str, _scaling: i32) -> bool {
    false
}
