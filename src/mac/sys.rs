//! Small system calls the rest of the app needs, on macOS.

use std::ffi::{CStr, CString, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::i18n::Language;
use crate::mac::ffi;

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

static HIDE_FROM_CAPTURE: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_excluded_from_capture() -> bool {
    HIDE_FROM_CAPTURE.load(Ordering::Acquire)
}

/// Keeps the window out of screen captures (`NSWindow.sharingType` + SCK process exclusion).
pub fn exclude_from_capture(window: isize, exclude: bool) {
    HIDE_FROM_CAPTURE.store(exclude, Ordering::Release);
    // SAFETY: `window` is the `NSView*` / `NSWindow*` from `window_handle`, resolved on the main queue.
    unsafe { ffi::obs_mac_window_exclude_from_capture(window as *mut c_void, exclude) };
}

/// Shows or hides the app's Dock icon via `NSApplication.setActivationPolicy`.
pub fn set_taskbar_button(window: isize, visible: bool) {
    // SAFETY: `obs_mac_set_dock_visible` dispatches `setActivationPolicy` on the main queue.
    unsafe { ffi::obs_mac_set_dock_visible(window as *mut c_void, visible) };
}

/// Restores (deminiaturizes) and focuses the window when brought back from the tray.
pub fn activate_window(window: isize) {
    // SAFETY: `window` is the `NSView*` / `NSWindow*` from `window_handle`, activated on the main queue.
    unsafe { ffi::obs_mac_activate_window(window as *mut c_void) };
}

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

fn language_from_preferred_list(list: &str) -> Language {
    list.split(['\n', ','])
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .find_map(Language::from_supported_locale)
        .unwrap_or(Language::English)
}

/// The macOS preferred UI language.
pub fn system_language() -> Language {
    // SAFETY: returns a newly `strdup`-allocated UTF-8 C string (or null) freed below.
    let ptr = unsafe { ffi::obs_mac_preferred_language() };
    if ptr.is_null() {
        return Language::English;
    }
    // SAFETY: `ptr` is non-null and NUL-terminated.
    let list = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    // SAFETY: `ptr` was allocated with `strdup` in Swift and is freed once here.
    unsafe { ffi::obs_mac_free_string(ptr) };
    language_from_preferred_list(&list)
}

/// A system font with the characters of Chinese or Japanese, as the file bytes and face index.
pub fn cjk_font(language: Language) -> Option<(Vec<u8>, u32)> {
    let lang_kind = match language {
        Language::Japanese => 0,
        Language::ChineseSimplified => 1,
        Language::ChineseTraditional => 2,
        _ => return None,
    };
    let mut path_ptr: *mut c_char = std::ptr::null_mut();
    let mut index: u32 = 0;
    // SAFETY: `path_ptr` and `index` are valid out-pointers; `obs_mac_cjk_font_path`
    // initializes both and allocates `*path_out` with `strdup` when returning `true`.
    let ok = unsafe { ffi::obs_mac_cjk_font_path(lang_kind, &mut path_ptr, &mut index) };
    if !ok || path_ptr.is_null() {
        if !path_ptr.is_null() {
            // SAFETY: `path_ptr` was allocated with `strdup` in Swift.
            unsafe { ffi::obs_mac_free_string(path_ptr) };
        }
        return None;
    }
    // SAFETY: `path_ptr` is a valid non-null NUL-terminated string allocated with `strdup`.
    let path = unsafe { CStr::from_ptr(path_ptr) }
        .to_string_lossy()
        .into_owned();
    // SAFETY: `path_ptr` is freed once here.
    unsafe { ffi::obs_mac_free_string(path_ptr) };
    let bytes = std::fs::read(path).ok()?;
    Some((bytes, index))
}

/// Opens `dir` in Finder.
pub fn open_folder(dir: &Path) {
    let Ok(c_path) = CString::new(dir.as_os_str().as_bytes()) else {
        return;
    };
    // SAFETY: `c_path` is a valid NUL-terminated C string read synchronously by `obs_mac_open_folder`.
    unsafe { ffi::obs_mac_open_folder(c_path.as_ptr()) };
}

/// Reveals `file` in Finder with the file selected.
pub fn show_in_folder(file: &Path) {
    let Ok(c_path) = CString::new(file.as_os_str().as_bytes()) else {
        return;
    };
    // SAFETY: `c_path` is a valid NUL-terminated C string read synchronously by `obs_mac_show_in_folder`.
    unsafe { ffi::obs_mac_show_in_folder(c_path.as_ptr()) };
}

pub fn display_path(path: &Path) -> PathBuf {
    path.to_owned()
}

pub fn volatile(_path: &Path) -> bool {
    false
}

/// Shows a capture-excluded floating HUD pill near the top of the screen for 2 seconds.
pub fn flash(text: &str, on: bool) {
    if cfg!(test) {
        return;
    }
    let Ok(c_text) = CString::new(text) else {
        return;
    };
    // SAFETY: `c_text` is a valid NUL-terminated C string copied before `obs_mac_flash` returns.
    unsafe { ffi::obs_mac_flash(c_text.as_ptr(), on) };
}

/// Posts a macOS user notification when running inside a bundled `.app` (`bundleIdentifier != nil`).
pub fn notify(text: &str) {
    if cfg!(test) {
        return;
    }
    let Ok(c_text) = CString::new(text) else {
        return;
    };
    // SAFETY: `c_text` is a valid NUL-terminated C string copied before `obs_mac_notify` returns.
    unsafe { ffi::obs_mac_notify(c_text.as_ptr()) };
}

pub fn http_get(_url: &str) -> Result<String, String> {
    Err("HTTP update check is not available on macOS".to_owned())
}

struct InstanceGuard {
    lock_fd: libc::c_int,
    listener_fd: libc::c_int,
    lock_path: PathBuf,
    sock_path: PathBuf,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.sock_path);
        // SAFETY: `listener_fd` is an open socket descriptor owned exclusively by `InstanceGuard`.
        unsafe { libc::close(self.listener_fd) };
        // Remove the lock file while still holding `flock`, then close `lock_fd`.
        let _ = std::fs::remove_file(&self.lock_path);
        // SAFETY: `lock_fd` is an open file descriptor owned exclusively by `InstanceGuard`.
        unsafe { libc::close(self.lock_fd) };
    }
}

