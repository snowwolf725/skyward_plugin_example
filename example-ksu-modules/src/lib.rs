//! Skyward KernelSU Modules: manage the modules under `/data/adb/modules`
//! from recovery, in the layout of the module-manager page.
//!
//! Built against the `feat-plugin` ABI at `0898702`. With the `storage`
//! permission the host resolves file paths from `/`, so the plug-in lists
//! module folders, reads each `module.prop`, and toggles the KernelSU
//! marker files through the host: 禁用 creates an empty `disable`, 啟用
//! deletes it, 移除 creates an empty `remove`, 取消移除 deletes it.
//! Changes take effect at the next boot, as KernelSU itself applies them.
//!
//! Touch handlers only record intent (they must answer within about
//! 50 ms); scanning and marker changes happen in `render`, where the
//! host's `data` pointer is valid.

#![allow(dead_code)]

mod abi;
mod host;
mod modules;

use abi::{HostApi, PluginExports, TouchEvent, ABI_VERSION, KEY_BACK, KEY_VOLUME_DOWN, KEY_VOLUME_UP};
use host::Host;
use modules::{Action, Module, MODULES_DIR};
use std::os::raw::c_void;

const BACKGROUND: u32 = 0x0000_0000;
const CARD: u32 = 0x001C_1C1E;
const CHIP_EDGE: u32 = 0x0066_6666;
const BUTTON: u32 = 0x002C_2C2E;
const TEXT: u32 = 0x00FF_FFFF;
const MUTED: u32 = 0x0099_9999;
const ACCENT: u32 = 0x000A_84FF;
const GREEN: u32 = 0x0030_D158;
const ORANGE: u32 = 0x00FF_9F0A;
const RED: u32 = 0x00FF_453A;

#[derive(Clone, Copy, Default)]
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

/// Geometry of one module row, shared by drawing and hit-testing.
struct Layout {
    margin: f32,
    title_px: f32,
    note_px: f32,
    name_px: f32,
    sub_px: f32,
    button_px: f32,
    header_h: f32,
    row_h: f32,
    row_gap: f32,
}

impl Layout {
    fn new(w: f32) -> Layout {
        // Sizes scale off the width; the reference page is 1080 wide.
        let u = w / 1080.0;
        Layout {
            margin: 40.0 * u,
            title_px: 88.0 * u,
            note_px: 40.0 * u,
            name_px: 52.0 * u,
            sub_px: 42.0 * u,
            button_px: 44.0 * u,
            header_h: 470.0 * u,
            row_h: 380.0 * u,
            row_gap: 28.0 * u,
        }
    }
    fn row_y(&self, index: usize, scroll: f32) -> f32 {
        self.header_h + index as f32 * (self.row_h + self.row_gap) - scroll
    }
    /// The two buttons of a row: enable/disable, then remove/cancel.
    fn buttons(&self, w: f32, row_y: f32) -> (Rect, Rect) {
        let u = w / 1080.0;
        let bh = 92.0 * u;
        let by = row_y + self.row_h - bh - 36.0 * u;
        let remove_w = 300.0 * u;
        let toggle_w = 184.0 * u;
        let gap = 24.0 * u;
        let remove = Rect { x: w - self.margin - 44.0 * u - remove_w, y: by, w: remove_w, h: bh };
        let toggle = Rect { x: remove.x - gap - toggle_w, y: by, w: toggle_w, h: bh };
        (toggle, remove)
    }
}

struct Manager {
    host: *const HostApi,
    modules: Vec<Module>,
    scanned: bool,
    scan_error: Option<String>,
    pending: Option<(usize, Action)>,
    notice: Option<String>,
    scroll: f32,
    viewport: (f32, f32),
    touch: Option<(f32, f32, f32)>, // last x, last y, total movement
}

impl Manager {
    fn new(host: *const HostApi) -> Manager {
        Manager {
            host,
            modules: Vec::new(),
            scanned: false,
            scan_error: None,
            pending: None,
            notice: None,
            scroll: 0.0,
            viewport: (0.0, 0.0),
            touch: None,
        }
    }

