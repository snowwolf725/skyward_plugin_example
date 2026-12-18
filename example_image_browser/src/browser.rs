//! What the browser shows and where: filtering, sorting, paths and grid
//! geometry. Nothing here draws or touches files, so it is unit-tested
//! directly; `lib.rs` owns the host callbacks and the state.

use crate::abi::{KIND_DIR, KIND_FILE};

/// One row of the grid: a sub-folder or an image file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: i64,
}

impl Entry {
    /// The full path the host's file callbacks are asked for.
    pub fn path_in(&self, folder: &str) -> String {
        join(folder, &self.name)
    }
}

/// Whether a directory item belongs in the browser at all: sub-folders,
/// and files whose name ends in `.png`, `.jpg` or `.jpeg` in any case.
/// Everything else — other files, symlinks and special files, which the
/// host reports as neither file nor directory — is left out.
pub fn visible(kind: u8, name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    match kind {
        KIND_DIR => true,
        KIND_FILE => is_image_name(name),
        _ => false,
    }
}

pub fn is_image_name(name: &str) -> bool {
    let lower = name.rsplit('.').next().unwrap_or("");
    name.contains('.') && matches!(lower.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg")
}

/// Folders first, then images, each alphabetical ignoring case, with the
/// exact name as the tie-break so the order is stable.
pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

pub fn join(folder: &str, name: &str) -> String {
    if folder == "/" {
        format!("/{name}")
    } else {
        format!("{}/{name}", folder.trim_end_matches('/'))
    }
}

/// The folder above `path`, or `None` at the root. The host refuses `..`
/// in paths, so going up is done by trimming the path we already hold.
pub fn parent(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(0) | None => Some("/".to_string()),
        Some(at) => Some(trimmed[..at].to_string()),
    }
}

/// `1536` → `1.5 KB`, for the label under a thumbnail.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Shorten `text` with an ellipsis until `width` says it fits. `width`
/// measures a string at the size it will be drawn.
pub fn truncate(text: &str, max_width: f32, width: impl Fn(&str) -> f32) -> String {
    if width(text) <= max_width {
        return text.to_string();
    }
    let mut kept: Vec<char> = text.chars().collect();
    while !kept.is_empty() {
        kept.pop();
        let candidate: String = kept.iter().collect::<String>() + "…";
        if width(&candidate) <= max_width {
            return candidate;
        }
    }
    "…".to_string()
}

/// The grid's measurements for one viewport size.
#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub pad: f32,
    pub gap: f32,
    pub cols: usize,
    pub cell_w: f32,
    /// Height of the thumbnail area at the top of a cell.
    pub thumb_h: f32,
    /// Whole cell height, thumbnail plus its two label lines.
    pub cell_h: f32,
    /// Y of the first row, below the header.
    pub top: f32,
}

impl Grid {
    pub fn new(w: f32, header_h: f32) -> Grid {
        let pad = (w * 0.03).max(10.0);
        let gap = (w * 0.02).max(6.0);
        // Three columns on a phone held upright, more when the rectangle
        // is wide, so cells stay roughly the same size.
        let cols = ((w / 340.0).round() as usize).clamp(3, 6);
        let cell_w = (w - pad * 2.0 - gap * (cols - 1) as f32) / cols as f32;
        let thumb_h = cell_w * 0.82;
        Grid { pad, gap, cols, cell_w, thumb_h, cell_h: thumb_h + cell_w * 0.36, top: header_h + gap }
    }

    pub fn rows(&self, count: usize) -> usize {
        count.div_ceil(self.cols)
    }

    /// Total scrollable content height for `count` entries.
    pub fn content_h(&self, count: usize) -> f32 {
        let rows = self.rows(count) as f32;
        if rows == 0.0 { 0.0 } else { rows * self.cell_h + (rows - 1.0) * self.gap }
    }

    pub fn max_scroll(&self, count: usize, viewport_h: f32) -> f32 {
        (self.top + self.content_h(count) + self.pad - viewport_h).max(0.0)
    }

    /// The cell rectangle for entry `index` at scroll offset `scroll`.
    pub fn cell(&self, index: usize, scroll: f32) -> (f32, f32, f32, f32) {
        let col = (index % self.cols) as f32;
        let row = (index / self.cols) as f32;
        (
            self.pad + col * (self.cell_w + self.gap),
            self.top + row * (self.cell_h + self.gap) - scroll,
            self.cell_w,
            self.cell_h,
        )
    }

