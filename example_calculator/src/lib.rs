//! A calculator plug-in for Skyward Recovery: addition, subtraction,
//! multiplication and division on a touch keypad, drawn entirely through
//! the host API (ABI v1). The plug-in opens no file and no socket; Skyward
//! owns the panel and the touchscreen and hands this library a rectangle
//! to draw into plus the touches that land in it. The file callbacks
//! appended to `HostApi` in the current v1 layout are available but this
//! calculator does not need them. There is no clock callback either: a
//! plug-in gets time from `std::time` when it needs it.
//!
//! The arithmetic lives in [`calc`], which knows nothing about drawing.

#[allow(dead_code)]
mod abi;
mod calc;

use abi::{ABI_VERSION, HostApi, PluginExports, TouchEvent};
use calc::{Calculator, Key, Op};
use std::os::raw::c_void;

// Colours are 0xAARRGGBB, as the ABI defines them.
const BACKGROUND: u32 = 0xFF121820;
const DISPLAY_CARD: u32 = 0xFF1D2836;
const KEY_CARD: u32 = 0xFF263442;
const KEY_PRESSED: u32 = 0xFF3D5269;
const FUNCTION_CARD: u32 = 0xFF33465C;
const OPERATOR_CARD: u32 = 0xFF8A5A1E;
const OPERATOR_PRESSED: u32 = 0xFFB57828;
const EQUALS_CARD: u32 = 0xFF1E6B4F;
const EQUALS_PRESSED: u32 = 0xFF2A8F69;
const TEXT: u32 = 0xFFFFFFFF;
const MUTED: u32 = 0xFF9FB3C8;
const ACCENT: u32 = 0xFF66D9EF;
const ERROR_TEXT: u32 = 0xFFFF8A80;

/// One keypad button: its label, what it does, and which colours it wears.
struct Button {
    label: &'static str,
    key: Key,
    kind: ButtonKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonKind {
    Digit,
    Function,
    Operator,
    Equals,
}

const BUTTONS: [Button; 20] = [
    Button { label: "C", key: Key::Clear, kind: ButtonKind::Function },
    Button { label: "←", key: Key::Backspace, kind: ButtonKind::Function },
    Button { label: "%", key: Key::Percent, kind: ButtonKind::Function },
    Button { label: "÷", key: Key::Op(Op::Divide), kind: ButtonKind::Operator },
    Button { label: "7", key: Key::Digit(7), kind: ButtonKind::Digit },
    Button { label: "8", key: Key::Digit(8), kind: ButtonKind::Digit },
    Button { label: "9", key: Key::Digit(9), kind: ButtonKind::Digit },
    Button { label: "×", key: Key::Op(Op::Multiply), kind: ButtonKind::Operator },
    Button { label: "4", key: Key::Digit(4), kind: ButtonKind::Digit },
    Button { label: "5", key: Key::Digit(5), kind: ButtonKind::Digit },
    Button { label: "6", key: Key::Digit(6), kind: ButtonKind::Digit },
    Button { label: "−", key: Key::Op(Op::Subtract), kind: ButtonKind::Operator },
    Button { label: "1", key: Key::Digit(1), kind: ButtonKind::Digit },
    Button { label: "2", key: Key::Digit(2), kind: ButtonKind::Digit },
    Button { label: "3", key: Key::Digit(3), kind: ButtonKind::Digit },
    Button { label: "+", key: Key::Op(Op::Add), kind: ButtonKind::Operator },
    Button { label: "±", key: Key::Negate, kind: ButtonKind::Function },
    Button { label: "0", key: Key::Digit(0), kind: ButtonKind::Digit },
    Button { label: ".", key: Key::Dot, kind: ButtonKind::Digit },
    Button { label: "=", key: Key::Equals, kind: ButtonKind::Equals },
];

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Where everything sits inside the rectangle the host gave us. The same
/// layout drives drawing and touch hit-testing, so a button is always
/// exactly where it is drawn, at any panel size.
struct Layout {
    display: Rect,
    keys: [Rect; 20],
}

fn layout(w: f32, h: f32) -> Layout {
    let pad = (w * 0.04).max(8.0);
    let gap = (w * 0.025).max(6.0);
    let display_h = (h * 0.21).clamp(72.0, h * 0.4);
    let display = Rect { x: pad, y: pad, w: (w - pad * 2.0).max(0.0), h: display_h };

    let keys_top = pad + display_h + gap * 1.5;
    let key_w = ((w - pad * 2.0 - gap * 3.0) / 4.0).max(0.0);
    let key_h = (((h - pad - keys_top) - gap * 4.0) / 5.0).max(0.0);

    let mut keys = [Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }; 20];
    for (i, rect) in keys.iter_mut().enumerate() {
        let (col, row) = ((i % 4) as f32, (i / 4) as f32);
        *rect = Rect {
            x: pad + col * (key_w + gap),
            y: keys_top + row * (key_h + gap),
            w: key_w,
            h: key_h,
        };
    }
    Layout { display, keys }
}

