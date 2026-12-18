//! A safe wrapper over the host callbacks, valid for one render.
//!
//! The `data` pointer belongs to the host and is only handed to the
//! plug-in for the duration of `render`, so a `Host` is built there and
//! never stored. File and directory calls go through the host, which
//! resolves paths against the plug-in's capability root: with the
//! `storage` permission that root is `/`, so absolute paths work.

use crate::abi::{self, DirEntry, HostApi};
use std::os::raw::c_void;

/// Bytes asked for in one `file_read`. The answer crosses the host's
/// channel as JSON, so very large reads are expensive there; 128 KiB
/// keeps each answer modest without drowning in round trips.
const READ_CHUNK: usize = 128 * 1024;
/// How much of a JPEG is read before deciding its EXIF thumbnail will do.
pub const JPEG_PREFIX: usize = 256 * 1024;
/// Refuse to read a single image file larger than this into memory.
pub const MAX_FILE_BYTES: u64 = 96 * 1024 * 1024;
/// Directory entries read in one scan, so a huge folder cannot keep a
/// frame busy forever.
pub const MAX_ENTRIES: usize = 5000;

pub struct Host<'a> {
    api: &'a HostApi,
    data: *mut c_void,
}

/// One raw directory item, before filtering.
pub struct RawEntry {
    pub kind: u8,
    pub name: Vec<u8>,
    pub size: u64,
    pub modified: i64,
}

impl<'a> Host<'a> {
    /// # Safety
    /// `api` must be the table the host passed to `create`, and `data`
    /// the pointer it passed to the current `render`.
    pub unsafe fn new(api: *const HostApi, data: *mut c_void) -> Option<Host<'a>> {
        if api.is_null() {
            return None;
        }
        let api = unsafe { &*api };
        if api.version != abi::ABI_VERSION {
            return None;
        }
        Some(Host { api, data })
    }

    pub fn fill_rect(&self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        if w > 0.0 && h > 0.0 {
            unsafe { (self.api.fill_rect)(self.data, x, y, w, h, color) };
        }
    }

    pub fn fill_round_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
        if w > 0.0 && h > 0.0 {
            unsafe { (self.api.fill_round_rect)(self.data, x, y, w, h, r, color) };
        }
    }

    pub fn text(&self, x: f32, baseline: f32, px: f32, color: u32, text: &str) {
        unsafe { (self.api.text)(self.data, x, baseline, px, color, text.as_ptr(), text.len()) };
    }

    pub fn text_width(&self, px: f32, text: &str) -> f32 {
        unsafe { (self.api.text_width)(self.data, px, text.as_ptr(), text.len()) }
    }

    /// Draw a decoded bitmap scaled to `w` × `h` at `(x, y)`. The arguments
    /// mirror `HostApi::bitmap_draw`, hence more than clippy's seven.
    #[allow(clippy::too_many_arguments)]
    pub fn bitmap(&self, x: f32, y: f32, w: u32, h: u32, src_w: u32, src_h: u32, rgba: &[u8]) -> bool {
        if w == 0 || h == 0 || rgba.len() != src_w as usize * src_h as usize * 4 {
            return false;
        }
        let code = unsafe {
            (self.api.bitmap_draw)(self.data, x, y, w, h, src_w, src_h, rgba.as_ptr(), rgba.len())
        };
        code == abi::IMAGE_OK
    }

    /// List one folder. `Err` carries the host's negative `FILE_*` code.
    /// The second value says the folder held more than [`MAX_ENTRIES`]
    /// items and the list was cut short.
    pub fn list_dir(&self, path: &str) -> Result<(Vec<RawEntry>, bool), i64> {
        let handle = unsafe { (self.api.dir_open)(self.data, path.as_ptr(), path.len()) };
        if handle < 0 {
            return Err(handle);
        }
        let mut entries = Vec::new();
        let mut truncated = false;
        let mut name = vec![0u8; 4096];
        loop {
            if entries.len() >= MAX_ENTRIES {
                truncated = true;
                break;
            }
            let mut entry = DirEntry::default();
            let status = unsafe {
                (self.api.dir_next)(self.data, handle, &mut entry, name.as_mut_ptr(), name.len())
            };
            match status {
                1 => {
                    let len = (entry.name_len as usize).min(name.len());
                    entries.push(RawEntry {
                        kind: entry.kind,
                        name: name[..len].to_vec(),
                        size: entry.size,
                        modified: entry.modified,
                    });
                }
                0 => break,
                code => {
                    // A name too long for the buffer is skipped, not
                    // fatal: the host has already moved past it.
                    if code == abi::FILE_NAME_TOO_LONG {
                        continue;
                    }
                    unsafe { (self.api.dir_close)(self.data, handle) };
                    return Err(code);
                }
            }
        }
        unsafe { (self.api.dir_close)(self.data, handle) };
        Ok((entries, truncated))
    }

    /// Read a whole file, refusing anything over [`MAX_FILE_BYTES`].
    pub fn read_file(&self, path: &str) -> Result<Vec<u8>, i64> {
        let mut reader = self.open(path)?;
        reader.read_to_end()
    }

    /// Read an image file for a thumbnail: a JPEG whose EXIF thumbnail is
    /// already in the first [`JPEG_PREFIX`] bytes is read no further.
    /// Returns the bytes and whether they are only that prefix (in which
    /// case only the embedded thumbnail should be decoded from them).
    pub fn read_for_thumbnail(&self, path: &str) -> Result<(Vec<u8>, bool), i64> {
        let mut reader = self.open(path)?;
        let mut bytes = reader.read_up_to(JPEG_PREFIX)?;
        if crate::image::is_jpeg(&bytes) && crate::image::exif_thumbnail(&bytes).is_some() {
            return Ok((bytes, true));
        }
        reader.read_rest(&mut bytes)?;
        Ok((bytes, false))
    }

    fn open(&self, path: &str) -> Result<Reader<'_>, i64> {
        let handle = unsafe {
            (self.api.file_open)(self.data, path.as_ptr(), path.len(), abi::FILE_READ)
        };
        if handle < 0 {
            Err(handle)
        } else {
            Ok(Reader { host: self, handle, read: 0 })
        }
    }
}

