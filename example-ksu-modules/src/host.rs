//! A safe wrapper over the host callbacks, valid for one render.
//!
//! The `data` pointer belongs to the host and is only handed to the
//! plug-in for the duration of `render`, so a `Host` is built there and
//! never stored. File and directory calls go through the host, which
//! resolves paths against the plug-in's capability root: with the
//! `storage` permission that root is `/`, so `/data/adb/modules` works.

use crate::abi::{self, DirEntry, FileStat, HostApi};
use std::os::raw::c_void;

/// `module.prop` files are tiny; refuse anything absurd.
const MAX_PROP_BYTES: usize = 64 * 1024;
/// Directory entries read in one scan.
const MAX_ENTRIES: usize = 512;

pub struct Host<'a> {
    api: &'a HostApi,
    data: *mut c_void,
}

pub struct RawEntry {
    pub kind: u8,
    pub name: Vec<u8>,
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

    /// List one folder. `Err` carries the host's negative `FILE_*` code.
    pub fn list_dir(&self, path: &str) -> Result<Vec<RawEntry>, i64> {
        let handle = unsafe { (self.api.dir_open)(self.data, path.as_ptr(), path.len()) };
        if handle < 0 {
            return Err(handle);
        }
        let mut entries = Vec::new();
        let mut name = vec![0u8; 1024];
        loop {
            if entries.len() >= MAX_ENTRIES {
                break;
            }
            let mut entry = DirEntry::default();
            let status = unsafe {
                (self.api.dir_next)(self.data, handle, &mut entry, name.as_mut_ptr(), name.len())
            };
            match status {
                1 => {
                    let len = (entry.name_len as usize).min(name.len());
                    entries.push(RawEntry { kind: entry.kind, name: name[..len].to_vec() });
                }
                0 => break,
                abi::FILE_NAME_TOO_LONG => continue,
                code => {
                    unsafe { (self.api.dir_close)(self.data, handle) };
                    return Err(code);
                }
            }
        }
        unsafe { (self.api.dir_close)(self.data, handle) };
        Ok(entries)
    }

    /// Read a small file whole (a `module.prop`).
    pub fn read_small(&self, path: &str) -> Result<Vec<u8>, i64> {
        let handle = unsafe {
            (self.api.file_open)(self.data, path.as_ptr(), path.len(), abi::FILE_READ)
        };
        if handle < 0 {
            return Err(handle);
        }
        let mut bytes = Vec::new();
        let mut buf = vec![0u8; 8192];
        let result = loop {
            let n = unsafe {
                (self.api.file_read)(self.data, handle, buf.as_mut_ptr(), buf.len())
            };
            if n < 0 {
                break Err(n);
            }
            if n == 0 {
                break Ok(bytes);
            }
            bytes.extend_from_slice(&buf[..(n as usize).min(buf.len())]);
            if bytes.len() > MAX_PROP_BYTES {
                break Err(abi::FILE_IO);
            }
        };
        unsafe { (self.api.file_close)(self.data, handle) };
        result
    }

    /// Whether `path` exists (a marker file check).
    pub fn exists(&self, path: &str) -> bool {
        let mut info = FileStat::default();
        let code = unsafe { (self.api.stat)(self.data, path.as_ptr(), path.len(), &mut info) };
        code == 0
    }

    /// Create an empty file at `path`, truncating any existing one.
    pub fn create_empty(&self, path: &str) -> Result<(), i64> {
        let flags = abi::FILE_WRITE | abi::FILE_CREATE | abi::FILE_TRUNCATE;
        let handle = unsafe { (self.api.file_open)(self.data, path.as_ptr(), path.len(), flags) };
        if handle < 0 {
            return Err(handle);
        }
        let code = unsafe { (self.api.file_close)(self.data, handle) };
        if code == 0 { Ok(()) } else { Err(code as i64) }
    }

    /// Delete the file at `path`.
    pub fn remove_file(&self, path: &str) -> Result<(), i64> {
        let code = unsafe { (self.api.file_remove)(self.data, path.as_ptr(), path.len()) };
        if code == 0 { Ok(()) } else { Err(code as i64) }
    }
}

/// Words for a host file error, for the page to show.
pub fn describe_error(code: i64) -> &'static str {
    match code {
        abi::FILE_DENIED => "沒有權限存取這個位置",
        abi::FILE_IO => "存取失敗，位置可能不存在或 /data 尚未解密",
        abi::FILE_BAD_HANDLE => "存取失敗（控制代碼無效）",
        abi::FILE_NAME_TOO_LONG => "名稱太長",
        abi::FILE_BAD_ARG => "路徑無效",
        _ => "存取失敗",
    }
}