    fn scan(&mut self, host: &Host) {
        self.scanned = true;
        self.scan_error = None;
        let entries = match host.list_dir(MODULES_DIR) {
            Ok(entries) => entries,
            Err(code) => {
                self.modules.clear();
                self.scan_error = Some(format!(
                    "讀不到 {MODULES_DIR}：{}",
                    host::describe_error(code)
                ));
                return;
            }
        };
        let mut found = Vec::new();
        for entry in entries {
            if entry.kind != abi::KIND_DIR {
                continue;
            }
            let Ok(dir) = String::from_utf8(entry.name) else { continue };
            if dir.starts_with('.') {
                continue;
            }
            let mut module = Module { dir, ..Default::default() };
            if let Ok(bytes) = host.read_small(&module.prop_path()) {
                modules::parse_prop(&mut module, &bytes);
            } else {
                module.name = module.dir.clone();
                module.id = module.dir.clone();
            }
            module.disabled = host.exists(&module.marker_path("disable"));
            module.remove = host.exists(&module.marker_path("remove"));
            found.push(module);
        }
        found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        self.modules = found;
        self.clamp_scroll();
    }

    fn run_pending(&mut self, host: &Host) {
        let Some((index, action)) = self.pending.take() else { return };
        let Some(module) = self.modules.get(index) else { return };
        let path = module.marker_path(action.marker());
        let name = module.name.clone();
        let result = if action.creates() {
            host.create_empty(&path)
        } else {
            host.remove_file(&path)
        };
        match result {
            Ok(()) => {
                if let Some(module) = self.modules.get_mut(index) {
                    action.apply(module);
                }
                self.notice = Some(match action {
                    Action::Disable => format!("{name} 已標記禁用，下次開機生效"),
                    Action::Enable => format!("{name} 已標記啟用，下次開機生效"),
                    Action::MarkRemove => format!("{name} 已標記移除，下次開機生效"),
                    Action::CancelRemove => format!("{name} 已取消移除"),
                });
            }
            Err(code) => {
                self.notice = Some(format!("{name} 操作失敗：{}", host::describe_error(code)));
            }
        }
    }

    fn content_h(&self, layout: &Layout) -> f32 {
        layout.header_h
            + self.modules.len() as f32 * (layout.row_h + layout.row_gap)
            + layout.margin
    }

    fn clamp_scroll(&mut self) {
        let (w, h) = self.viewport;
        if w <= 0.0 || h <= 0.0 {
            self.scroll = self.scroll.max(0.0);
            return;
        }
        let layout = Layout::new(w);
        let max = (self.content_h(&layout) - h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max);
    }

    fn render(&mut self, data: *mut c_void, w: u32, h: u32) {
        let Some(host) = (unsafe { Host::new(self.host, data) }) else { return };
        self.viewport = (w as f32, h as f32);
        if !self.scanned {
            self.scan(&host);
        }
        self.run_pending(&host);
        self.clamp_scroll();

        let (w, h) = (w as f32, h as f32);
        let layout = Layout::new(w);
        let u = w / 1080.0;
        host.fill_rect(0.0, 0.0, w, h, BACKGROUND);

        // Header, like the reference page.
        host.text(layout.margin, 210.0 * u, layout.title_px, TEXT, "模組管理");
        let note = format!("{MODULES_DIR} 下的模組。禁用或移除都要下次開機才生效，移除在重開機前可以取消。");
        wrap_text(&host, &note, layout.margin, 300.0 * u, w - layout.margin * 2.0, layout.note_px, MUTED);

        if let Some(error) = &self.scan_error {
            wrap_text(&host, error, layout.margin, layout.header_h + 60.0 * u, w - layout.margin * 2.0, layout.note_px, RED);
        } else if self.modules.is_empty() {
            host.text(layout.margin, layout.header_h + 60.0 * u, layout.note_px, MUTED, "沒有找到任何模組");
        }

        for (index, module) in self.modules.iter().enumerate() {
            let y = layout.row_y(index, self.scroll);
            if y + layout.row_h < layout.header_h - layout.row_h || y > h {
                continue;
            }
            draw_row(&host, &layout, w, y, module);
        }

        if let Some(notice) = &self.notice {
            let px = layout.note_px;
            let tw = host.text_width(px, notice);
            let bw = (tw + 72.0 * u).min(w - layout.margin * 2.0);
            let bx = (w - bw) / 2.0;
            let by = h - 150.0 * u;
            host.fill_round_rect(bx, by, bw, 96.0 * u, 48.0 * u, BUTTON);
            let label = truncate(&host, notice, px, bw - 56.0 * u);
            let lw = host.text_width(px, &label);
            host.text(bx + (bw - lw) / 2.0, by + 64.0 * u, px, TEXT, &label);
        }
    }