struct Reader<'h> {
    host: &'h Host<'h>,
    handle: abi::FileHandle,
    read: u64,
}

impl Reader<'_> {
    fn read_chunk(&mut self, into: &mut Vec<u8>, cap: usize) -> Result<usize, i64> {
        let mut buf = vec![0u8; cap];
        let n = unsafe { (self.host.api.file_read)(self.host.data, self.handle, buf.as_mut_ptr(), cap) };
        if n < 0 {
            return Err(n);
        }
        let n = (n as usize).min(cap);
        into.extend_from_slice(&buf[..n]);
        self.read += n as u64;
        if self.read > MAX_FILE_BYTES {
            return Err(abi::FILE_IO);
        }
        Ok(n)
    }

    fn read_up_to(&mut self, limit: usize) -> Result<Vec<u8>, i64> {
        let mut bytes = Vec::new();
        while bytes.len() < limit {
            let cap = READ_CHUNK.min(limit - bytes.len());
            if self.read_chunk(&mut bytes, cap)? == 0 {
                break;
            }
        }
        Ok(bytes)
    }

    fn read_rest(&mut self, bytes: &mut Vec<u8>) -> Result<(), i64> {
        while self.read_chunk(bytes, READ_CHUNK)? > 0 {}
        Ok(())
    }

    fn read_to_end(&mut self) -> Result<Vec<u8>, i64> {
        let mut bytes = Vec::new();
        self.read_rest(&mut bytes)?;
        Ok(bytes)
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        unsafe { (self.host.api.file_close)(self.host.data, self.handle) };
    }
}

/// Words for a host file error, for the page to show.
pub fn describe_error(code: i64) -> &'static str {
    match code {
        abi::FILE_DENIED => "沒有權限讀取這個位置",
        abi::FILE_IO => "讀取失敗，位置可能不存在或儲存空間尚未解密",
        abi::FILE_BAD_HANDLE => "讀取失敗（控制代碼無效）",
        abi::FILE_NAME_TOO_LONG => "名稱太長",
        abi::FILE_BAD_ARG => "路徑無效",
        _ => "讀取失敗",
    }
}
