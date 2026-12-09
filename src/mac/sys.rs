//! Small system calls the rest of the app needs, on macOS.

use std::path::{Path, PathBuf};

use crate::i18n::Language;

/// macOS processes inherit their parent terminal's stdout/stderr; nothing to do.
pub fn attach_console() {}

/// The main window's native AppKit `NSView*` handle, for window/Dock/capture-exclusion calls.
pub fn window_handle(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::AppKit(h) => Some(h.ns_view.as_ptr() as isize),
        _ => None,
    }
}

pub fn exclude_from_capture(_window: isize, _exclude: bool) {}

pub fn set_taskbar_button(_window: isize, _visible: bool) {}

pub fn activate_window(_window: isize) {}

/// CPU time used by this process so far, in 100 ns units.
pub fn process_cpu_time() -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: `usage` is a valid, zero-initialized `libc::rusage` buffer of the exact required size.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: `getrusage` returned 0 and initialized all fields of `usage`.
    let usage = unsafe { usage.assume_init() };
    let micros = |t: libc::timeval| t.tv_sec as u64 * 1_000_000 + t.tv_usec as u64;
    Some((micros(usage.ru_utime) + micros(usage.ru_stime)) * 10)
}

/// The local date and time: year, month, day, hour, minute, second.
pub fn local_time() -> [u32; 6] {
    // SAFETY: passing null to `libc::time` returns the current epoch seconds without dereferencing.
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: `now` is a valid `time_t` value and `tm` points to writable `libc::tm` storage.
    let ok = unsafe { !libc::localtime_r(&now, tm.as_mut_ptr()).is_null() };
    if !ok {
        return [1970, 1, 1, 0, 0, 0];
    }
    // SAFETY: `localtime_r` succeeded and initialized `tm`.
    let tm = unsafe { tm.assume_init() };
    [
        (tm.tm_year + 1900) as u32,
        (tm.tm_mon + 1) as u32,
        tm.tm_mday as u32,
        tm.tm_hour as u32,
        tm.tm_min as u32,
        tm.tm_sec.clamp(0, 59) as u32,
    ]
}

pub fn system_language() -> Language {
    Language::English
}

pub fn cjk_font(_language: Language) -> Option<(Vec<u8>, u32)> {
    None
}

pub fn open_folder(_dir: &Path) {}

pub fn show_in_folder(_file: &Path) {}

pub fn display_path(path: &Path) -> PathBuf {
    path.to_owned()
}

pub fn volatile(_path: &Path) -> bool {
    false
}

pub fn flash(_text: &str, _on: bool) {}

pub fn notify(_text: &str) {}

pub fn http_get(_url: &str) -> Result<String, String> {
    Err("HTTP update check is not available on macOS".to_owned())
}

pub fn single_instance(_settings: Option<&Path>) -> bool {
    true
}

pub fn on_show_request(_show: impl Fn() + Send + 'static) {}

pub fn stop_show_requests() {}