    fn touch(&mut self, event: TouchEvent) -> bool {
        let (w, _h) = self.viewport;
        if w <= 0.0 {
            return false;
        }
        match event.kind {
            0 => {
                self.touch = Some((event.x, event.y, 0.0));
                true
            }
            1 => {
                if let Some((last_x, last, moved)) = &mut self.touch {
                    let dy = event.y - *last;
                    *last_x = event.x;
                    *last = event.y;
                    *moved += dy.abs();
                    self.scroll -= dy;
                    self.clamp_scroll();
                }
                true
            }
            2 => {
                // The host sends Up at (0, 0), so tap at the last
                // position the finger was seen.
                if let Some((x, y, moved)) = self.touch.take()
                    && moved < w * 0.02
                {
                    self.tap(x, y);
                }
                true
            }
            _ => false,
        }
    }

    fn tap(&mut self, x: f32, y: f32) {
        let (w, _) = self.viewport;
        let layout = Layout::new(w);
        for (index, module) in self.modules.iter().enumerate() {
            let row_y = layout.row_y(index, self.scroll);
            let (toggle, remove) = layout.buttons(w, row_y);
            if toggle.contains(x, y) {
                self.pending = Some((index, Action::toggle_enabled(module)));
                self.notice = None;
                return;
            }
            if remove.contains(x, y) {
                self.pending = Some((index, Action::toggle_remove(module)));
                self.notice = None;
                return;
            }
        }
    }

    fn key(&mut self, code: u32) -> bool {
        let (_, h) = self.viewport;
        match code {
            KEY_VOLUME_DOWN => {
                self.scroll += h * 0.5;
                self.clamp_scroll();
                true
            }
            KEY_VOLUME_UP => {
                self.scroll -= h * 0.5;
                self.clamp_scroll();
                true
            }
            KEY_BACK => false,
            _ => false,
        }
    }
}

