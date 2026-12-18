//! Decoding PNG and JPEG bytes into RGBA bitmaps the host can draw.
//!
//! The host's `bitmap_draw` only blits decoded RGBA8, so decoding is the
//! plug-in's job. Everything here works on bytes already read through the
//! host's file callbacks and knows nothing about drawing or files, so it
//! can be unit-tested on the host.

// The JPEG/EXIF parsing reads a chain of nested optional segments; keeping
// each check separate makes the byte offsets easy to audit.
#![allow(clippy::collapsible_if, clippy::type_complexity)]

/// A decoded image, ready for `HostApi::bitmap_draw`.
#[derive(Clone, Debug)]
pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    /// RGBA8, row-major, `w * h * 4` bytes, already composited over the
    /// browser's background so transparent pixels do not punch holes in
    /// the page.
    pub rgba: Vec<u8>,
}

impl Bitmap {
    pub fn byte_len(&self) -> usize {
        self.rgba.len()
    }
}

/// A decoded image plus the size of the picture it came from.
#[derive(Clone, Debug)]
pub struct Decoded {
    pub bitmap: Bitmap,
    pub orig_w: u32,
    pub orig_h: u32,
}

/// How a decoded image is fitted into the box it will be drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Whole picture inside the box, aspect kept (the full-screen viewer).
    Inside,
    /// Box filled, centre cropped (grid thumbnails).
    Cover,
}

/// Refuse pictures whose decoded form would be unreasonable in a recovery
/// plug-in process, whatever their file size claims.
const MAX_PIXELS: u64 = 60_000_000;
const MAX_DIMENSION: u32 = 16_384;
/// What transparent pixels are composited over: the browser background.
const BACKGROUND: [u8; 3] = [0x12, 0x18, 0x20];

pub fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

pub fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8])
}

/// Decode `bytes` (PNG or JPEG, by content rather than by name) down to at
/// most `max_w` × `max_h`. A JPEG's embedded EXIF thumbnail is used when
/// it is big enough for the box, which keeps a grid of camera photos from
/// decoding every full-size picture; the EXIF orientation is applied
/// either way. `None` for anything undecodable or absurdly large.
pub fn decode(bytes: &[u8], max_w: u32, max_h: u32, fit: Fit) -> Option<Decoded> {
    if max_w == 0 || max_h == 0 {
        return None;
    }
    if is_png(bytes) {
        let (w, h, rgba) = decode_png(bytes)?;
        return Some(finish(w, h, &rgba, max_w, max_h, fit, 1));
    }
    if is_jpeg(bytes) {
        let exif = exif_info(bytes);
        let orientation = exif.as_ref().map(|e| e.orientation).unwrap_or(1);
        // The thumbnail is only a shortcut for small boxes; the viewer
        // always decodes the real picture.
        if max_w <= 512 && max_h <= 512 {
            if let Some(thumb) = exif.and_then(|e| e.thumbnail) {
                if let Some((tw, th, rgba)) = decode_jpeg(thumb) {
                    if tw >= max_w / 2 && th >= max_h / 2 {
                        let (orig_w, orig_h) = jpeg_dimensions(bytes).unwrap_or((tw, th));
                        let mut done = finish(tw, th, &rgba, max_w, max_h, fit, orientation);
                        done.orig_w = orig_w;
                        done.orig_h = orig_h;
                        if orientation >= 5 {
                            std::mem::swap(&mut done.orig_w, &mut done.orig_h);
                        }
                        return Some(done);
                    }
                }
            }
        }
        let (w, h, rgba) = decode_jpeg(bytes)?;
        return Some(finish(w, h, &rgba, max_w, max_h, fit, orientation));
    }
    None
}

/// Whether a prefix of a JPEG already holds a usable EXIF thumbnail, so
/// the caller can stop reading the file there. The returned slice borrows
/// from `bytes`.
pub fn exif_thumbnail(bytes: &[u8]) -> Option<&[u8]> {
    exif_info(bytes).and_then(|e| e.thumbnail)
}

fn finish(w: u32, h: u32, rgba: &[u8], max_w: u32, max_h: u32, fit: Fit, orientation: u16) -> Decoded {
    // Orientations 5–8 transpose the picture, so the box transposes too.
    let (box_w, box_h) = if orientation >= 5 { (max_h, max_w) } else { (max_w, max_h) };
    let bitmap = resize(w, h, rgba, box_w, box_h, fit);
    let bitmap = orient(bitmap, orientation);
    let (orig_w, orig_h) = if orientation >= 5 { (h, w) } else { (w, h) };
    Decoded { bitmap, orig_w, orig_h }
}