struct ShowWaiter {
    wake_write_fd: libc::c_int,
    thread: Option<JoinHandle<()>>,
}

static INSTANCE: Mutex<Option<InstanceGuard>> = Mutex::new(None);
static SHOW_WAITER: Mutex<Option<ShowWaiter>> = Mutex::new(None);
static EXITING: AtomicBool = AtomicBool::new(false);

fn instance_ipc_dir(uid: libc::uid_t) -> PathBuf {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    let candidate = std::env::temp_dir().join(format!("obs-lite-ipc-{uid}"));
    // Reserve space for `/obs-lite-0123456789abcdef.sock` (32 bytes) inside sun_path (104 bytes).
    let dir = if candidate.as_os_str().as_bytes().len() <= 68 {
        candidate
    } else {
        PathBuf::from(format!("/tmp/obs-lite-ipc-{uid}"))
    };
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    let _ = builder.create(&dir);
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    dir
}

fn instance_paths(settings: Option<&Path>) -> (PathBuf, PathBuf) {
    let normalized = settings
        .map(|p| {
            let resolved = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            resolved.to_string_lossy().to_lowercase()
        })
        .unwrap_or_default();
    let bytes = normalized.as_bytes();
    // FNV-1a 64-bit hash: deterministic across processes and Rust versions.
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    // SAFETY: `getuid()` has no preconditions and always succeeds.
    let uid = unsafe { libc::getuid() };
    let dir = instance_ipc_dir(uid);
    let stem = dir.join(format!("obs-lite-{hash:016x}"));
    (stem.with_extension("lock"), stem.with_extension("sock"))
}

fn make_sockaddr_un(path: &Path) -> Option<(libc::sockaddr_un, libc::socklen_t)> {
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: zeroed `sockaddr_un` is valid; `bytes.len() < sun_path.len()` ensures NUL termination.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.len() >= addr.sun_path.len() {
        return None;
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (dst, &src) in addr.sun_path.iter_mut().zip(bytes.iter()) {
        *dst = src as libc::c_char;
    }
    let len = std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1;
    Some((addr, len as libc::socklen_t))
}

fn set_cloexec(fd: libc::c_int) {
    // SAFETY: `fd` is a valid open file descriptor.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags >= 0 {
            let _ = libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
        }
    }
}