fn draw_row(host: &Host, layout: &Layout, w: f32, y: f32, module: &Module) {
    let u = w / 1080.0;
    let x = layout.margin;
    let card_w = w - layout.margin * 2.0;
    host.fill_round_rect(x, y, card_w, layout.row_h, 44.0 * u, CARD);
    let inner = x + 44.0 * u;
    let inner_w = card_w - 88.0 * u;

    // Name plus version chip.
    let name_y = y + 84.0 * u;
    let chip_px = layout.sub_px * 0.82;
    let chip_w = if module.version.is_empty() {
        0.0
    } else {
        host.text_width(chip_px, &module.version) + 36.0 * u
    };
    let name = truncate(host, &module.name, layout.name_px, inner_w - chip_w - 24.0 * u);
    host.text(inner, name_y, layout.name_px, TEXT, &name);
    if !module.version.is_empty() {
        let chip_x = inner + host.text_width(layout.name_px, &name) + 20.0 * u;
        let chip_h = 52.0 * u;
        let chip_y = name_y - chip_h + 12.0 * u;
        host.fill_round_rect(chip_x, chip_y, chip_w, chip_h, 14.0 * u, CHIP_EDGE);
        host.fill_round_rect(chip_x + 3.0 * u, chip_y + 3.0 * u, chip_w - 6.0 * u, chip_h - 6.0 * u, 12.0 * u, CARD);
        host.text(chip_x + 18.0 * u, chip_y + chip_h - 15.0 * u, chip_px, MUTED, &module.version);
    }

    // Author, then description.
    let author = if module.author.is_empty() { module.id.as_str() } else { module.author.as_str() };
    let author = truncate(host, author, layout.sub_px, inner_w);
    host.text(inner, y + 150.0 * u, layout.sub_px, MUTED, &author);
    if !module.description.is_empty() {
        let desc = truncate(host, &module.description, layout.sub_px, inner_w);
        host.text(inner, y + 212.0 * u, layout.sub_px, MUTED, &desc);
    }

    // Status on the left of the button row.
    let (toggle, remove) = layout.buttons(w, y);
    let status_color = if module.remove {
        RED
    } else if module.disabled {
        ORANGE
    } else {
        GREEN
    };
    host.text(inner, toggle.y + toggle.h - 30.0 * u, layout.button_px, status_color, module.status());

    draw_switch(host, toggle, !module.disabled);
    let (remove_label, remove_color) = if module.remove {
        ("取消移除", ACCENT)
    } else {
        ("移除", RED)
    };
    draw_button(host, remove, layout.button_px, remove_label, remove_color);
}

/// An enable/disable switch: pill track, white knob; knob right and a
/// green track when the module is enabled, knob left on dark grey when
/// disabled, like the reference toggle.
fn draw_switch(host: &Host, rect: Rect, on: bool) {
    let track = if on { GREEN } else { BUTTON };
    host.fill_round_rect(rect.x, rect.y, rect.w, rect.h, rect.h / 2.0, track);
    let knob = rect.h * 0.78;
    let pad = (rect.h - knob) / 2.0;
    let knob_x = if on { rect.x + rect.w - knob - pad } else { rect.x + pad };
    host.fill_round_rect(knob_x, rect.y + pad, knob, knob, knob / 2.0, TEXT);
}

fn draw_button(host: &Host, rect: Rect, px: f32, label: &str, color: u32) {
    host.fill_round_rect(rect.x, rect.y, rect.w, rect.h, rect.h / 2.0, BUTTON);
    let tw = host.text_width(px, label);
    host.text(rect.x + (rect.w - tw) / 2.0, rect.y + rect.h / 2.0 + px * 0.36, px, color, label);
}

