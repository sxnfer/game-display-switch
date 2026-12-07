//! The flyout: the panel the tray icon opens. Everything in it that is plain logic – what each tab says for a
//! snapshot, the colours, the springs and the rolling text, where the panel sits, and what every click, key and
//! moment does (`flyout.rs`) – is checked on every platform; only the drawing (`paint.rs`) and the window
//! (`window.rs`) call Windows. The engine uses it through the contract's four calls: `start`, `toggle`, `sync`,
//! `stop` (rust/CONTRACT.md).

#[cfg(windows)]
mod access;
pub mod colour;
pub mod flyout;
pub mod games;
pub mod layout;
pub mod live;
pub mod motion;
#[cfg(windows)]
pub mod paint;
pub mod panel;
pub mod render;
pub mod roll;
pub mod sample;
pub mod shape;
pub mod sizes;
#[cfg(windows)]
mod window;

#[cfg(windows)]
pub use render::render;
#[cfg(windows)]
pub use window::{flyout_sample, start, stop, sync, toggle};

/// Elsewhere than Windows there is no window: the engine's checks call this as the app would, and nothing shows.
#[cfg(not(windows))]
pub fn sync() {}

#[cfg(not(windows))]
pub fn stop() {}