fn send_show_request(sock_path: &Path) {
    let Some((addr, addr_len)) = make_sockaddr_un(sock_path) else {
        return;
    };
    for attempt in 0..25 {
        // SAFETY: creating a local AF_UNIX stream socket.
        let sock = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
        if sock < 0 {
            return;
        }
        set_cloexec(sock);
        let one: libc::c_int = 1;
        // SAFETY: `sock` is a valid socket descriptor and `one` is a valid `c_int`.
        unsafe {
            libc::setsockopt(
                sock,
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                (&raw const one).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
        // SAFETY: `sock` is open and `addr` is a valid `sockaddr_un` of length `addr_len`.
        let rc = unsafe { libc::connect(sock, (&raw const addr).cast(), addr_len) };
        if rc == 0 {
            let msg = b"SHOW\n";
            let mut written = 0;
            while written < msg.len() {
                // SAFETY: `sock` is connected and `msg[written..]` is valid readable memory.
                let n = unsafe {
                    libc::write(sock, msg[written..].as_ptr().cast(), msg.len() - written)
                };
                if n > 0 {
                    written += n as usize;
                } else if n < 0
                    && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR)
                {
                    continue;
                } else {
                    break;
                }
            }
            // SAFETY: `sock` is closed once here.
            unsafe { libc::close(sock) };
            return;
        }
        let err = std::io::Error::last_os_error().raw_os_error();
        // SAFETY: `sock` is closed once here before retrying or returning.
        unsafe { libc::close(sock) };
        if matches!(err, Some(libc::ECONNREFUSED) | Some(libc::ENOENT)) && attempt < 24 {
            std::thread::sleep(Duration::from_millis(20));
        } else {
            return;
        }
    }
}

fn set_nonblock(fd: libc::c_int) {
    // SAFETY: `fd` is a valid open file descriptor.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            let _ = libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
}

fn acquire_flock_matching_inode(lock_path: &Path) -> Result<libc::c_int, bool> {
    let Ok(c_lock) = CString::new(lock_path.as_os_str().as_bytes()) else {
        return Err(true);
    };
    for _ in 0..8 {
        // SAFETY: `c_lock` is a valid NUL-terminated path string; mode is passed as `c_uint`.
        let lock_fd = unsafe {
            libc::open(
                c_lock.as_ptr(),
                libc::O_CREAT | libc::O_RDWR | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                0o600 as libc::c_uint,
            )
        };
        if lock_fd < 0 {
            return Err(true);
        }
        // SAFETY: `lock_fd` is a valid open file descriptor.
        if unsafe { libc::flock(lock_fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let err = std::io::Error::last_os_error().raw_os_error();
            // SAFETY: `lock_fd` is closed before returning.
            unsafe { libc::close(lock_fd) };
            if matches!(err, Some(e) if e == libc::EWOULDBLOCK || e == libc::EAGAIN) {
                return Err(false);
            }
            return Err(true);
        }
        // Verify the locked descriptor still matches the directory entry to close the flock+unlink race.
        let mut fd_stat = std::mem::MaybeUninit::<libc::stat>::zeroed();
        let mut path_stat = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: both stat buffers and `c_lock`/`lock_fd` are valid.
        let same_inode = unsafe {
            libc::fstat(lock_fd, fd_stat.as_mut_ptr()) == 0
                && libc::lstat(c_lock.as_ptr(), path_stat.as_mut_ptr()) == 0
                && fd_stat.assume_init().st_ino == path_stat.assume_init().st_ino
                && fd_stat.assume_init().st_dev == path_stat.assume_init().st_dev
        };
        if same_inode {
            return Ok(lock_fd);
        }
        // SAFETY: locked descriptor was unlinked concurrently; close and retry on the current path.
        unsafe { libc::close(lock_fd) };
    }
    Err(true)
}

/// Whether this is the only Obs Lite running with the settings at `settings`.
///
/// Uses a dedicated per-user `0700` directory with `.lock` + `.sock` pair (separate from
/// `config::first_instance()`'s `instance.lock`) so the first instance can be asked to show its
/// window on a second launch.
pub fn single_instance(settings: Option<&Path>) -> bool {
    let (lock_path, sock_path) = instance_paths(settings);
    let lock_fd = match acquire_flock_matching_inode(&lock_path) {
        Ok(fd) => fd,
        Err(is_first) => {
            if !is_first {
                send_show_request(&sock_path);
            }
            return is_first;
        }
    };

    // We hold `flock`: safely unlink any stale socket file left by an earlier crash.
    let _ = std::fs::remove_file(&sock_path);
    let Some((addr, addr_len)) = make_sockaddr_un(&sock_path) else {
        let _ = std::fs::remove_file(&lock_path);
        // SAFETY: `lock_fd` is closed before returning.
        unsafe { libc::close(lock_fd) };
        return true;
    };

    // SAFETY: creating a local AF_UNIX stream listener socket.
    let listener_fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if listener_fd < 0 {
        let _ = std::fs::remove_file(&lock_path);
        // SAFETY: `lock_fd` is closed before returning.
        unsafe { libc::close(lock_fd) };
        return true;
    }
    set_cloexec(listener_fd);
    set_nonblock(listener_fd);

    // SAFETY: `listener_fd` is open and `addr` is a valid `sockaddr_un` of length `addr_len`.
    let bound = unsafe { libc::bind(listener_fd, (&raw const addr).cast(), addr_len) } == 0
        && unsafe { libc::listen(listener_fd, 16) } == 0;
    if !bound {
        let _ = std::fs::remove_file(&sock_path);
        // SAFETY: `listener_fd` and `lock_fd` are valid open descriptors.
        unsafe {
            libc::close(listener_fd);
            let _ = std::fs::remove_file(&lock_path);
            libc::close(lock_fd);
        }
        return true;
    }

    EXITING.store(false, Ordering::Release);
    *INSTANCE.lock().unwrap_or_else(|e| e.into_inner()) = Some(InstanceGuard {
        lock_fd,
        listener_fd,
        lock_path,
        sock_path,
    });
    true
}

fn stop_waiter_thread() {
    let waiter = SHOW_WAITER.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(mut waiter) = waiter {
        let byte = [1u8; 1];
        // SAFETY: `wake_write_fd` is the open write end of the self-pipe.
        unsafe { libc::write(waiter.wake_write_fd, byte.as_ptr().cast(), byte.len()) };
        if let Some(thread) = waiter.thread.take() {
            let _ = thread.join();
        }
        // SAFETY: `wake_write_fd` is closed once after the thread exits.
        unsafe { libc::close(waiter.wake_write_fd) };
    }
}

/// Calls `show` each time another start of Obs Lite asks for the window.
pub fn on_show_request(show: impl Fn() + Send + 'static) {
    let listener_fd = INSTANCE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|g| g.listener_fd);
    let Some(listener_fd) = listener_fd else {
        return;
    };

    EXITING.store(true, Ordering::Release);
    stop_waiter_thread();
    EXITING.store(false, Ordering::Release);

    let mut pipe_fds = [0 as libc::c_int; 2];
    // SAFETY: `pipe_fds` has space for two file descriptors.
    if unsafe { libc::pipe(pipe_fds.as_mut_ptr()) } != 0 {
        return;
    }
    let (wake_read_fd, wake_write_fd) = (pipe_fds[0], pipe_fds[1]);
    set_cloexec(wake_read_fd);
    set_cloexec(wake_write_fd);

    let thread = std::thread::Builder::new()
        .name("show-request".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            let mut fds = [
                libc::pollfd {
                    fd: listener_fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: wake_read_fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            loop {
                fds[0].revents = 0;
                fds[1].revents = 0;
                // SAFETY: `fds` holds two valid `pollfd` entries for open descriptors.
                let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
                if rc < 0 {
                    if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    break;
                }
                if fds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)
                    != 0
                {
                    break;
                }
                if fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    break;
                }
                if fds[0].revents & libc::POLLIN != 0 {
                    // SAFETY: `listener_fd` is a valid listening AF_UNIX socket.
                    let client = unsafe {
                        libc::accept(listener_fd, std::ptr::null_mut(), std::ptr::null_mut())
                    };
                    if client < 0 {
                        let err = std::io::Error::last_os_error().raw_os_error();
                        if matches!(
                            err,
                            Some(e) if e == libc::EINTR || e == libc::EAGAIN || e == libc::EWOULDBLOCK
                        ) {
                            continue;
                        }
                        break;
                    }
                    let tv = libc::timeval {
                        tv_sec: 0,
                        tv_usec: 200_000,
                    };
                    // SAFETY: `client` is an open socket and `tv` is a valid `timeval`.
                    unsafe {
                        libc::setsockopt(
                            client,
                            libc::SOL_SOCKET,
                            libc::SO_RCVTIMEO,
                            (&raw const tv).cast(),
                            size_of::<libc::timeval>() as libc::socklen_t,
                        );
                    }
                    let mut buf = [0u8; 32];
                    // SAFETY: `client` is an open socket and `buf` is writable.
                    let n = unsafe { libc::read(client, buf.as_mut_ptr().cast(), buf.len()) };
                    // SAFETY: `client` is closed once here.
                    unsafe { libc::close(client) };
                    if n > 0
                        && buf[..n as usize].starts_with(b"SHOW")
                        && !EXITING.load(Ordering::Acquire)
                    {
                        show();
                    }
                }
            }
            // SAFETY: `wake_read_fd` is owned exclusively by this thread.
            unsafe { libc::close(wake_read_fd) };
        });

    match thread {
        Ok(thread) => {
            *SHOW_WAITER.lock().unwrap_or_else(|e| e.into_inner()) = Some(ShowWaiter {
                wake_write_fd,
                thread: Some(thread),
            });
        }
        Err(_) => {
            // SAFETY: thread failed to start; close both pipe ends here.
            unsafe {
                libc::close(wake_read_fd);
                libc::close(wake_write_fd);
            }
        }
    }
}

