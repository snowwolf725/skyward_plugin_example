//! A tiny plug-in built against the recovery's C boundary. It draws a card,
//! counts taps and draws a point where the last one landed. It is the first
//! proof that a `payload` library can own its page while Skyward keeps the
//! framebuffer and the touchscreen.

// The copied ABI exposes the full boundary; this example uses only part of it.
#[allow(dead_code)]
mod abi;

use abi::{ABI_VERSION, HostApi, PluginExports, TouchEvent};
use std::os::raw::c_void;

struct Instance {
    host: *const HostApi,
    taps: u32,
    last: Option<(f32, f32)>,
}

unsafe extern "C" fn create(host: *const HostApi) -> *mut c_void {
    Box::into_raw(Box::new(Instance { host, taps: 0, last: None })) as *mut c_void
}

unsafe extern "C" fn destroy(instance: *mut c_void) {
    unsafe { drop(Box::from_raw(instance as *mut Instance)) };
}

/// Write a static string to the host without building a CString.
fn put(text: &str) -> (*const u8, usize) {
    (text.as_ptr(), text.len())
}

unsafe extern "C" fn render(instance: *mut c_void, data: *mut c_void, w: u32, h: u32) {
    let me = unsafe { &*(instance as *const Instance) };
    let host = unsafe { &*me.host };
    let (w, h) = (w as f32, h as f32);

    unsafe { (host.fill_rect)(data, 0.0, 0.0, w, h, 0xFF121820) };
    unsafe { (host.fill_round_rect)(data, 24.0, 24.0, w - 48.0, 116.0, 22.0, 0xFF263442) };
    let (title, n) = put("AERA SysInfo prototype");
    unsafe { (host.text)(data, 44.0, 82.0, 30.0, 0xFFFFFFFF, title, n) };
    let (sub, n) = put("drawn by runtime.so through the host API");
    unsafe { (host.text)(data, 44.0, 118.0, 18.0, 0xFF9FB3C8, sub, n) };

    let taps = format!("Taps: {}", me.taps);
    let (taps, n) = put(&taps);
    unsafe { (host.text)(data, 44.0, 196.0, 38.0, 0xFF66D9EF, taps, n) };

    let (hint, n) = put("Touch the card. Press Back to return.");
    unsafe { (host.text)(data, 44.0, 246.0, 18.0, 0xFF9FB3C8, hint, n) };

    let bar_y = 292.0;
    unsafe { (host.fill_round_rect)(data, 44.0, bar_y, w - 88.0, 8.0, 4.0, 0xFF35485C) };
    let filled = ((w - 88.0) * (me.taps % 10) as f32 / 9.0).max(4.0);
    unsafe { (host.fill_round_rect)(data, 44.0, bar_y, filled, 8.0, 4.0, 0xFF4CAF50) };

    if let Some((x, y)) = me.last {
        unsafe { (host.fill_rect)(data, x - 3.0, y - 3.0, 6.0, 6.0, 0xFFFFB74D) };
    }
    // Keep the host's clock in use so an animating plug-in has it.
    let _ = unsafe { (host.now)() };
}

unsafe extern "C" fn touch(instance: *mut c_void, event: TouchEvent) -> u8 {
    let me = unsafe { &mut *(instance as *mut Instance) };
    match event.kind {
        0 => {
            me.taps += 1;
            me.last = Some((event.x, event.y));
        }
        1 => me.last = Some((event.x, event.y)),
        _ => me.last = None,
    }
    1
}

/// Let the recovery take Back, so the host can unload this library.
unsafe extern "C" fn key(_instance: *mut c_void, _key: u32) -> u8 {
    0
}

static EXPORTS: PluginExports = PluginExports {
    version: ABI_VERSION,
    create,
    destroy,
    render,
    touch,
    key,
};

#[unsafe(no_mangle)]
pub extern "C" fn skyward_plugin_entry() -> *const PluginExports {
    &EXPORTS
}