struct Instance {
    host: *const HostApi,
    calc: Calculator,
    /// The size of the rectangle last drawn into; touches are hit-tested
    /// against the layout for this size.
    viewport: (f32, f32),
    pressed: Option<usize>,
}

unsafe extern "C" fn create(host: *const HostApi) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(Instance {
        host,
        calc: Calculator::new(),
        viewport: (0.0, 0.0),
        pressed: None,
    })) as *mut c_void
}

unsafe extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe { drop(Box::from_raw(instance as *mut Instance)) };
    }
}

/// Draw one line of text through the host's font.
unsafe fn text(host: &HostApi, data: *mut c_void, s: &str, x: f32, baseline: f32, px: f32, color: u32) {
    unsafe { (host.text)(data, x, baseline, px, color, s.as_ptr(), s.len()) };
}

unsafe fn text_width(host: &HostApi, data: *mut c_void, s: &str, px: f32) -> f32 {
    unsafe { (host.text_width)(data, px, s.as_ptr(), s.len()) }
}

/// Draw `s` centred in `rect`, shrinking it until it fits the width.
unsafe fn centred(host: &HostApi, data: *mut c_void, s: &str, rect: Rect, mut px: f32, color: u32) {
    let room = (rect.w - px * 0.4).max(1.0);
    while px > 10.0 && unsafe { text_width(host, data, s, px) } > room {
        px *= 0.9;
    }
    let width = unsafe { text_width(host, data, s, px) };
    let x = rect.x + (rect.w - width) / 2.0;
    // The host draws from a baseline; 0.35em below centre sits a line of
    // digits and symbols optically in the middle of its button.
    unsafe { text(host, data, s, x, rect.y + rect.h / 2.0 + px * 0.35, px, color) };
}

/// Draw `s` right-aligned ending at `right`, shrinking it until it fits
/// `room`.
unsafe fn right_aligned(
    host: &HostApi,
    data: *mut c_void,
    s: &str,
    right: f32,
    baseline: f32,
    mut px: f32,
    room: f32,
    color: u32,
) {
    while px > 10.0 && unsafe { text_width(host, data, s, px) } > room {
        px *= 0.9;
    }
    let width = unsafe { text_width(host, data, s, px) };
    unsafe { text(host, data, s, right - width, baseline, px, color) };
}