/// Stops listening for show requests and cleans up the single-instance socket and lock file.
pub fn stop_show_requests() {
    EXITING.store(true, Ordering::Release);
    stop_waiter_thread();
    let guard = INSTANCE.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(guard);
    EXITING.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_language_list_maps_bcp47_tags_and_falls_back() {
        assert_eq!(
            language_from_preferred_list("zh-Hant-TW\nen-US"),
            Language::ChineseTraditional
        );
        assert_eq!(
            language_from_preferred_list("zh-Hans-CN\nen-US"),
            Language::ChineseSimplified
        );
        assert_eq!(
            language_from_preferred_list("pt-BR\nen-US"),
            Language::PortugueseBrazil
        );
        assert_eq!(
            language_from_preferred_list("es-419\nen-US"),
            Language::Spanish
        );
        assert_eq!(
            language_from_preferred_list("ko-KR, fr-FR"),
            Language::French
        );
        assert_eq!(
            language_from_preferred_list("ko-KR, sv-SE"),
            Language::English
        );
        assert_eq!(language_from_preferred_list(""), Language::English);

        // Smoke-check live OS call.
        let _ = system_language();
    }

    #[test]
    fn cjk_font_resolves_japanese_and_both_chinese_variants() {
        for language in [
            Language::Japanese,
            Language::ChineseSimplified,
            Language::ChineseTraditional,
        ] {
            let (bytes, _index) = cjk_font(language)
                .unwrap_or_else(|| panic!("expected macOS system CJK font for {language:?}"));
            assert!(!bytes.is_empty(), "{language:?} font bytes empty");
        }
        assert!(cjk_font(Language::English).is_none());
    }

    #[test]
    fn local_time_and_process_cpu_time_return_valid_values() {
        let [year, month, day, hour, minute, second] = local_time();
        assert!(year >= 2020, "year={year}");
        assert!((1..=12).contains(&month), "month={month}");
        assert!((1..=31).contains(&day), "day={day}");
        assert!(hour <= 23, "hour={hour}");
        assert!(minute <= 59, "minute={minute}");
        assert!(second <= 59, "second={second}");

        let cpu = process_cpu_time().expect("getrusage should succeed");
        let _ = cpu;
    }

    #[test]
    fn a_second_start_shows_the_first_window_until_it_closes() {
        let dir =
            std::env::temp_dir().join(format!("obs-lite-mac-instance-{}", std::process::id()));
        let (settings, portable) = (
            dir.join("settings.json"),
            dir.join("portable").join("settings.json"),
        );
        let (settings_lock, settings_sock) = instance_paths(Some(&settings));
        let (portable_lock, portable_sock) = instance_paths(Some(&portable));

        assert!(single_instance(Some(&settings)));
        assert!(settings_lock.exists());
        assert!(settings_sock.exists());

        let (tx, rx) = std::sync::mpsc::channel();
        on_show_request(move || {
            let _ = tx.send(());
        });

        // Second start with the same settings notifies the first and returns false.
        assert!(!single_instance(Some(&settings)));
        rx.recv_timeout(Duration::from_secs(2))
            .expect("the first instance was not asked to show");

        // Closing stops accepting show requests and cleans up lock & socket.
        stop_show_requests();
        assert!(!settings_lock.exists());
        assert!(!settings_sock.exists());

        // A new start after stop_show_requests acquires the lock again without waking the old one.
        assert!(single_instance(Some(&settings)));
        assert!(
            rx.try_recv().is_err(),
            "the closing instance was asked to show"
        );
        stop_show_requests();
        assert!(!settings_lock.exists());
        assert!(!settings_sock.exists());

        // A portable copy has its own settings path and runs independently.
        assert!(single_instance(Some(&settings)));
        assert!(single_instance(Some(&portable)));
        assert!(portable_lock.exists());
        assert!(portable_sock.exists());
        stop_show_requests();
        assert!(!portable_lock.exists());
        assert!(!portable_sock.exists());
        let _ = std::fs::remove_file(&settings_lock);
        let _ = std::fs::remove_file(&settings_sock);
    }
}