/// Shorten `text` with an ellipsis until it fits `max_w` at `px`.
fn truncate(host: &Host, text: &str, px: f32, max_w: f32) -> String {
    if max_w <= 0.0 {
        return String::new();
    }
    if host.text_width(px, text) <= max_w {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let candidate = format!("{out}{ch}…");
        if host.text_width(px, &candidate) > max_w {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

/// Draw `text` wrapped by character to `max_w`, first baseline at `y`.
fn wrap_text(host: &Host, text: &str, x: f32, y: f32, max_w: f32, px: f32, color: u32) {
    let mut line = String::new();
    let mut baseline = y;
    for ch in text.chars() {
        let candidate = format!("{line}{ch}");
        if !line.is_empty() && host.text_width(px, &candidate) > max_w {
            host.text(x, baseline, px, color, &line);
            baseline += px * 1.45;
            line = String::new();
        }
        line.push(ch);
    }
    if !line.is_empty() {
        host.text(x, baseline, px, color, &line);
    }
}

unsafe extern "C" fn create(host: *const HostApi) -> *mut c_void {
    Box::into_raw(Box::new(Manager::new(host))) as *mut c_void
}

unsafe extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        drop(unsafe { Box::from_raw(instance as *mut Manager) });
    }
}

unsafe extern "C" fn render(instance: *mut c_void, data: *mut c_void, w: u32, h: u32) {
    if let Some(manager) = unsafe { (instance as *mut Manager).as_mut() } {
        manager.render(data, w, h);
    }
}

unsafe extern "C" fn touch(instance: *mut c_void, event: TouchEvent) -> u8 {
    match unsafe { (instance as *mut Manager).as_mut() } {
        Some(manager) => u8::from(manager.touch(event)),
        None => 0,
    }
}

unsafe extern "C" fn key(instance: *mut c_void, code: u32) -> u8 {
    match unsafe { (instance as *mut Manager).as_mut() } {
        Some(manager) => u8::from(manager.key(code)),
        None => 0,
    }
}

static EXPORTS: PluginExports = PluginExports { version: ABI_VERSION, create, destroy, render, touch, key };

/// The entry symbol the host looks up after dlopen.
#[unsafe(no_mangle)]
pub extern "C" fn skyward_plugin_entry() -> *const PluginExports {
    &EXPORTS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_do_not_overlap_and_stay_in_card() {
        let layout = Layout::new(1080.0);
        let (toggle, remove) = layout.buttons(1080.0, layout.header_h);
        assert!(toggle.x + toggle.w <= remove.x);
        assert!(remove.x + remove.w <= 1080.0 - layout.margin);
        assert!(toggle.y + toggle.h <= layout.header_h + layout.row_h);
        assert!(toggle.x > layout.margin + 200.0, "status word keeps its space");
    }

    #[test]
    fn rows_stack_without_overlap() {
        let layout = Layout::new(1200.0);
        let first = layout.row_y(0, 0.0);
        let second = layout.row_y(1, 0.0);
        assert!(second >= first + layout.row_h);
    }
}

#[cfg(test)]
mod sim {
    //! Drive the plug-in through a fake host whose file callbacks map
    //! `/data/adb/modules` onto a temp folder, like the real host would.
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::fs;
    use std::path::PathBuf;

    thread_local! {
        static ROOT: RefCell<PathBuf> = const { RefCell::new(PathBuf::new()) };
        static TEXTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static FILES: RefCell<HashMap<i64, fs::File>> = RefCell::new(HashMap::new());
        static DIRS: RefCell<HashMap<i64, std::vec::IntoIter<(u8, Vec<u8>)>>> =
            RefCell::new(HashMap::new());
        static NEXT: RefCell<i64> = const { RefCell::new(1) };
    }

    fn map(path: &[u8]) -> PathBuf {
        let path = String::from_utf8_lossy(path).into_owned();
        let rel = path.strip_prefix(MODULES_DIR).unwrap_or(&path).trim_start_matches('/');
        ROOT.with(|r| r.borrow().join(rel))
    }
    fn next_id() -> i64 {
        NEXT.with(|n| {
            let id = *n.borrow();
            *n.borrow_mut() += 1;
            id
        })
    }
    unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }

    unsafe extern "C" fn fill(_: *mut c_void, _: f32, _: f32, _: f32, _: f32, _: u32) {}
    unsafe extern "C" fn fill_r(_: *mut c_void, _: f32, _: f32, _: f32, _: f32, _: f32, _: u32) {}
    unsafe extern "C" fn text(_: *mut c_void, _: f32, _: f32, _: f32, _: u32, p: *const u8, len: usize) {
        let s = String::from_utf8_lossy(unsafe { bytes(p, len) }).into_owned();
        TEXTS.with(|t| t.borrow_mut().push(s));
    }
    unsafe extern "C" fn text_width(_: *mut c_void, px: f32, p: *const u8, len: usize) -> f32 {
        let s = String::from_utf8_lossy(unsafe { bytes(p, len) });
        s.chars().map(|c| if c.is_ascii() { px * 0.55 } else { px }).sum()
    }
    unsafe extern "C" fn http_get(_: *const u8, _: usize) -> i32 { 0 }
    unsafe extern "C" fn http_poll(_: i32, _: *mut u8, _: usize) -> i32 { -2 }
    unsafe extern "C" fn file_open(_: *mut c_void, p: *const u8, len: usize, flags: u32) -> i64 {
        let path = map(unsafe { bytes(p, len) });
        let opened = fs::OpenOptions::new()
            .read(flags & abi::FILE_READ != 0)
            .write(flags & abi::FILE_WRITE != 0)
            .create(flags & abi::FILE_CREATE != 0)
            .truncate(flags & abi::FILE_TRUNCATE != 0)
            .open(path);
        match opened {
            Ok(file) => {
                let id = next_id();
                FILES.with(|f| f.borrow_mut().insert(id, file));
                id
            }
            Err(_) => abi::FILE_IO,
        }
    }
    unsafe extern "C" fn file_read(_: *mut c_void, handle: i64, buf: *mut u8, cap: usize) -> i64 {
        use std::io::Read;
        FILES.with(|f| {
            let mut files = f.borrow_mut();
            let Some(file) = files.get_mut(&handle) else { return abi::FILE_BAD_HANDLE };
            let slice = unsafe { std::slice::from_raw_parts_mut(buf, cap) };
            file.read(slice).map(|n| n as i64).unwrap_or(abi::FILE_IO)
        })
    }
    unsafe extern "C" fn file_write(_: *mut c_void, _: i64, _: *const u8, len: usize) -> i64 {
        len as i64
    }
    unsafe extern "C" fn file_seek(_: *mut c_void, _: i64, _: i64, _: u8) -> i64 { 0 }
    unsafe extern "C" fn file_close(_: *mut c_void, handle: i64) -> i32 {
        FILES.with(|f| if f.borrow_mut().remove(&handle).is_some() { 0 } else { -3 })
    }
    unsafe extern "C" fn file_remove(_: *mut c_void, p: *const u8, len: usize) -> i32 {
        if fs::remove_file(map(unsafe { bytes(p, len) })).is_ok() { 0 } else { -2 }
    }
    unsafe extern "C" fn dir_open(_: *mut c_void, p: *const u8, len: usize) -> i64 {
        let path = map(unsafe { bytes(p, len) });
        let Ok(read) = fs::read_dir(path) else { return abi::FILE_IO };
        let entries: Vec<(u8, Vec<u8>)> = read
            .flatten()
            .map(|e| {
                let kind = if e.file_type().is_ok_and(|k| k.is_dir()) { abi::KIND_DIR } else { abi::KIND_FILE };
                (kind, e.file_name().to_string_lossy().into_owned().into_bytes())
            })
            .collect();
        let id = next_id();
        DIRS.with(|d| d.borrow_mut().insert(id, entries.into_iter()));
        id
    }
    unsafe extern "C" fn dir_next(
        _: *mut c_void,
        handle: i64,
        entry: *mut abi::DirEntry,
        name: *mut u8,
        cap: usize,
    ) -> i64 {
        DIRS.with(|d| {
            let mut dirs = d.borrow_mut();
            let Some(iter) = dirs.get_mut(&handle) else { return abi::FILE_BAD_HANDLE };
            let Some((kind, bytes)) = iter.next() else { return 0 };
            if bytes.len() > cap {
                return abi::FILE_NAME_TOO_LONG;
            }
            unsafe {
                (*entry).kind = kind;
                (*entry).name_len = bytes.len() as u32;
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), name, bytes.len());
            }
            1
        })
    }
    unsafe extern "C" fn dir_close(_: *mut c_void, handle: i64) -> i32 {
        DIRS.with(|d| if d.borrow_mut().remove(&handle).is_some() { 0 } else { -3 })
    }
    unsafe extern "C" fn stat(_: *mut c_void, p: *const u8, len: usize, info: *mut abi::FileStat) -> i32 {
        match fs::metadata(map(unsafe { bytes(p, len) })) {
            Ok(meta) => {
                unsafe {
                    (*info).kind = if meta.is_dir() { abi::KIND_DIR } else { abi::KIND_FILE };
                    (*info).size = meta.len();
                }
                0
            }
            Err(_) => -2,
        }
    }
    unsafe extern "C" fn bitmap(
        _: *mut c_void, _: f32, _: f32, _: u32, _: u32, _: u32, _: u32, _: *const u8, _: usize,
    ) -> i32 {
        0
    }
    unsafe extern "C" fn locale(_: *mut c_void, _: *mut u8, _: usize) -> i32 {
        abi::LOCALE_ERROR
    }

    fn fake_host() -> HostApi {
        HostApi {
            version: ABI_VERSION,
            fill_rect: fill,
            fill_round_rect: fill_r,
            text,
            text_width,
            http_get,
            http_poll,
            file_open,
            file_read,
            file_write,
            file_seek,
            file_close,
            file_remove,
            dir_open,
            dir_next,
            dir_close,
            stat,
            bitmap_draw: bitmap,
            locale,
        }
    }

    #[test]
    fn scan_toggle_disable_and_remove_round_trip() {
        let root = std::env::temp_dir().join(format!("ksu-sim-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (dir, prop) in [
            ("zygisksu", "id=zygisksu\nname=Zygisk Next\nversion=1.5.3\nauthor=LSPosed Developers\ndescription=Standalone Zygisk.\n"),
            ("tricky_store", "id=tricky_store\nname=AlwaysStrong [Inject]\nversion=v1.0.6.1\nauthor=Evokerr\ndescription=Strong Play Integrity.\n"),
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
            fs::write(root.join(dir).join("module.prop"), prop).unwrap();
        }
        ROOT.with(|r| *r.borrow_mut() = root.clone());

        let api = fake_host();
        let mut manager = Manager::new(&api);
        let draw = |m: &mut Manager| {
            TEXTS.with(|t| t.borrow_mut().clear());
            m.render(std::ptr::null_mut(), 1080, 2400);
            TEXTS.with(|t| t.borrow().clone())
        };
        let texts = draw(&mut manager);
        assert_eq!(manager.modules.len(), 2);
        assert!(texts.iter().any(|t| t == "Zygisk Next"));
        assert!(texts.iter().any(|t| t == "已啟用"));
        assert!(texts.iter().any(|t| t == "移除"));

        // Tap 禁用 on the first row (sorted: AlwaysStrong first).
        let layout = Layout::new(1080.0);
        let (toggle, remove) = layout.buttons(1080.0, layout.row_y(0, 0.0));
        let tap = |m: &mut Manager, r: Rect| {
            let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            m.touch(TouchEvent::new(0, 0, 1, x, y));
            m.touch(TouchEvent::new(2, 0, 0, 0.0, 0.0)); // host Up is (0,0)
        };
        tap(&mut manager, toggle);
        let texts = draw(&mut manager);
        assert!(root.join("tricky_store/disable").exists(), "disable marker created");
        assert!(texts.iter().any(|t| t == "已禁用"));

        // Tap 啟用 again: marker deleted.
        tap(&mut manager, toggle);
        draw(&mut manager);
        assert!(!root.join("tricky_store/disable").exists(), "disable marker deleted");

        // Tap 移除: remove marker created, button becomes 取消移除.
        tap(&mut manager, remove);
        let texts = draw(&mut manager);
        assert!(root.join("tricky_store/remove").exists(), "remove marker created");
        assert!(texts.iter().any(|t| t == "待移除"));
        assert!(texts.iter().any(|t| t == "取消移除"));

        // Tap 取消移除: marker deleted, button back to 移除.
        tap(&mut manager, remove);
        let texts = draw(&mut manager);
        assert!(!root.join("tricky_store/remove").exists(), "remove marker deleted");
        assert!(texts.iter().any(|t| t == "移除"));

        let _ = fs::remove_dir_all(&root);
    }
}
