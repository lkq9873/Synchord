//! Safe OS resource ownership for Synchord's native service. No vendor state.
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