    /// Which entry a point falls on, if any.
    pub fn hit(&self, count: usize, scroll: f32, x: f32, y: f32) -> Option<usize> {
        if y < self.top {
            return None;
        }
        let col = ((x - self.pad) / (self.cell_w + self.gap)).floor();
        let row = ((y - self.top + scroll) / (self.cell_h + self.gap)).floor();
        if col < 0.0 || row < 0.0 || col as usize >= self.cols {
            return None;
        }
        let index = row as usize * self.cols + col as usize;
        if index >= count {
            return None;
        }
        // Reject the gaps between cells.
        let (cx, cy, cw, ch) = self.cell(index, scroll);
        (x >= cx && x < cx + cw && y >= cy && y < cy + ch).then_some(index)
    }

    /// Entry indices whose cells intersect the viewport.
    pub fn visible_range(&self, count: usize, scroll: f32, viewport_h: f32) -> std::ops::Range<usize> {
        if count == 0 {
            return 0..0;
        }
        let pitch = self.cell_h + self.gap;
        let first_row = (((scroll - self.gap) / pitch).floor().max(0.0)) as usize;
        let last_row = ((scroll + viewport_h - self.top) / pitch).ceil().max(0.0) as usize;
        let start = (first_row * self.cols).min(count);
        let end = ((last_row + 1) * self.cols).min(count);
        start..end.max(start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_dir: bool) -> Entry {
        Entry { name: name.to_string(), is_dir, size: 0, modified: -1 }
    }

    #[test]
    fn only_folders_and_images_are_visible() {
        assert!(visible(KIND_DIR, "DCIM"));
        assert!(visible(KIND_FILE, "photo.JPG"));
        assert!(visible(KIND_FILE, "shot.PnG"));
        assert!(visible(KIND_FILE, "scan.jpeg"));
        assert!(!visible(KIND_FILE, "notes.txt"));
        assert!(!visible(KIND_FILE, "archive.jpg.zip"));
        assert!(!visible(KIND_FILE, "noextension"));
        assert!(!visible(3, "link.jpg"), "symlinks and special files are left out");
        assert!(!visible(KIND_DIR, ".."));
    }

    #[test]
    fn folders_sort_before_images_alphabetically() {
        let mut entries = vec![
            entry("b.jpg", false),
            entry("Zoo", true),
            entry("a.png", false),
            entry("apple", true),
        ];
        sort_entries(&mut entries);
        let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["apple", "Zoo", "a.png", "b.jpg"]);
    }

    #[test]
    fn paths_join_and_climb() {
        assert_eq!(join("/sdcard", "DCIM"), "/sdcard/DCIM");
        assert_eq!(join("/", "sdcard"), "/sdcard");
        assert_eq!(parent("/sdcard/DCIM/Camera").as_deref(), Some("/sdcard/DCIM"));
        assert_eq!(parent("/sdcard").as_deref(), Some("/"));
        assert_eq!(parent("/"), None);
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_size(250 * 1024), "250 KB");
    }

    #[test]
    fn truncation_keeps_what_fits() {
        let width = |s: &str| s.chars().count() as f32 * 10.0;
        assert_eq!(truncate("short.jpg", 200.0, width), "short.jpg");
        assert_eq!(truncate("a-very-long-name.jpg", 60.0, width), "a-ver…");
    }

    #[test]
    fn grid_hits_cells_not_gaps() {
        let grid = Grid::new(1008.0, 150.0);
        assert_eq!(grid.cols, 3);
        let (x, y, w, h) = grid.cell(4, 0.0);
        assert_eq!(grid.hit(9, 0.0, x + w / 2.0, y + h / 2.0), Some(4));
        assert_eq!(grid.hit(9, 0.0, grid.pad + w + grid.gap / 2.0, y + 5.0), None, "the gap");
        assert_eq!(grid.hit(9, 0.0, x + 5.0, 10.0), None, "the header");
        assert_eq!(grid.hit(4, 0.0, x + w / 2.0, y + h / 2.0), None, "past the end");
        // Scrolled by one row, the same screen point is the next row down.
        let pitch = grid.cell_h + grid.gap;
        assert_eq!(grid.hit(12, pitch, x + w / 2.0, y + h / 2.0), Some(7));
    }

    #[test]
    fn visible_range_covers_the_viewport() {
        let grid = Grid::new(1008.0, 150.0);
        let range = grid.visible_range(60, 0.0, 1968.0);
        assert_eq!(range.start, 0);
        assert!(range.end >= 12 && range.end <= 21, "about five rows: {range:?}");
        let later = grid.visible_range(60, grid.cell_h * 4.0, 1968.0);
        assert!(later.start > 0 && later.end <= 60);
        assert_eq!(grid.visible_range(0, 0.0, 1968.0), 0..0);
    }
}