fn check_dimensions(w: u32, h: u32) -> Option<()> {
    (w > 0 && h > 0 && w <= MAX_DIMENSION && h <= MAX_DIMENSION && u64::from(w) * u64::from(h) <= MAX_PIXELS)
        .then_some(())
}

fn decode_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let (w, h, color) = (reader.info().width, reader.info().height, reader.info().color_type);
    check_dimensions(w, h)?;
    let channels = match color {
        png::ColorType::Grayscale => 1usize,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return None,
    };
    let mut raw = vec![0u8; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut raw).ok()?;
    let pixels = raw.get(..frame.buffer_size())?;
    if pixels.len() < w as usize * h as usize * channels {
        return None;
    }
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for px in pixels.chunks_exact(channels).take(w as usize * h as usize) {
        match channels {
            1 => rgba.extend_from_slice(&[px[0], px[0], px[0], 255]),
            2 => rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]),
            3 => rgba.extend_from_slice(&[px[0], px[1], px[2], 255]),
            _ => rgba.extend_from_slice(&[px[0], px[1], px[2], px[3]]),
        }
    }
    Some((w, h, rgba))
}

fn decode_jpeg(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let options = DecoderOptions::new_fast()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(MAX_DIMENSION as usize)
        .set_max_height(MAX_DIMENSION as usize);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(bytes, options);
    decoder.decode_headers().ok()?;
    let info = decoder.info()?;
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    check_dimensions(w, h)?;
    let rgba = decoder.decode().ok()?;
    if rgba.len() < w as usize * h as usize * 4 {
        return None;
    }
    Some((w, h, rgba))
}

/// The picture size from a JPEG's SOF marker, without decoding it. Used to
/// label a thumbnail that came from EXIF with the real dimensions.
fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2usize;
    while at + 4 <= bytes.len() {
        if bytes[at] != 0xFF {
            return None;
        }
        let marker = bytes[at + 1];
        // Standalone markers carry no length.
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            at += 2;
            continue;
        }
        let len = usize::from(u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]));
        if len < 2 || at + 2 + len > bytes.len() {
            return None;
        }
        // SOF0–SOF15 except DHT, JPG and DAC hold height then width.
        if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            if len < 7 {
                return None;
            }
            let h = u32::from(u16::from_be_bytes([bytes[at + 5], bytes[at + 6]]));
            let w = u32::from(u16::from_be_bytes([bytes[at + 7], bytes[at + 8]]));
            return (w > 0 && h > 0).then_some((w, h));
        }
        if marker == 0xDA {
            return None; // Start of scan: no SOF before the data.
        }
        at += 2 + len;
    }
    None
}

struct Exif<'a> {
    orientation: u16,
    thumbnail: Option<&'a [u8]>,
}

/// Orientation and the embedded thumbnail from a JPEG's EXIF APP1 segment.
/// Only the first APP1 segment is read, and every offset is checked
/// against the bytes actually present, so a prefix of the file is safe to
/// pass: a thumbnail that runs past the prefix is simply not reported.
fn exif_info(bytes: &[u8]) -> Option<Exif<'_>> {
    if !is_jpeg(bytes) {
        return None;
    }
    let mut at = 2usize;
    while at + 4 <= bytes.len() {
        if bytes[at] != 0xFF {
            return None;
        }
        let marker = bytes[at + 1];
        if marker == 0xDA {
            return None;
        }
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            at += 2;
            continue;
        }
        let len = usize::from(u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]));
        if len < 2 {
            return None;
        }
        let end = (at + 2 + len).min(bytes.len());
        if marker == 0xE1 && bytes[at + 4..end].starts_with(b"Exif\0\0") {
            return parse_exif(&bytes[at + 10..end]);
        }
        if at + 2 + len > bytes.len() {
            return None;
        }
        at += 2 + len;
    }
    None
}