unsafe extern "C" fn render(instance: *mut c_void, data: *mut c_void, w: u32, h: u32) {
    if instance.is_null() {
        return;
    }
    let me = unsafe { &mut *(instance as *mut Instance) };
    if me.host.is_null() {
        return;
    }
    let host = unsafe { &*me.host };
    let (w, h) = (w as f32, h as f32);
    me.viewport = (w, h);
    let place = layout(w, h);
    let radius = (place.keys[0].w.min(place.keys[0].h) * 0.22).max(4.0);

    unsafe { (host.fill_rect)(data, 0.0, 0.0, w, h, BACKGROUND) };

    // Display card: title and the running sum on top, the big number below.
    let d = place.display;
    unsafe { (host.fill_round_rect)(data, d.x, d.y, d.w, d.h, radius, DISPLAY_CARD) };
    let inset = (w * 0.05).max(12.0);
    let title_px = (w * 0.045).clamp(14.0, 44.0);
    unsafe { text(host, data, "計算器", d.x + inset, d.y + inset + title_px, title_px, ACCENT) };

    let expression = me.calc.expression().to_string();
    if !expression.is_empty() {
        let px = (w * 0.042).clamp(13.0, 40.0);
        unsafe {
            right_aligned(host, data, &expression, d.x + d.w - inset, d.y + inset + px, px, d.w * 0.62, MUTED)
        };
    }

    let display = me.calc.display();
    let is_error = display == "錯誤";
    let px = (w * 0.125).clamp(28.0, 120.0);
    unsafe {
        right_aligned(
            host,
            data,
            &display,
            d.x + d.w - inset,
            d.y + d.h - inset * 0.8,
            px,
            d.w - inset * 2.0,
            if is_error { ERROR_TEXT } else { TEXT },
        )
    };

    // Keypad.
    let label_px = (place.keys[0].w * 0.34).clamp(16.0, 72.0);
    for (i, button) in BUTTONS.iter().enumerate() {
        let rect = place.keys[i];
        let pressed = me.pressed == Some(i);
        let card = match (button.kind, pressed) {
            (ButtonKind::Digit, false) => KEY_CARD,
            (ButtonKind::Digit, true) => KEY_PRESSED,
            (ButtonKind::Function, false) => FUNCTION_CARD,
            (ButtonKind::Function, true) => KEY_PRESSED,
            (ButtonKind::Operator, false) => OPERATOR_CARD,
            (ButtonKind::Operator, true) => OPERATOR_PRESSED,
            (ButtonKind::Equals, false) => EQUALS_CARD,
            (ButtonKind::Equals, true) => EQUALS_PRESSED,
        };
        unsafe { (host.fill_round_rect)(data, rect.x, rect.y, rect.w, rect.h, radius, card) };
        let ink = if button.kind == ButtonKind::Function && button.label == "C" {
            ERROR_TEXT
        } else {
            TEXT
        };
        unsafe { centred(host, data, button.label, rect, label_px, ink) };
    }
}

unsafe extern "C" fn touch(instance: *mut c_void, event: TouchEvent) -> u8 {
    if instance.is_null() {
        return 0;
    }
    let me = unsafe { &mut *(instance as *mut Instance) };
    let (w, h) = me.viewport;
    if w <= 0.0 || h <= 0.0 {
        return 1;
    }
    let place = layout(w, h);
    match event.kind {
        // Finger down: act at once, and remember the button so it can be
        // drawn pressed until the finger lifts.
        0 => {
            me.pressed = place.keys.iter().position(|rect| rect.contains(event.x, event.y));
            if let Some(i) = me.pressed {
                me.calc.press(BUTTONS[i].key);
            }
        }
        // Finger moved: the highlight follows whether it is still on the
        // button it pressed. The press itself already happened.
        1 => {
            if let Some(i) = me.pressed {
                if !place.keys[i].contains(event.x, event.y) {
                    me.pressed = None;
                }
            }
        }
        // Finger lifted.
        _ => me.pressed = None,
    }
    1
}

/// Let the recovery take every key, so Back leaves the plug-in and the
/// host can unload this library.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_fills_the_rectangle_without_overlap() {
        for (w, h) in [(1008.0, 1968.0), (720.0, 1280.0), (1440.0, 900.0), (360.0, 640.0)] {
            let place = layout(w, h);
            assert!(place.display.x + place.display.w <= w);
            for rect in place.keys {
                assert!(rect.w > 0.0 && rect.h > 0.0, "{w}x{h}");
                assert!(rect.x >= 0.0 && rect.x + rect.w <= w + 0.01, "{w}x{h}");
                assert!(rect.y >= place.display.y + place.display.h, "{w}x{h}");
                assert!(rect.y + rect.h <= h + 0.01, "{w}x{h}");
            }
        }
    }

    #[test]
    fn keypad_has_the_four_operations_and_equals() {
        let labels: Vec<&str> = BUTTONS.iter().map(|b| b.label).collect();
        for label in ["+", "−", "×", "÷", "=", "C", "."] {
            assert!(labels.contains(&label), "missing {label}");
        }
        assert_eq!(BUTTONS.len(), 20);
    }
}
