//! Skyward Image Browser: a file browser that shows only folders and
//! PNG/JPEG images, as thumbnails, with a full-screen viewer.
//!
//! Built against the current `feat-plugin` ABI (version 1): the host
//! enumerates folders and reads files for the plug-in (`storage`
//! permission, so paths start at `/`), the plug-in decodes images itself
//! and hands RGBA bitmaps back through `bitmap_draw`, and every touch
//! carries a finger id so a pinch can zoom the full-screen viewer.
//!
//! Two host behaviours shape the design. Touch and key handlers must
//! answer within about 50 ms, so they only record intent; scanning and
//! decoding happen in `render`. And the host redraws on input rather
//! than continuously, so a frame decodes thumbnails within a time budget
//! and leaves the rest as placeholders until the next touch or scroll.
//! The host sends all fingers of one report in a batch, calling `touch`
//! once per finger; the state below gathers those calls into one gesture.

// The copied ABI table names callbacks this plug-in does not all use.
#![allow(dead_code)]

mod abi;
mod browser;
mod host;
mod image;

use abi::{HostApi, PluginExports, TouchEvent, ABI_VERSION, KEY_BACK, KEY_VOLUME_DOWN, KEY_VOLUME_UP};
use browser::{Entry, Grid};
use host::Host;
use image::{Bitmap, Decoded, Fit};
use std::collections::{HashMap, VecDeque};
use std::os::raw::c_void;
use std::rc::Rc;
use std::time::{Duration, Instant};

const BACKGROUND: u32 = 0x0012_1820;
const PANEL: u32 = 0x001C_2632;
const CARD: u32 = 0x001E_2A38;
const CARD_EDGE: u32 = 0x002C_3E52;
const TEXT: u32 = 0x00F2_F5F8;
const MUTED: u32 = 0x009F_B0C0;
const ACCENT: u32 = 0x004C_C2FF;
const FOLDER: u32 = 0x00F2_C14E;
const FOLDER_DARK: u32 = 0x00C7_9428;
const ERROR: u32 = 0x00FF_8A7A;
const BLACK: u32 = 0x0000_0000;

