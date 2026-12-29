//! The smallest closed-loop proof that a plug-in can reach the network:
//! ask the host for one GET, take its answer back through the host API and
//! draw it. The plug-in opens no socket of its own; Skyward keeps the
//! sockets, the DNS servers and the UI loop.
//!
//! ABI v1: the two network callbacks are simply part of `HostApi`. The file
//! callbacks appended later to `HostApi` are not used by this example. There
//! is no clock callback; a plug-in gets time from `std::time` itself.

// The copied ABI exposes the full boundary; this example uses only part of it.
#[allow(dead_code)]
mod abi;

use abi::{ABI_VERSION, HostApi, PluginExports, TouchEvent};
use std::os::raw::c_void;

/// The store's catalogue: the same host already knows how to reach, so a
/// working network shows a real answer here without another server.
const URL: &str = "https://raw.githubusercontent.com/snowwolf725/skyward_plugins/refs/heads/main/catalog.json";
/// The answer is small; the host copies at most this many bytes into it.
const CAP: usize = 8192;

enum State {
    Waiting,
    Done(usize),
    Failed(String),
}

struct Instance {
    host: *const HostApi,
    id: i32,
    state: State,
    body: Vec<u8>,
    tried: u32,
}

/// Ask the host once more, remembering the id its answer comes back under.
fn ask(me: &mut Instance) {
    let host = unsafe { &*me.host };
    me.id = unsafe { (host.http_get)(URL.as_ptr(), URL.len()) };
    me.tried += 1;
    me.body.clear();
    me.state = if me.id == 0 {
        State::Failed("the host would not start the GET".into())
    } else {
        State::Waiting
    };
}

unsafe extern "C" fn create(host: *const HostApi) -> *mut c_void {
    // Do not call the host here: the child must send `Ready` first. The first
    // HTTP request is started from `render`, after the host is pumping IPC.
    let me = Box::new(Instance { host, id: 0, state: State::Waiting, body: Vec::new(), tried: 0 });
    Box::into_raw(me) as *mut c_void
}

unsafe extern "C" fn destroy(instance: *mut c_void) {
    unsafe { drop(Box::from_raw(instance as *mut Instance)) };
}

/// Draw one line through the host's font.
unsafe fn line(host: &HostApi, data: *mut c_void, text: &str, x: f32, baseline: f32, px: f32, color: u32) {
    unsafe { (host.text)(data, x, baseline, px, color, text.as_ptr(), text.len()) };
}

/// Three short lines of the answer, safe to hand the host as UTF-8.
fn preview(body: &[u8]) -> [String; 3] {
    let text = String::from_utf8_lossy(body);
    let clean: Vec<char> = text.chars().take(126).map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut lines = [String::new(), String::new(), String::new()];
    for (i, chunk) in clean.chunks(42).take(3).enumerate() {
        lines[i] = chunk.iter().collect();
    }
    lines
}

unsafe extern "C" fn render(instance: *mut c_void, data: *mut c_void, w: u32, h: u32) {
    let me = unsafe { &mut *(instance as *mut Instance) };
    let host = unsafe { &*me.host };
    let (w, h) = (w as f32, h as f32);

    // Start the initial request on the first frame. `http_get` is a
    // request/acknowledgement call, so it must not run before `Ready`.
    if me.id == 0 && me.tried == 0 {
        ask(me);
    }

    // The host's loop wakes and redraws as the answer arrives; this render
    // is where the plug-in finally takes it.
    if me.id != 0 {
        let mut buf = [0u8; CAP];
        let got = unsafe { (host.http_poll)(me.id, buf.as_mut_ptr(), buf.len()) };
        match got {
            -1 => {}
            -2 => {
                let reason = String::from_utf8_lossy(&buf);
                let why: String = reason.trim_end_matches('\0').chars().take(80).collect();
                me.state = State::Failed(why);
                me.body.clear();
                me.id = 0;
            }
            n if n >= 0 => {
                let n = n as usize;
                me.body = buf[..n.min(buf.len())].to_vec();
                me.state = State::Done(me.body.len());
                me.id = 0;
            }
            _ => me.id = 0,
        }
    }

    unsafe { (host.fill_rect)(data, 0.0, 0.0, w, h, 0xFF121820) };
    unsafe { (host.fill_round_rect)(data, 24.0, 24.0, w - 48.0, 116.0, 22.0, 0xFF263442) };
    unsafe { line(host, data, "Network plug-in - ABI v1", 44.0, 82.0, 30.0, 0xFFFFFFFF) };
    unsafe { line(host, data, "GET through the host's http_get / http_poll", 44.0, 118.0, 18.0, 0xFF9FB3C8) };

    let status = match &me.state {
        State::Waiting => format!("ask #{}: waiting for the answer", me.tried),
        State::Done(n) => format!("ask #{}: OK, {n} bytes", me.tried),
        State::Failed(why) => format!("ask #{}: failed: {why}", me.tried),
    };
    unsafe { line(host, data, &status, 44.0, 196.0, 22.0, 0xFF66D9EF) };
    // Keep the failure readable even when the reason is long.
    unsafe { line(host, data, URL, 44.0, 232.0, 15.0, 0xFF9FB3C8) };

    for (i, text) in preview(&me.body).iter().enumerate() {
        unsafe { line(host, data, text, 44.0, 292.0 + i as f32 * 30.0, 18.0, 0xFFCFE3F5) };
    }
    unsafe { line(host, data, "Touch to ask again. Press Back to leave.", 44.0, (h - 40.0).max(400.0), 18.0, 0xFF9FB3C8) };
}

unsafe extern "C" fn touch(instance: *mut c_void, event: TouchEvent) -> u8 {
    if event.kind == 0 {
        ask(unsafe { &mut *(instance as *mut Instance) });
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