fn parse_exif<'a>(tiff: &'a [u8]) -> Option<Exif<'a>> {
    let little = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b = tiff.get(at..at + 2)?;
        Some(if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b = tiff.get(at..at + 4)?;
        Some(if little {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    if u16_at(2)? != 42 {
        return None;
    }
    // One IFD: its entries, and where the next one is.
    let ifd = |at: usize| -> Option<(Vec<(u16, u16, u32, usize)>, usize)> {
        let count = usize::from(u16_at(at)?);
        let mut entries = Vec::new();
        for i in 0..count {
            let e = at + 2 + i * 12;
            entries.push((u16_at(e)?, u16_at(e + 2)?, u32_at(e + 4)?, e + 8));
        }
        let next = u32_at(at + 2 + count * 12)? as usize;
        Some((entries, next))
    };

    let (ifd0, next) = ifd(u32_at(4)? as usize)?;
    let mut orientation = 1u16;
    for (tag, kind, count, value_at) in &ifd0 {
        if *tag == 0x0112 && *kind == 3 && *count >= 1 {
            orientation = u16_at(*value_at)?.clamp(1, 8);
        }
    }

    let mut thumbnail = None;
    if next != 0 {
        if let Some((ifd1, _)) = ifd(next) {
            let (mut offset, mut length) = (None, None);
            for (tag, kind, count, value_at) in &ifd1 {
                if *kind == 4 && *count == 1 {
                    match tag {
                        0x0201 => offset = u32_at(*value_at).map(|v| v as usize),
                        0x0202 => length = u32_at(*value_at).map(|v| v as usize),
                        _ => {}
                    }
                }
            }
            if let (Some(offset), Some(length)) = (offset, length) {
                if let Some(slice) = tiff.get(offset..offset.saturating_add(length)) {
                    if is_jpeg(slice) {
                        thumbnail = Some(slice);
                    }
                }
            }
        }
    }
    Some(Exif { orientation, thumbnail })
}

/// Downscale (never upscale) into the box, box-averaging each destination
/// pixel over its source rectangle with a bounded number of samples, and
/// compositing alpha over the background on the way.
fn resize(w: u32, h: u32, rgba: &[u8], max_w: u32, max_h: u32, fit: Fit) -> Bitmap {
    let (src_x, src_y, src_w, src_h, dst_w, dst_h) = match fit {
        Fit::Inside => {
            let scale = (max_w as f32 / w as f32).min(max_h as f32 / h as f32).min(1.0);
            let dst_w = ((w as f32 * scale).round() as u32).clamp(1, max_w);
            let dst_h = ((h as f32 * scale).round() as u32).clamp(1, max_h);
            (0, 0, w, h, dst_w, dst_h)
        }
        Fit::Cover => {
            // Centre-crop to the box's aspect, then shrink to the box.
            let box_aspect = max_w as f32 / max_h as f32;
            let (crop_w, crop_h) = if w as f32 / h as f32 > box_aspect {
                (((h as f32 * box_aspect).round() as u32).clamp(1, w), h)
            } else {
                (w, ((w as f32 / box_aspect).round() as u32).clamp(1, h))
            };
            let scale = (max_w as f32 / crop_w as f32).min(1.0);
            let dst_w = ((crop_w as f32 * scale).round() as u32).clamp(1, max_w);
            let dst_h = ((crop_h as f32 * scale).round() as u32).clamp(1, max_h);
            ((w - crop_w) / 2, (h - crop_h) / 2, crop_w, crop_h, dst_w, dst_h)
        }
    };

    let mut out = vec![0u8; dst_w as usize * dst_h as usize * 4];
    for dy in 0..dst_h {
        let y0 = src_y + dy * src_h / dst_h;
        let y1 = (src_y + (dy + 1) * src_h / dst_h).max(y0 + 1).min(src_y + src_h);
        for dx in 0..dst_w {
            let x0 = src_x + dx * src_w / dst_w;
            let x1 = (src_x + (dx + 1) * src_w / dst_w).max(x0 + 1).min(src_x + src_w);
            // At most 4×4 samples per destination pixel, spread over its
            // source rectangle: enough to avoid aliasing shimmer without
            // reading every source pixel of a 12-megapixel photo.
            let step_x = ((x1 - x0) / 4).max(1);
            let step_y = ((y1 - y0) / 4).max(1);
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            let mut y = y0;
            while y < y1 {
                let mut x = x0;
                while x < x1 {
                    let at = (y as usize * w as usize + x as usize) * 4;
                    let a = u32::from(rgba[at + 3]);
                    r += (u32::from(rgba[at]) * a + u32::from(BACKGROUND[0]) * (255 - a)) / 255;
                    g += (u32::from(rgba[at + 1]) * a + u32::from(BACKGROUND[1]) * (255 - a)) / 255;
                    b += (u32::from(rgba[at + 2]) * a + u32::from(BACKGROUND[2]) * (255 - a)) / 255;
                    n += 1;
                    x += step_x;
                }
                y += step_y;
            }
            let at = (dy as usize * dst_w as usize + dx as usize) * 4;
            out[at] = (r / n) as u8;
            out[at + 1] = (g / n) as u8;
            out[at + 2] = (b / n) as u8;
            out[at + 3] = 255;
        }
    }
    Bitmap { w: dst_w, h: dst_h, rgba: out }
}

/// Apply an EXIF orientation (1–8) to a decoded bitmap.
fn orient(bitmap: Bitmap, orientation: u16) -> Bitmap {
    if orientation <= 1 {
        return bitmap;
    }
    let (w, h) = (bitmap.w as usize, bitmap.h as usize);
    let (dst_w, dst_h) = if orientation >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; bitmap.rgba.len()];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (h - 1 - y, x),
                7 => (h - 1 - y, w - 1 - x),
                _ => (y, w - 1 - x), // 8
            };
            let from = (y * w + x) * 4;
            let to = (dy * dst_w + dx) * 4;
            out[to..to + 4].copy_from_slice(&bitmap.rgba[from..from + 4]);
        }
    }
    Bitmap { w: dst_w as u32, h: dst_h as u32, rgba: out }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = include_bytes!("../tests/fixtures/tiny.png");
    const JPG: &[u8] = include_bytes!("../tests/fixtures/tiny.jpg");
    const EXIF: &[u8] = include_bytes!("../tests/fixtures/exif.jpg");

    #[test]
    fn png_and_jpeg_decode_to_the_box() {
        let png = decode(PNG, 32, 32, Fit::Inside).unwrap();
        assert_eq!((png.orig_w, png.orig_h), (64, 48));
        assert_eq!((png.bitmap.w, png.bitmap.h), (32, 24));
        assert_eq!(png.bitmap.rgba.len(), 32 * 24 * 4);

        let jpg = decode(JPG, 40, 40, Fit::Inside).unwrap();
        assert_eq!((jpg.orig_w, jpg.orig_h), (80, 60));
        assert_eq!((jpg.bitmap.w, jpg.bitmap.h), (40, 30));
    }

    #[test]
    fn cover_fills_the_box_and_inside_never_upscales() {
        let cover = decode(PNG, 32, 32, Fit::Cover).unwrap();
        assert_eq!((cover.bitmap.w, cover.bitmap.h), (32, 32));
        let small = decode(PNG, 512, 512, Fit::Inside).unwrap();
        assert_eq!((small.bitmap.w, small.bitmap.h), (64, 48));
    }

    #[test]
    fn exif_thumbnail_and_orientation_are_used_for_small_boxes() {
        // The fixture's picture is 80×60 with orientation 6 and a 20×15
        // embedded thumbnail, so a small box is served by the thumbnail,
        // transposed, and labelled with the real (transposed) size.
        let thumb = decode(EXIF, 16, 16, Fit::Cover).unwrap();
        assert_eq!((thumb.orig_w, thumb.orig_h), (60, 80));
        assert_eq!((thumb.bitmap.w, thumb.bitmap.h), (15, 15), "cover-cropped, never upscaled");
        // The thumbnail is solid blue; the picture itself is not.
        let px = &thumb.bitmap.rgba[..4];
        assert!(px[2] > 150 && px[0] < 100, "thumbnail pixel {px:?}");

        // A big box decodes the real picture, still transposed.
        let full = decode(EXIF, 1024, 1024, Fit::Inside).unwrap();
        assert_eq!((full.orig_w, full.orig_h), (60, 80));
        assert_eq!((full.bitmap.w, full.bitmap.h), (60, 80));
    }

    #[test]
    fn exif_thumbnail_is_found_in_a_prefix() {
        assert!(exif_thumbnail(EXIF).is_some());
        assert!(exif_thumbnail(&EXIF[..40]).is_none(), "a cut-off prefix reports no thumbnail");
        assert!(exif_thumbnail(JPG).is_none());
        assert!(exif_thumbnail(PNG).is_none());
    }

    #[test]
    fn garbage_is_refused() {
        assert!(decode(b"not an image", 32, 32, Fit::Inside).is_none());
        assert!(decode(&PNG[..20], 32, 32, Fit::Inside).is_none());
        assert!(decode(PNG, 0, 32, Fit::Inside).is_none());
    }

    #[test]
    fn orientations_move_pixels_where_they_should() {
        // 2×1: red, green. Orientation 6 (rotate 90° CW) makes it 1×2
        // with red on top; orientation 3 reverses it.
        let bitmap = Bitmap { w: 2, h: 1, rgba: vec![255, 0, 0, 255, 0, 255, 0, 255] };
        let rotated = orient(bitmap.clone(), 6);
        assert_eq!((rotated.w, rotated.h), (1, 2));
        assert_eq!(&rotated.rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(&rotated.rgba[4..], &[0, 255, 0, 255]);
        let flipped = orient(bitmap, 3);
        assert_eq!(&flipped.rgba[..4], &[0, 255, 0, 255]);
    }
}