/// Where browsing starts: shared storage, where DCIM and Pictures live.
const START: &str = "/sdcard";
/// Thumbnail bitmap size in the cache; the grid scales it to the cell.
const THUMB_W: u32 = 256;
const THUMB_H: u32 = 210;
/// Thumbnail cache ceiling, oldest evicted first.
const THUMB_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// How long one frame may spend decoding thumbnails before leaving
/// placeholders for the next input-driven redraw. The host stops a
/// plug-in that has not finished a frame within about two seconds.
const DECODE_BUDGET: Duration = Duration::from_millis(900);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Browse,
    View,
}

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
    fn centre(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

struct TouchState {
    start_x: f32,
    start_y: f32,
    last_x: f32,
    last_y: f32,
    moved: f32,
}

/// Two fingers held together in the viewer. Distances and centroids are in
/// plug-in coordinates; `zoom` is the level the pinch started from, so every
/// move scales from that fixed base rather than accumulating rounding error.
#[derive(Clone, Copy)]
struct Pinch {
    ids: (u8, u8),
    dist: f32,
    centre_x: f32,
    centre_y: f32,
    zoom: f32,
}

struct Browser {
    host: *const HostApi,
    path: String,
    entries: Vec<Entry>,
    truncated: bool,
    scan_error: Option<String>,
    need_scan: bool,
    scroll: f32,
    scroll_history: HashMap<String, f32>,
    mode: Mode,
    /// Index into `entries` of the image being viewed.
    viewing: usize,
    viewer: Option<Rc<Decoded>>,
    viewer_error: Option<String>,
    need_viewer_decode: bool,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    viewport: (f32, f32),
    /// Every finger the host says this plug-in owns, keyed by `TouchEvent::finger`.
    touches: HashMap<u8, TouchState>,
    pinch: Option<Pinch>,
    /// Whether this gesture ever held two fingers, so the final lift does
    /// not turn a pinch into a tap or a swipe.
    gesture_multi: bool,
    last_tap: Option<(Instant, f32, f32)>,
    thumbs: HashMap<String, Option<Rc<Bitmap>>>,
    thumb_order: VecDeque<String>,
    thumb_bytes: usize,
    pending_thumbs: bool,
}

impl Browser {
    fn new(host: *const HostApi) -> Browser {
        Browser {
            host,
            path: START.to_string(),
            entries: Vec::new(),
            truncated: false,
            scan_error: None,
            need_scan: true,
            scroll: 0.0,
            scroll_history: HashMap::new(),
            mode: Mode::Browse,
            viewing: 0,
            viewer: None,
            viewer_error: None,
            need_viewer_decode: false,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            viewport: (0.0, 0.0),
            touches: HashMap::new(),
            pinch: None,
            gesture_multi: false,
            last_tap: None,
            thumbs: HashMap::new(),
            thumb_order: VecDeque::new(),
            thumb_bytes: 0,
            pending_thumbs: false,
        }
    }

    fn header_h(&self) -> f32 {
        (self.viewport.1 * 0.095).clamp(132.0, 196.0)
    }

    fn grid(&self) -> Grid {
        Grid::new(self.viewport.0, self.header_h())
    }

    /// Forget any in-progress gesture. Called whenever the view changes so a
    /// finger held across a navigation cannot drag the new page.
    fn clear_touches(&mut self) {
        self.touches.clear();
        self.pinch = None;
        self.gesture_multi = false;
        self.last_tap = None;
    }

    /// Pick the two lowest finger ids as the pinch pair, so adding a third
    /// finger does not change which two distances define the zoom.
    fn pinch_pair(&self) -> Option<(u8, u8)> {
        let mut ids: Vec<u8> = self.touches.keys().copied().collect();
        ids.sort_unstable();
        ids.first().zip(ids.get(1)).map(|(a, b)| (*a, *b))
    }

    fn gesture(&self, a: u8, b: u8) -> Option<(f32, f32, f32)> {
        let first = self.touches.get(&a)?;
        let second = self.touches.get(&b)?;
        let dx = first.last_x - second.last_x;
        let dy = first.last_y - second.last_y;
        Some(((dx * dx + dy * dy).sqrt(), (first.last_x + second.last_x) / 2.0, (first.last_y + second.last_y) / 2.0))
    }

    /// Start or re-base a pinch from the fingers currently held.
    fn begin_pinch(&mut self) {
        let Some((a, b)) = self.pinch_pair() else {
            self.pinch = None;
            return;
        };
        let Some((dist, cx, cy)) = self.gesture(a, b) else {
            self.pinch = None;
            return;
        };
        self.pinch = Some(Pinch { ids: (a, b), dist, centre_x: cx, centre_y: cy, zoom: self.zoom });
    }

    fn go_to(&mut self, path: String, restore_scroll: bool) {
        self.clear_touches();
        self.scroll_history.insert(self.path.clone(), self.scroll);
        self.scroll = if restore_scroll {
            self.scroll_history.get(&path).copied().unwrap_or(0.0)
        } else {
            0.0
        };
        self.path = path;
        self.mode = Mode::Browse;
        self.need_scan = true;
        self.pending_thumbs = false;
    }

    fn go_up(&mut self) -> bool {
        match browser::parent(&self.path) {
            Some(parent) => {
                self.go_to(parent, true);
                true
            }
            None => false,
        }
    }

    fn image_indices(&self) -> Vec<usize> {
        self.entries.iter().enumerate().filter(|(_, e)| !e.is_dir).map(|(i, _)| i).collect()
    }

    fn open_image(&mut self, index: usize) {
        self.clear_touches();
        self.viewing = index;
        self.mode = Mode::View;
        self.need_viewer_decode = true;
        self.viewer = None;
        self.viewer_error = None;
        self.zoom = 1.0;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
    }

    /// Move to the previous/next image in the folder. Returns whether
    /// there was one.
    fn step_image(&mut self, delta: isize) -> bool {
        let images = self.image_indices();
        let Some(at) = images.iter().position(|i| *i == self.viewing) else { return false };
        let next = at as isize + delta;
        if next < 0 || next as usize >= images.len() {
            return false;
        }
        self.open_image(images[next as usize]);
        true
    }

    fn scan(&mut self, host: &Host) {
        self.need_scan = false;
        match host.list_dir(&self.path) {
            Ok((raw, truncated)) => {
                self.truncated = truncated;
                self.scan_error = None;
                self.entries = raw
                    .into_iter()
                    .filter_map(|item| {
                        // Paths cross the host boundary as UTF-8, so a
                        // name that is not UTF-8 cannot be opened anyway.
                        let name = String::from_utf8(item.name).ok()?;
                        browser::visible(item.kind, &name).then_some(Entry {
                            name,
                            is_dir: item.kind == abi::KIND_DIR,
                            size: item.size,
                            modified: item.modified,
                        })
                    })
                    .collect();
                browser::sort_entries(&mut self.entries);
            }
            Err(code) => {
                self.entries.clear();
                self.truncated = false;
                self.scan_error = Some(host::describe_error(code).to_string());
            }
        }
    }

    fn thumb_key(&self, entry: &Entry) -> String {
        format!("{}|{}|{}", entry.path_in(&self.path), entry.size, entry.modified)
    }

    fn cache_thumb(&mut self, key: String, thumb: Option<Rc<Bitmap>>) {
        if let Some(old) = self.thumbs.insert(key.clone(), thumb.clone()) {
            if let Some(bitmap) = old {
                self.thumb_bytes -= bitmap.byte_len();
            }
        } else {
            self.thumb_order.push_back(key);
        }
        if let Some(bitmap) = &thumb {
            self.thumb_bytes += bitmap.byte_len();
        }
        while self.thumb_bytes > THUMB_CACHE_BYTES {
            let Some(oldest) = self.thumb_order.pop_front() else { break };
            if let Some(Some(bitmap)) = self.thumbs.remove(&oldest) {
                self.thumb_bytes -= bitmap.byte_len();
            }
        }
    }

    /// Decode thumbnails for the visible images that lack one, within
    /// the frame budget. Sets `pending_thumbs` when some are left over.
    fn decode_visible_thumbs(&mut self, host: &Host, grid: &Grid) {
        self.pending_thumbs = false;
        let range = grid.visible_range(self.entries.len(), self.scroll, self.viewport.1);
        let started = Instant::now();
        let mut decoded_any = false;
        for index in range {
            let entry = &self.entries[index];
            if entry.is_dir {
                continue;
            }
            let key = self.thumb_key(entry);
            if self.thumbs.contains_key(&key) {
                continue;
            }
            if decoded_any && started.elapsed() > DECODE_BUDGET {
                self.pending_thumbs = true;
                break;
            }
            let path = entry.path_in(&self.path);
            let thumb = decode_thumbnail(host, &path).map(Rc::new);
            self.cache_thumb(key, thumb);
            decoded_any = true;
        }
    }

    fn decode_viewer(&mut self, host: &Host) {
        self.need_viewer_decode = false;
        let Some(entry) = self.entries.get(self.viewing).cloned() else {
            self.viewer_error = Some("圖片不存在".to_string());
            return;
        };
        let path = entry.path_in(&self.path);
        // Decode at up to twice the viewport (bounded), so zooming has
        // real pixels to show without sending an enormous bitmap each
        // frame.
        let max_w = (self.viewport.0 * 2.0).clamp(512.0, 2048.0) as u32;
        let max_h = (self.viewport.1 * 2.0).clamp(512.0, 2048.0) as u32;
        match host.read_file(&path) {
            Ok(bytes) => match image::decode(&bytes, max_w, max_h, Fit::Inside) {
                Some(decoded) => {
                    self.viewer = Some(Rc::new(decoded));
                    self.viewer_error = None;
                }
                None => self.viewer_error = Some("無法解碼這張圖片".to_string()),
            },
            Err(code) => self.viewer_error = Some(host::describe_error(code).to_string()),
        }
    }

    fn render(&mut self, data: *mut c_void, w: u32, h: u32) {
        self.viewport = (w as f32, h as f32);
        let Some(host) = (unsafe { Host::new(self.host, data) }) else { return };
        match self.mode {
            Mode::Browse => self.render_browse(&host),
            Mode::View => self.render_viewer(&host),
        }
    }

    fn render_browse(&mut self, host: &Host) {
        let (w, h) = self.viewport;
        if self.need_scan {
            self.scan(host);
        }
        let grid = self.grid();
        self.scroll = self.scroll.clamp(0.0, grid.max_scroll(self.entries.len(), h));
        self.decode_visible_thumbs(host, &grid);

        host.fill_rect(0.0, 0.0, w, h, BACKGROUND);
        self.draw_header(host);
        if let Some(error) = &self.scan_error {
            centred_text(host, w, h * 0.42, title_px(w), ERROR, "無法開啟這個資料夾");
            centred_text(host, w, h * 0.42 + title_px(w) * 1.6, label_px(w), MUTED, error);
            centred_text(
                host,
                w,
                h * 0.42 + title_px(w) * 3.0,
                label_px(w),
                MUTED,
                "可按「上層」回到上一層，或重新整理再試一次",
            );
            return;
        }
        if self.entries.is_empty() {
            centred_text(host, w, h * 0.45, title_px(w), MUTED, "這個資料夾沒有圖片或子資料夾");
            return;
        }

        let range = grid.visible_range(self.entries.len(), self.scroll, h);
        for index in range {
            let entry = self.entries[index].clone();
            let (x, y, cw, _ch) = grid.cell(index, self.scroll);
            if y + grid.cell_h < grid.top || y > h {
                continue;
            }
            host.fill_round_rect(x, y, cw, grid.cell_h, 14.0, CARD);
            if entry.is_dir {
                draw_folder(host, x, y, cw, grid.thumb_h);
            } else {
                match self.thumbs.get(&self.thumb_key(&entry)) {
                    Some(Some(bitmap)) => {
                        host.bitmap(x, y, cw.round() as u32, grid.thumb_h.round() as u32, bitmap.w, bitmap.h, &bitmap.rgba);
                    }
                    Some(None) => {
                        centred_text(host, x * 2.0 + cw, y + grid.thumb_h / 2.0, label_px(w), ERROR, "無法讀取");
                    }
                    None => {
                        centred_text(host, x * 2.0 + cw, y + grid.thumb_h / 2.0, label_px(w), MUTED, "載入中…");
                    }
                }
            }
            let name = browser::truncate(&entry.name, cw - 16.0, |s| estimate_width(s, label_px(w)));
            host.text(x + 8.0, y + grid.thumb_h + label_px(w) * 1.25, label_px(w), TEXT, &name);
            let detail = if entry.is_dir {
                "資料夾".to_string()
            } else {
                browser::format_size(entry.size)
            };
            host.text(x + 8.0, y + grid.thumb_h + label_px(w) * 2.45, small_px(w), MUTED, &detail);
        }

        // Scrollbar.
        let max_scroll = grid.max_scroll(self.entries.len(), h);
        if max_scroll > 0.0 {
            let track_h = h - grid.top - grid.pad;
            let thumb_h = (track_h * h / (h + max_scroll)).max(48.0);
            let thumb_y = grid.top + (track_h - thumb_h) * (self.scroll / max_scroll);
            host.fill_round_rect(w - 10.0, thumb_y, 5.0, thumb_h, 2.5, ACCENT);
        }

        if self.pending_thumbs || self.truncated {
            let note = if self.pending_thumbs {
                "還有縮圖未載入，點按或滑動繼續"
            } else {
                "資料夾項目過多，只顯示前一部分"
            };
            let px = label_px(w);
            let width = estimate_width(note, px) + 36.0;
            let x = (w - width) / 2.0;
            let y = h - px * 2.6;
            host.fill_round_rect(x, y, width, px * 1.9, px * 0.95, PANEL);
            centred_text(host, w, y + px * 1.28, px, MUTED, note);
        }
    }

    fn header_buttons(&self) -> (Rect, Rect) {
        let (w, _) = self.viewport;
        let header_h = self.header_h();
        let button_h = header_h * 0.52;
        let y = (header_h - button_h) / 2.0;
        let refresh_w = (w * 0.17).clamp(120.0, 190.0);
        let up_w = (w * 0.13).clamp(96.0, 150.0);
        let pad = (w * 0.03).max(10.0);
        let refresh = Rect { x: w - pad - refresh_w, y, w: refresh_w, h: button_h };
        let up = Rect { x: refresh.x - 12.0 - up_w, y, w: up_w, h: button_h };
        (up, refresh)
    }

    fn draw_header(&self, host: &Host) {
        let (w, _) = self.viewport;
        let header_h = self.header_h();
        host.fill_rect(0.0, 0.0, w, header_h, PANEL);
        let pad = (w * 0.03).max(10.0);
        let (up, refresh) = self.header_buttons();
        let title_room = up.x - pad - 12.0;
        let path = browser::truncate(&self.path, title_room, |s| estimate_width(s, label_px(w)));
        host.text(pad, header_h * 0.44, title_px(w), TEXT, "圖片瀏覽器");
        host.text(pad, header_h * 0.44 + label_px(w) * 1.7, label_px(w), MUTED, &path);

        let folders = self.entries.iter().filter(|e| e.is_dir).count();
        let images = self.entries.len() - folders;
        let count = format!("{folders} 個資料夾 · {images} 張圖片");
        host.text(pad, header_h - small_px(w) * 0.7, small_px(w), MUTED, &count);

        draw_button(host, up, "↑ 上層", browser::parent(&self.path).is_some(), w);
        draw_button(host, refresh, "重新整理", true, w);
    }

    fn viewer_buttons(&self) -> [Rect; 5] {
        let (w, h) = self.viewport;
        let bar_h = (h * 0.075).clamp(92.0, 150.0);
        let y = h - bar_h + bar_h * 0.16;
        let button_h = bar_h * 0.68;
        let pad = (w * 0.03).max(10.0);
        let gap = 12.0;
        let widths = [0.16, 0.11, 0.11, 0.11, 0.11];
        let mut x = pad;
        let mut rects = [Rect::default(); 5];
        for (i, fraction) in widths.iter().enumerate() {
            let bw = w * fraction;
            rects[i] = Rect { x, y, w: bw, h: button_h };
            x += bw + gap;
        }
        rects
    }

    fn render_viewer(&mut self, host: &Host) {
        let (w, h) = self.viewport;
        if self.need_viewer_decode {
            self.decode_viewer(host);
        }
        host.fill_rect(0.0, 0.0, w, h, BLACK);
        let bar_h = (h * 0.075).clamp(92.0, 150.0);
        let area_h = h - bar_h;

        match (&self.viewer, &self.viewer_error) {
            (Some(decoded), _) => {
                let bitmap = &decoded.bitmap;
                let fit = (w / bitmap.w as f32).min(area_h / bitmap.h as f32);
                let draw_w = bitmap.w as f32 * fit * self.zoom;
                let draw_h = bitmap.h as f32 * fit * self.zoom;
                let max_pan_x = ((draw_w - w) / 2.0).max(0.0);
                let max_pan_y = ((draw_h - area_h) / 2.0).max(0.0);
                self.pan_x = self.pan_x.clamp(-max_pan_x, max_pan_x);
                self.pan_y = self.pan_y.clamp(-max_pan_y, max_pan_y);
                let x = (w - draw_w) / 2.0 + self.pan_x;
                let y = (area_h - draw_h) / 2.0 + self.pan_y;
                host.bitmap(
                    x,
                    y,
                    draw_w.round().max(1.0) as u32,
                    draw_h.round().max(1.0) as u32,
                    bitmap.w,
                    bitmap.h,
                    &bitmap.rgba,
                );
            }
            (None, Some(error)) => {
                centred_text(host, w, area_h * 0.48, title_px(w), ERROR, "無法顯示這張圖片");
                centred_text(host, w, area_h * 0.48 + title_px(w) * 1.6, label_px(w), MUTED, error);
            }
            (None, None) => {
                centred_text(host, w, area_h * 0.5, label_px(w), MUTED, "載入中…");
            }
        }

        // Name and size over the top, controls along the bottom.
        if let Some(entry) = self.entries.get(self.viewing) {
            let dims = self
                .viewer
                .as_ref()
                .map(|d| format!("{} × {} · ", d.orig_w, d.orig_h))
                .unwrap_or_default();
            let images = self.image_indices();
            let at = images.iter().position(|i| *i == self.viewing).map(|i| i + 1).unwrap_or(0);
            let caption = format!("{}（{at} / {}）", entry.name, images.len());
            let detail = format!("{dims}{}", browser::format_size(entry.size));
            let pad = (w * 0.03).max(10.0);
            host.fill_rect(0.0, 0.0, w, title_px(w) * 2.5, PANEL);
            let name = browser::truncate(&caption, w - pad * 2.0, |s| estimate_width(s, label_px(w)));
            host.text(pad, title_px(w) * 1.15, label_px(w), TEXT, &name);
            host.text(pad, title_px(w) * 1.15 + small_px(w) * 1.6, small_px(w), MUTED, &detail);
        }

        host.fill_rect(0.0, h - bar_h, w, bar_h, PANEL);
        let buttons = self.viewer_buttons();
        let images = self.image_indices();
        let at = images.iter().position(|i| *i == self.viewing).unwrap_or(0);
        draw_button(host, buttons[0], "← 返回", true, w);
        draw_button(host, buttons[1], "‹", at > 0, w);
        draw_button(host, buttons[2], "›", at + 1 < images.len(), w);
        draw_button(host, buttons[3], "−", self.zoom > 1.0, w);
        draw_button(host, buttons[4], "+", self.zoom < 4.0, w);
        if self.zoom > 1.0 {
            let label = format!("{:.1}×", self.zoom);
            host.text(buttons[4].x + buttons[4].w + 18.0, buttons[4].centre().1 + label_px(w) * 0.35, label_px(w), MUTED, &label);
        }
    }

    /// Apply a pinch from the two fingers currently held. Zoom scales from
    /// the level at pinch start, and centre movement pans the picture so the
    /// point between the fingers stays under them.
    fn update_pinch(&mut self) {
        let Some(pinch) = self.pinch else { return };
        let Some((dist, cx, cy)) = self.gesture(pinch.ids.0, pinch.ids.1) else { return };
        let ratio = if pinch.dist > 0.0 { dist / pinch.dist } else { 1.0 };
        self.zoom = (pinch.zoom * ratio).clamp(1.0, 4.0);
        if self.zoom <= 1.0 {
            self.pan_x = 0.0;
            self.pan_y = 0.0;
        } else {
            self.pan_x += cx - pinch.centre_x;
            self.pan_y += cy - pinch.centre_y;
        }
        if let Some(p) = &mut self.pinch {
            p.centre_x = cx;
            p.centre_y = cy;
        }
    }

    fn touch(&mut self, event: TouchEvent) -> bool {
        let (w, h) = self.viewport;
        match event.kind {
            0 => {
                self.touches.insert(
                    event.finger,
                    TouchState {
                        start_x: event.x,
                        start_y: event.y,
                        last_x: event.x,
                        last_y: event.y,
                        moved: 0.0,
                    },
                );
                if self.touches.len() >= 2 {
                    self.gesture_multi = true;
                    if self.mode == Mode::View {
                        self.begin_pinch();
                    }
                }
            }
            1 => {
                let Some(touch) = self.touches.get_mut(&event.finger) else { return true };
                let dx = event.x - touch.last_x;
                let dy = event.y - touch.last_y;
                touch.moved += dx.abs() + dy.abs();
                touch.last_x = event.x;
                touch.last_y = event.y;
                if self.touches.len() >= 2 && self.mode == Mode::View {
                    self.update_pinch();
                } else if self.touches.len() == 1 {
                    match self.mode {
                        Mode::Browse => {
                            let grid = self.grid();
                            self.scroll = (self.scroll - dy)
                                .clamp(0.0, grid.max_scroll(self.entries.len(), h));
                        }
                        Mode::View => {
                            if self.zoom > 1.0 {
                                self.pan_x += dx;
                                self.pan_y += dy;
                            }
                        }
                    }
                }
            }
            2 => {
                // The host sends the lift at (0, 0); the last known position
                // of that finger is where it actually left.
                let lifted = self.touches.remove(&event.finger);
                if self.pinch.is_some_and(|p| p.ids.0 == event.finger || p.ids.1 == event.finger) {
                    self.pinch = None;
                    if self.touches.len() >= 2 && self.mode == Mode::View {
                        self.begin_pinch();
                    }
                }
                if self.touches.is_empty() {
                    let multi = std::mem::take(&mut self.gesture_multi);
                    if !multi && let Some(touch) = lifted {
                        let tap_threshold = (w * 0.025).max(16.0);
                        if touch.moved < tap_threshold {
                            self.tap(touch.start_x, touch.start_y);
                        } else if self.mode == Mode::View && self.zoom <= 1.0 {
                            let dx = touch.last_x - touch.start_x;
                            if dx < -w * 0.12 {
                                self.step_image(1);
                            } else if dx > w * 0.12 {
                                self.step_image(-1);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        true
    }

    fn tap(&mut self, x: f32, y: f32) {
        match self.mode {
            Mode::Browse => {
                let (up, refresh) = self.header_buttons();
                if up.contains(x, y) {
                    self.go_up();
                    return;
                }
                if refresh.contains(x, y) {
                    self.need_scan = true;
                    // Failed thumbnails get another chance on refresh.
                    self.thumbs.retain(|_, thumb| thumb.is_some());
                    return;
                }
                let grid = self.grid();
                if let Some(index) = grid.hit(self.entries.len(), self.scroll, x, y) {
                    let entry = self.entries[index].clone();
                    if entry.is_dir {
                        let path = entry.path_in(&self.path);
                        self.go_to(path, false);
                    } else {
                        self.open_image(index);
                    }
                }
            }
            Mode::View => {
                let buttons = self.viewer_buttons();
                if buttons[0].contains(x, y) {
                    self.clear_touches();
                    self.mode = Mode::Browse;
                    self.viewer = None;
                    return;
                }
                if buttons[1].contains(x, y) {
                    self.step_image(-1);
                    return;
                }
                if buttons[2].contains(x, y) {
                    self.step_image(1);
                    return;
                }
                if buttons[3].contains(x, y) {
                    self.zoom = (self.zoom / 1.5).max(1.0);
                    if self.zoom <= 1.0 {
                        self.pan_x = 0.0;
                        self.pan_y = 0.0;
                    }
                    return;
                }
                if buttons[4].contains(x, y) {
                    self.zoom = (self.zoom * 1.5).min(4.0);
                    return;
                }
                // Double-tap the picture to zoom in or back out.
                let now = Instant::now();
                let double = self.last_tap.is_some_and(|(at, tx, ty)| {
                    now.duration_since(at) < Duration::from_millis(350)
                        && (tx - x).abs() < 80.0
                        && (ty - y).abs() < 80.0
                });
                if double {
                    self.last_tap = None;
                    if self.zoom > 1.0 {
                        self.zoom = 1.0;
                        self.pan_x = 0.0;
                        self.pan_y = 0.0;
                    } else {
                        self.zoom = 2.5;
                    }
                } else {
                    self.last_tap = Some((now, x, y));
                }
            }
        }
    }

    fn key(&mut self, code: u32) -> bool {
        match code {
            KEY_BACK => match self.mode {
                Mode::View => {
                    self.clear_touches();
                    self.mode = Mode::Browse;
                    self.viewer = None;
                    true
                }
                Mode::Browse => {
                    // At the starting folder (or the root), Back leaves
                    // the plug-in; deeper down it climbs one folder.
                    if self.path == START || self.path == "/" {
                        false
                    } else {
                        self.go_up()
                    }
                }
            },
            KEY_VOLUME_UP => match self.mode {
                Mode::View => self.step_image(-1),
                Mode::Browse => {
                    self.scroll = (self.scroll - self.viewport.1 * 0.8).max(0.0);
                    true
                }
            },
            KEY_VOLUME_DOWN => match self.mode {
                Mode::View => self.step_image(1),
                Mode::Browse => {
                    let grid = self.grid();
                    self.scroll = (self.scroll + self.viewport.1 * 0.8)
                        .min(grid.max_scroll(self.entries.len(), self.viewport.1));
                    true
                }
            },
            _ => false,
        }
    }
}

/// Read and decode one grid thumbnail, falling back to the whole file
/// when a JPEG prefix's embedded thumbnail turns out too small to use.
fn decode_thumbnail(host: &Host, path: &str) -> Option<Bitmap> {
    let (bytes, prefix_only) = host.read_for_thumbnail(path).ok()?;
    if let Some(decoded) = image::decode(&bytes, THUMB_W, THUMB_H, Fit::Cover) {
        // A prefix that decoded through a too-small embedded thumbnail
        // still counts: `decode` only uses it when it is at least half
        // the box. A prefix that failed needs the rest of the file.
        return Some(decoded.bitmap);
    }
    if prefix_only {
        let bytes = host.read_file(path).ok()?;
        return image::decode(&bytes, THUMB_W, THUMB_H, Fit::Cover).map(|d| d.bitmap);
    }
    None
}

fn title_px(w: f32) -> f32 {
    (w * 0.045).clamp(30.0, 54.0)
}

fn label_px(w: f32) -> f32 {
    (w * 0.034).clamp(24.0, 40.0)
}

fn small_px(w: f32) -> f32 {
    (w * 0.028).clamp(20.0, 33.0)
}

/// Rough text width without a host round trip per label: full-width
/// characters take about an em, the rest about half.
fn estimate_width(text: &str, px: f32) -> f32 {
    text.chars()
        .map(|c| if (c as u32) >= 0x1100 { px } else { px * 0.55 })
        .sum()
}

/// Draw text centred on `centre_x` × 2 being the span width, matching how
/// the grid passes a cell: `span` is twice the centre. Kept simple by
/// taking the span the text should centre in, starting at 0 or at a cell.
fn centred_text(host: &Host, span: f32, baseline: f32, px: f32, color: u32, text: &str) {
    let width = host.text_width(px, text);
    host.text((span - width) / 2.0, baseline, px, color, text);
}

fn draw_button(host: &Host, rect: Rect, label: &str, enabled: bool, viewport_w: f32) {
    host.fill_round_rect(rect.x, rect.y, rect.w, rect.h, rect.h * 0.28, if enabled { CARD } else { PANEL });
    let px = label_px(viewport_w);
    let width = host.text_width(px, label);
    let (cx, cy) = rect.centre();
    host.text(cx - width / 2.0, cy + px * 0.35, px, if enabled { TEXT } else { MUTED }, label);
}

fn draw_folder(host: &Host, x: f32, y: f32, w: f32, h: f32) {
    let folder_w = w * 0.52;
    let folder_h = h * 0.52;
    let fx = x + (w - folder_w) / 2.0;
    let fy = y + (h - folder_h) / 2.0;
    // Tab, then body.
    host.fill_round_rect(fx, fy, folder_w * 0.45, folder_h * 0.32, 8.0, FOLDER_DARK);
    host.fill_round_rect(fx, fy + folder_h * 0.18, folder_w, folder_h * 0.82, 10.0, FOLDER);
}

unsafe extern "C" fn create(host: *const HostApi) -> *mut c_void {
    if host.is_null() || unsafe { (*host).version } != ABI_VERSION {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(Browser::new(host))) as *mut c_void
}

unsafe extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        drop(unsafe { Box::from_raw(instance as *mut Browser) });
    }
}

unsafe extern "C" fn render(instance: *mut c_void, data: *mut c_void, w: u32, h: u32) {
    if !instance.is_null() {
        unsafe { &mut *(instance as *mut Browser) }.render(data, w, h);
    }
}

unsafe extern "C" fn touch(instance: *mut c_void, event: TouchEvent) -> u8 {
    if instance.is_null() {
        return 0;
    }
    u8::from(unsafe { &mut *(instance as *mut Browser) }.touch(event))
}

unsafe extern "C" fn key(instance: *mut c_void, code: u32) -> u8 {
    if instance.is_null() {
        return 0;
    }
    u8::from(unsafe { &mut *(instance as *mut Browser) }.key(code))
}

static EXPORTS: PluginExports = PluginExports { version: ABI_VERSION, create, destroy, render, touch, key };

/// The one symbol Skyward looks up in `runtime.so`.
#[unsafe(no_mangle)]
pub extern "C" fn skyward_plugin_entry() -> *const PluginExports {
    &EXPORTS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewer() -> Browser {
        let mut browser = Browser::new(std::ptr::null());
        browser.viewport = (1000.0, 2000.0);
        browser.mode = Mode::View;
        browser
    }

    #[test]
    fn two_fingers_zoom_and_pan_from_a_fixed_base() {
        let mut browser = viewer();
        browser.touch(TouchEvent::new(0, 0, 1, 300.0, 800.0));
        browser.touch(TouchEvent::new(0, 1, 2, 700.0, 800.0));
        assert_eq!(browser.touches.len(), 2);
        assert!(browser.gesture_multi);
        // Spread from 400 to 600 px: 1.5x, and the centre moved right by 100.
        browser.touch(TouchEvent::new(1, 1, 2, 900.0, 800.0));
        assert!((browser.zoom - 1.5).abs() < 0.001, "zoom {}", browser.zoom);
        assert!((browser.pan_x - 100.0).abs() < 0.001, "pan_x {}", browser.pan_x);
        // A further spread multiplies against the original 400 px, not the
        // already-scaled level: 800 / 400 = 2x.
        browser.touch(TouchEvent::new(1, 0, 2, 100.0, 800.0));
        assert!((browser.zoom - 2.0).abs() < 0.001, "zoom {}", browser.zoom);
    }

    #[test]
    fn pinching_back_to_fit_resets_pan() {
        let mut browser = viewer();
        browser.touch(TouchEvent::new(0, 0, 1, 300.0, 800.0));
        browser.touch(TouchEvent::new(0, 1, 2, 700.0, 800.0));
        browser.touch(TouchEvent::new(1, 1, 2, 900.0, 800.0));
        assert!(browser.zoom > 1.0);
        // Collapse the pair: the clamp to 1x drops the pan with it.
        browser.touch(TouchEvent::new(1, 1, 2, 400.0, 800.0));
        assert_eq!(browser.zoom, 1.0);
        assert_eq!(browser.pan_x, 0.0);
        assert_eq!(browser.pan_y, 0.0);
    }

    #[test]
    fn a_pinch_does_not_become_a_tap_or_swipe_on_lift() {
        let mut browser = viewer();
        browser.touch(TouchEvent::new(0, 0, 1, 300.0, 800.0));
        browser.touch(TouchEvent::new(0, 1, 2, 700.0, 800.0));
        browser.touch(TouchEvent::new(1, 1, 2, 900.0, 800.0));
        browser.touch(TouchEvent::new(2, 0, 1, 0.0, 0.0));
        browser.touch(TouchEvent::new(2, 1, 0, 0.0, 0.0));
        assert!(browser.touches.is_empty());
        assert!(!browser.gesture_multi);
        assert!(browser.pinch.is_none());
        assert_eq!(browser.mode, Mode::View, "a pinch must not tap a button");
        assert!(browser.last_tap.is_none(), "a pinch must not count as a double tap");
        assert!(browser.zoom > 1.0, "the zoom reached during the pinch survives");
    }

    #[test]
    fn a_single_finger_still_taps_and_swipes() {
        let mut browser = viewer();
        browser.touch(TouchEvent::new(0, 3, 1, 500.0, 800.0));
        browser.touch(TouchEvent::new(2, 3, 0, 0.0, 0.0));
        assert!(browser.last_tap.is_some(), "a single tap starts a double-tap");
        assert_eq!(browser.mode, Mode::View);

        // Dragging left at fit level with one finger changes the picture.
        browser.entries.push(Entry { name: "a.png".into(), is_dir: false, size: 0, modified: -1 });
        browser.entries.push(Entry { name: "b.png".into(), is_dir: false, size: 0, modified: -1 });
        browser.viewing = 0;
        browser.touch(TouchEvent::new(0, 3, 1, 800.0, 800.0));
        browser.touch(TouchEvent::new(1, 3, 1, 100.0, 800.0));
        browser.touch(TouchEvent::new(2, 3, 0, 0.0, 0.0));
        assert_eq!(browser.viewing, 1);
    }
}
