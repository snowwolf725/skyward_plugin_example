//! The C boundary between Skyward and a plug-in's `payload` library.
//!
//! Copied from `skyward/crates/skyward-plugin/src/abi.rs` (ABI_VERSION 1) so
//! this example can be built without depending on the Skyward repository.
//! Keep both copies in sync whenever the boundary changes.
//!
//! The recovery owns the display and the input devices. A plug-in is given
//! a small set of callbacks to draw into a rectangle of Skyward's canvas,
//! and receives touch and key events from Skyward. Everything crossing the
//! boundary has a fixed C layout so a plug-in can be built in any language.

use std::os::raw::c_void;

/// The version of this boundary. Both sides refuse a mismatch.
pub const ABI_VERSION: u32 = 1;

/// The symbol a plug-in's library exports to hand over its table.
pub const ENTRY_SYMBOL: &str = "skyward_plugin_entry";

/// `0xAARRGGBB`, with alpha above red, as Android formats a colour.
pub type Color = u32;

/// A finger in the plug-in's own rectangle, not the phone's screen.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TouchEvent {
    /// 0: finger down, 1: finger moved, 2: finger lifted.
    pub kind: u8,
    pub x: f32,
    pub y: f32,
}

/// Key codes passed to a plug-in.
pub const KEY_BACK: u32 = 1;
pub const KEY_VOLUME_UP: u32 = 2;
pub const KEY_VOLUME_DOWN: u32 = 3;
pub const KEY_POWER: u32 = 4;

/// What the host gives the plug-in. `data` is a host-private pointer the
/// plug-in must hand back to the callbacks unchanged.
#[repr(C)]
pub struct HostApi {
    pub version: u32,
    /// Fill an opaque rectangle.
    pub fill_rect: unsafe extern "C" fn(data: *mut c_void, x: f32, y: f32, w: f32, h: f32, color: Color),
    /// Fill a rectangle with rounded corners.
    pub fill_round_rect: unsafe extern "C" fn(
        data: *mut c_void,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        color: Color,
    ),
    /// Draw UTF-8 text with its baseline at `(x, baseline)`; `px` is its em
    /// size. `len` is a byte count, not a character count.
    pub text: unsafe extern "C" fn(
        data: *mut c_void,
        x: f32,
        baseline: f32,
        px: f32,
        color: Color,
        text: *const u8,
        len: usize,
    ),
    /// How wide UTF-8 text is at `px`.
    pub text_width: unsafe extern "C" fn(data: *mut c_void, px: f32, text: *const u8, len: usize) -> f32,
    /// Milliseconds since the epoch, for a plug-in that animates.
    pub now: unsafe extern "C" fn() -> u64,
}

/// What a plug-in gives the host. Each function is optional to use but the
/// table itself is fixed: a version mismatch rejects the library before any
/// of it is called.
#[repr(C)]
pub struct PluginExports {
    pub version: u32,
    /// Make one instance of the plug-in, keeping `host` for later calls.
    pub create: unsafe extern "C" fn(host: *const HostApi) -> *mut c_void,
    /// Destroy an instance made by `create`.
    pub destroy: unsafe extern "C" fn(instance: *mut c_void),
    /// Draw the plug-in's rectangle, `w` by `h` pixels.
    pub render: unsafe extern "C" fn(instance: *mut c_void, data: *mut c_void, w: u32, h: u32),
    /// Pass on a finger event; return 1 when the plug-in used it.
    pub touch: unsafe extern "C" fn(instance: *mut c_void, event: TouchEvent) -> u8,
    /// Pass on a key; return 1 when the plug-in used it, 0 to let the
    /// recovery handle Back and leave the plug-in.
    pub key: unsafe extern "C" fn(instance: *mut c_void, key: u32) -> u8,
}

/// The type of `skyward_plugin_entry`.
pub type EntryFn = unsafe extern "C" fn() -> *const PluginExports;
