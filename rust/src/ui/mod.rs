//! The flyout's model: everything in it that is plain logic. What each tab says for a snapshot, the colours, the
//! springs and the rolling text, and where the panel sits. No window, no drawing and no call to Windows, so all of
//! it is checked on every platform.

#![allow(dead_code)] // until the flyout's drawing and window use it

pub mod colour;
pub mod games;
pub mod live;
pub mod motion;
pub mod panel;
pub mod roll;
pub mod sample;
pub mod sizes;
