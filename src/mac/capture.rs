//! ScreenCaptureKit screen and window capture for macOS 13.0+.

use std::ffi::CStr;

use std::ffi::{c_char, c_void};
use std::panic::catch_unwind;

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::encoder::{Encoder, EncoderSettings, FrameRef, Outputs};
use super::ffi;
use crate::capture::{
    bgra_to_rgba, downscale, next_preview_deadline, recorded_area, repaint_for_picture,
};

use crate::capture::{AudioApp, PreviewFrame, RecordConfig, SessionOptions, Source, SourceId};

use crate::capture::PREVIEW_DEFAULT_WIDTH;
use crate::i18n::tr;
use crate::media::Clock;

pub type CaptureSizes = ((u32, u32), (u32, u32));

/// Raw display tuple collected from `obs_mac_list_displays`.
struct DisplayInfo {
    id: u32,
    width_px: u32,
    height_px: u32,
    is_main: bool,
    name: String,
}

/// Formats a window label as `"{title} — {app}"`, preserving `" — "` for `app.rs::window_app`.
fn format_window_label(title: &str, app: &str) -> String {
    if app.is_empty() || title == app {
        title.to_owned()
    } else {
        format!("{title} — {app}")
    }
}

/// Orders displays so the main display is first while keeping each display's index number.
fn displays_to_sources(displays: Vec<DisplayInfo>) -> Vec<Source> {
    let mut out: Vec<Source> = displays
        .iter()
        .enumerate()
        .map(|(i, d)| Source {
            id: SourceId::Monitor(d.id as isize),
            label: tr!(
                "Pantalla {} ({}×{}) {}",
                "Display {} ({}×{}) {}",
                i + 1,
                d.width_px,
                d.height_px,
                d.name
            )
            .trim_end()
            .to_owned(),
        })
        .collect();
    if let Some(i) = displays.iter().position(|d| d.is_main) {
        out[..=i].rotate_right(1);
    }
    out
}

/// Deduplicates audio apps by executable name (case-insensitive) and sorts alphabetically.
fn dedup_and_sort_audio_apps(raw: Vec<AudioApp>) -> Vec<AudioApp> {
    let mut apps: Vec<AudioApp> = Vec::new();
    for app in raw {
        if app.exe.is_empty() || apps.iter().any(|a| a.exe.eq_ignore_ascii_case(&app.exe)) {
            continue;
        }
        apps.push(app);
    }
    apps.sort_by_key(|a| a.exe.to_lowercase());
    apps
}

/// Lists capturable monitors (main display first) and top-level windows (excluding our own).
pub fn list_sources() -> Vec<Source> {
    unsafe extern "C" fn on_display(
        ctx: *mut c_void,
        display_id: u32,
        width_px: u32,
        height_px: u32,
        is_main: bool,
        name: *const c_char,
    ) {
        if ctx.is_null() {
            return;
        }
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `ctx` points to a valid `Vec<DisplayInfo>` on the caller's stack for the
            // synchronous duration of `obs_mac_list_displays`.
            let list = unsafe { &mut *(ctx.cast::<Vec<DisplayInfo>>()) };
            let name = if name.is_null() {
                String::new()
            } else {
                // SAFETY: `name` is a valid NUL-terminated UTF-8 C string during this callback.
                unsafe { CStr::from_ptr(name) }
                    .to_string_lossy()
                    .into_owned()
            };
            list.push(DisplayInfo {
                id: display_id,
                width_px,
                height_px,
                is_main,
                name,
            });
        }));
    }

    unsafe extern "C" fn on_window(
        ctx: *mut c_void,
        window_id: u32,
        _pid: u32,
        title: *const c_char,
        app_name: *const c_char,
    ) {
        if ctx.is_null() {
            return;
        }
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `ctx` points to a valid `Vec<Source>` on the caller's stack for the
            // synchronous duration of `obs_mac_list_windows`.
            let list = unsafe { &mut *(ctx.cast::<Vec<Source>>()) };
            let title = if title.is_null() {
                String::new()
            } else {
                // SAFETY: `title` is a valid NUL-terminated UTF-8 C string during this callback.
                unsafe { CStr::from_ptr(title) }
                    .to_string_lossy()
                    .into_owned()
            };
            if title.trim().is_empty() {
                return;
            }
            let app = if app_name.is_null() {
                String::new()
            } else {
                // SAFETY: `app_name` is a valid NUL-terminated UTF-8 C string during this callback.
                unsafe { CStr::from_ptr(app_name) }
                    .to_string_lossy()
                    .into_owned()
            };
            list.push(Source {
                id: SourceId::Window(window_id as isize),
                label: format_window_label(&title, &app),
            });
        }));
    }

    let mut displays: Vec<DisplayInfo> = Vec::new();
    // SAFETY: `displays` outlives the synchronous `obs_mac_list_displays` call.
    unsafe {
        ffi::obs_mac_list_displays((&raw mut displays).cast(), on_display);
    }

    let mut out = displays_to_sources(displays);
    // SAFETY: `out` outlives the synchronous `obs_mac_list_windows` call.
    unsafe {
        ffi::obs_mac_list_windows((&raw mut out).cast(), on_window);
    }
    out
}

/// Applications with a GUI presence / visible windows whose audio can be captured, excluding obs-lite.
pub fn list_audio_apps() -> Vec<AudioApp> {
    unsafe extern "C" fn on_app(
        ctx: *mut c_void,
        pid: u32,
        exe_name: *const c_char,
        title: *const c_char,
    ) {
        if ctx.is_null() {
            return;
        }
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `ctx` points to a valid `Vec<AudioApp>` on the caller's stack for the
            // synchronous duration of `obs_mac_list_audio_apps`.
            let list = unsafe { &mut *(ctx.cast::<Vec<AudioApp>>()) };
            let exe = if exe_name.is_null() {
                String::new()
            } else {
                // SAFETY: `exe_name` is a valid NUL-terminated UTF-8 C string during this callback.
                unsafe { CStr::from_ptr(exe_name) }
                    .to_string_lossy()
                    .into_owned()
            };
            let title = if title.is_null() {
                String::new()
            } else {
                // SAFETY: `title` is a valid NUL-terminated UTF-8 C string during this callback.
                unsafe { CStr::from_ptr(title) }
                    .to_string_lossy()
                    .into_owned()
            };
            list.push(AudioApp { pid, exe, title });
        }));
    }

    let mut raw: Vec<AudioApp> = Vec::new();
    // SAFETY: `raw` outlives the synchronous `obs_mac_list_audio_apps` call.
    unsafe {
        ffi::obs_mac_list_audio_apps((&raw mut raw).cast(), on_app);
    }
    dedup_and_sort_audio_apps(raw)
}

/// Whether the window with `CGWindowID` `id` still exists.
pub fn window_open(id: isize) -> bool {
    u32::try_from(id)
        .ok()
        .filter(|&w| w != 0)
        // SAFETY: `obs_mac_window_open` takes a plain `u32` `CGWindowID`.
        .is_some_and(|w| unsafe { ffi::obs_mac_window_open(w) })
}

/// Tightly packed BGRA copy of the newest captured frame for screenshots and stale preview refreshes.
#[derive(Clone)]
struct CapturedFrame {
    data: Vec<u8>,
    size: (u32, u32),
    stride: usize,
}

impl CapturedFrame {
    fn store(&mut self, bgra: &[u8], (w, h): (u32, u32), stride: usize) {
        let row_bytes = w as usize * 4;
        let total = row_bytes * h as usize;
        self.data.clear();
        if self.data.capacity() < total {
            self.data.reserve(total - self.data.capacity());
        }
        for row in 0..h as usize {
            let start = row * stride;
            self.data.extend_from_slice(&bgra[start..start + row_bytes]);
        }
        self.size = (w, h);
        self.stride = row_bytes;
    }

    fn from_bgra(bgra: &[u8], size: (u32, u32), stride: usize) -> Self {
        let mut frame = Self {
            data: Vec::new(),
            size,
            stride: size.0 as usize * 4,
        };
        frame.store(bgra, size, stride);
        frame
    }
}

/// State shared between the ScreenCaptureKit callback queue, the audio mixer, and the UI.
pub struct Shared {
    pub preview: Mutex<Option<PreviewFrame>>,
    pub preview_width: AtomicUsize,
    pub preview_hidden: AtomicBool,
    preview_stale: AtomicBool,
    pub frames: AtomicU64,
    pub clock: Arc<Clock>,
    pub encoder_ready: Arc<AtomicBool>,
    pub encoder: Mutex<Option<Encoder>>,
    pub outputs: Arc<Mutex<Outputs>>,
    pub sizes: Mutex<Option<CaptureSizes>>,
    last_frame: Mutex<Option<CapturedFrame>>,
    refreshing_preview: AtomicBool,
    finished: AtomicBool,
    error: Mutex<Option<String>>,
    repaint: Option<eframe::egui::Context>,
}

impl Shared {
    fn new(repaint: Option<eframe::egui::Context>) -> Self {
        Self {
            preview: Mutex::new(None),
            preview_width: AtomicUsize::new(PREVIEW_DEFAULT_WIDTH),
            preview_hidden: AtomicBool::new(false),
            preview_stale: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            clock: Arc::new(Clock::new()),
            encoder_ready: Arc::new(AtomicBool::new(false)),
            encoder: Mutex::new(None),
            outputs: Arc::default(),
            sizes: Mutex::new(None),
            last_frame: Mutex::new(None),
            refreshing_preview: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            error: Mutex::new(None),
            repaint,
        }
    }
}

struct CallbackState {
    shared: Arc<Shared>,
    source: SourceId,
    record: Option<RecordConfig>,
    fps: u32,
    preview_interval: Option<Duration>,
    next_preview: Option<Instant>,
    failed: bool,
}

impl CallbackState {
    fn new(shared: Arc<Shared>, opts: &SessionOptions) -> Self {
        Self {
            shared,
            source: opts.source,
            record: opts.record.clone(),
            fps: opts.fps.max(1),
            preview_interval: (opts.preview_fps > 0)
                .then(|| Duration::from_secs_f64(1.0 / opts.preview_fps as f64)),
            next_preview: None,
            failed: false,
        }
    }

    fn on_frame(&mut self, bgra: &[u8], size: (u32, u32), stride: usize) {
        let shared = self.shared.clone();
        shared.frames.fetch_add(1, Ordering::Relaxed);

        {
            let mut last = shared.last_frame.lock().unwrap();
            match last.as_mut() {
                Some(existing) => existing.store(bgra, size, stride),
                None => *last = Some(CapturedFrame::from_bgra(bgra, size, stride)),
            }
        }

        if self.record.is_some() && !self.failed {
            if let Err(e) = self.ensure_encoder(size) {
                self.failed = true;
                let mut err = shared.error.lock().unwrap();
                if err.is_none() {
                    *err = Some(e);
                }
                drop(err);
                shared.finished.store(true, Ordering::Release);
                if let Some(ctx) = &shared.repaint {
                    ctx.request_repaint();
                }
                return;
            }
            if let Some(enc) = shared.encoder.lock().unwrap().as_ref() {
                enc.push_frame(&FrameRef {
                    data: bgra,
                    size,
                    stride,
                });
            }
        }

        // Read once: if shown again between two reads, a frame would be neither previewed nor marked stale.
        let hidden = shared.preview_hidden.load(Ordering::Relaxed);
        if !hidden {
            if let Some(next) = self.preview_interval.and_then(|interval| {
                next_preview_deadline(Instant::now(), self.next_preview, interval, self.fps)
            }) {
                self.next_preview = Some(next);
                let (w, h) = (size.0 as usize, size.1 as usize);
                let pw = shared
                    .preview_width
                    .load(Ordering::Relaxed)
                    .clamp(64.min(w), w);
                let ph = (h * pw / w).max(1);
                let rgba = downscale(bgra, (w, h), stride, (pw, ph));
                let mut preview = shared.preview.lock().unwrap();
                replace_preview(&mut preview, rgba, [pw, ph]);
                shared.preview_stale.store(false, Ordering::Release);
                drop(preview);
                if let Some(ctx) = &shared.repaint {
                    repaint_for_picture(ctx);
                }
            }
        } else if self.preview_interval.is_some() {
            shared.preview_stale.store(true, Ordering::Release);
        }
    }

    /// Initializes the encoder outside `shared.encoder`'s lock so the UI, mixer, and camera
    /// threads never stall while VideoToolbox/AudioToolbox start up.
    fn ensure_encoder(&mut self, size: (u32, u32)) -> Result<(), String> {
        if self.shared.encoder.lock().unwrap().is_some() {
            return Ok(());
        }
        let rec = self
            .record
            .as_ref()
            .ok_or_else(|| "not recording".to_owned())?;
        let area = recorded_area(rec.region, size)?;
        let raw_input = match area {
            Some(r) => (r.width, r.height),
            None => (size.0 & !1, size.1 & !1),
        };
        if raw_input.0 < 2 || raw_input.1 < 2 {
            return Err(tr!(
                "esta fuente no está disponible",
                "this source is not available"
            )
            .to_owned());
        }
        let input = (raw_input.0.max(2) & !1, raw_input.1.max(2) & !1);
        let output = rec.resolution.apply(input);
        let settings = EncoderSettings {
            origin: area.map(|r| (r.x, r.y)),
            input,
            output,
            fps: self.fps,
            bitrate: rec.quality.bitrate(output.0, output.1, self.fps),
            audio: rec.audio,
            overlay: rec.overlay,
        };
        let created = Encoder::new(
            settings,
            self.shared.clock.clone(),
            self.shared.encoder_ready.clone(),
            self.shared.outputs.clone(),
        )?;
        *self.shared.encoder.lock().unwrap() = Some(created);
        *self.shared.sizes.lock().unwrap() = Some((input, output));
        Ok(())
    }

    fn on_ended(&self, error: Option<String>) {
        // When a captured window closes, leave `error` empty so `app.rs::follow_window` can
        // check if the app opened a replacement window (e.g. fullscreen transition).
        let error = match self.source {
            SourceId::Window(w) if !window_open(w) => None,
            _ => error,
        };
        if let Some(err) = error {
            let mut slot = self.shared.error.lock().unwrap();
            if slot.is_none() {
                *slot = Some(err);
            }
        }
        self.shared.finished.store(true, Ordering::Release);
        if let Some(ctx) = &self.shared.repaint {
            ctx.request_repaint();
        }
    }
}

fn replace_preview(preview: &mut Option<PreviewFrame>, rgba: Vec<u8>, size: [usize; 2]) {
    let seq = preview.as_ref().map_or(0, |p| p.seq + 1);
    *preview = Some(PreviewFrame { size, rgba, seq });
}

fn refresh_preview(shared: &Shared) {
    let previous_seq = shared.preview.lock().unwrap().as_ref().map(|p| p.seq);
    let width = shared.preview_width.load(Ordering::Relaxed);
    let Some(frame) = shared.last_frame.lock().unwrap().clone() else {
        return;
    };
    let (w, h) = (frame.size.0 as usize, frame.size.1 as usize);
    if w == 0 || h == 0 {
        return;
    }
    let pw = width.clamp(64.min(w), w);
    let ph = (h * pw / w).max(1);
    let rgba = downscale(&frame.data, (w, h), frame.stride, (pw, ph));
    let mut preview = shared.preview.lock().unwrap();
    if shared.preview_hidden.load(Ordering::Acquire) {
        shared.preview_stale.store(true, Ordering::Release);
    } else if preview.as_ref().map(|p| p.seq) == previous_seq {
        replace_preview(&mut preview, rgba, [pw, ph]);
    }
}

unsafe extern "C" fn sc_frame_cb(
    ctx: *mut c_void,
    bgra_ptr: *const u8,
    stride: usize,
    width: u32,
    height: u32,
) {
    if ctx.is_null() || bgra_ptr.is_null() || width == 0 || height == 0 {
        return;
    }
    let (w, h) = (width as usize, height as usize);
    let Some(row_bytes) = w.checked_mul(4) else {
        return;
    };
    if stride < row_bytes {
        return;
    }
    let Some(byte_len) = stride
        .checked_mul(h - 1)
        .and_then(|n| n.checked_add(row_bytes))
    else {
        return;
    };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `ctx` is owned by `Session` and remains valid until `obs_mac_sc_stop` drains the
        // serial capture queue; `bgra_ptr` points to a locked `CVPixelBuffer` valid for `byte_len`
        // bytes during this synchronous callback.
        let state = unsafe { &mut *(ctx.cast::<CallbackState>()) };
        // SAFETY: `bgra_ptr` is locked read-only with `stride >= width * 4` and `height >= 1`.
        let bgra = unsafe { std::slice::from_raw_parts(bgra_ptr, byte_len) };
        state.on_frame(bgra, (width, height), stride);
    }));
}

unsafe extern "C" fn sc_ended_cb(ctx: *mut c_void, error_nullable: *const c_char) {
    if ctx.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `ctx` is owned by `Session` and remains valid until `obs_mac_sc_stop` drains the
        // serial capture queue.
        let state = unsafe { &*(ctx.cast::<CallbackState>()) };
        let error = if error_nullable.is_null() {
            None
        } else {
            // SAFETY: `error_nullable` is a valid NUL-terminated C string during this callback.
            let msg = unsafe { CStr::from_ptr(error_nullable) }
                .to_string_lossy()
                .into_owned();
            (!msg.trim().is_empty()).then_some(msg)
        };
        state.on_ended(error);
    }));
}

pub struct Session {
    handle: Option<*mut c_void>,
    callback_ctx: Option<*mut CallbackState>,
    pub shared: Arc<Shared>,
}

// SAFETY: `handle` and `callback_ctx` are opaque native pointers exclusively torn down by `&mut self`
// in `halt`/`stop`/`drop` after `obs_mac_sc_stop` drains the Swift capture queue; `shared` is `Send + Sync`.
unsafe impl Send for Session {}
// SAFETY: Shared state is synchronized; raw pointers are only dereferenced in `&mut self` teardown.
unsafe impl Sync for Session {}

impl Session {
    pub fn start(
        opts: SessionOptions,
        repaint: Option<eframe::egui::Context>,
    ) -> Result<Self, String> {
        let (display_id, window_id) = match opts.source {
            SourceId::Monitor(id) => (
                u32::try_from(id).ok().filter(|&d| d != 0).ok_or_else(|| {
                    tr!(
                        "esta fuente no está disponible",
                        "this source is not available"
                    )
                    .to_owned()
                })?,
                0,
            ),
            SourceId::Window(id) => (
                0,
                u32::try_from(id).ok().filter(|&w| w != 0).ok_or_else(|| {
                    tr!(
                        "esta fuente no está disponible",
                        "this source is not available"
                    )
                    .to_owned()
                })?,
            ),
        };

        let shared = Arc::new(Shared::new(repaint));
        let callback_ctx = Box::into_raw(Box::new(CallbackState::new(shared.clone(), &opts)));
        let mut err_out: *mut c_char = std::ptr::null_mut();

        // Combine `NSWindow.sharingType` (macOS 13-14) with SCK `excludingApplications` (macOS 15+).
        let exclude_self = super::sys::is_excluded_from_capture();
        // SAFETY: `callback_ctx` stays valid until `obs_mac_sc_stop` drains all callbacks or until
        // reclaimed below if `obs_mac_sc_start` returns null; `err_out` is a valid out-pointer.
        let handle = unsafe {
            ffi::obs_mac_sc_start(
                display_id,
                window_id,
                opts.fps.max(1),
                opts.cursor,
                exclude_self,
                callback_ctx.cast(),
                sc_frame_cb,
                sc_ended_cb,
                &raw mut err_out,
            )
        };

        if handle.is_null() {
            // SAFETY: `obs_mac_sc_start` returned null and left no active stream using `callback_ctx`.
            unsafe {
                drop(Box::from_raw(callback_ctx));
            }
            let message = if err_out.is_null() {
                tr!(
                    "esta fuente no está disponible",
                    "this source is not available"
                )
                .to_owned()
            } else {
                // SAFETY: `err_out` was allocated by `strdup` in Swift and must be freed via `obs_mac_free_string`.
                let msg = unsafe { CStr::from_ptr(err_out) }
                    .to_string_lossy()
                    .into_owned();
                // SAFETY: `err_out` came from `obs_mac_sc_start`.
                unsafe { ffi::obs_mac_free_string(err_out) };
                msg
            };
            return Err(message);
        }

        if !err_out.is_null() {
            // SAFETY: `err_out` was allocated by Swift and is no longer needed.
            unsafe { ffi::obs_mac_free_string(err_out) };
        }

        Ok(Self {
            handle: Some(handle),
            callback_ctx: Some(callback_ctx),
            shared,
        })
    }

    /// The capture ended (window closed, display disconnected, or stream error).
    pub fn is_finished(&self) -> bool {
        self.shared.finished.load(Ordering::Acquire)
    }

    /// Size of the source in physical pixels, once the first frame has arrived.
    pub fn source_size(&self) -> Option<(u32, u32)> {
        self.shared
            .last_frame
            .lock()
            .unwrap()
            .as_ref()
            .map(|f| f.size)
    }

    /// The newest captured frame as tightly packed opaque RGBA pixels: `(width, height, rgba)`.
    pub fn snapshot(&self) -> Result<(u32, u32, Vec<u8>), String> {
        let last = self.shared.last_frame.lock().unwrap();
        let Some(frame) = last.as_ref() else {
            return Err(tr!(
                "todavía no hay imagen de la fuente",
                "there is no image from the source yet"
            )
            .to_owned());
        };
        let rgba = bgra_to_rgba(
            &frame.data,
            frame.size.0 as usize,
            frame.size.1 as usize,
            frame.stride,
        );
        Ok((frame.size.0, frame.size.1, rgba))
    }

    /// Refreshes the preview from `last_frame` if frames arrived while the preview was hidden.
    pub fn refresh_preview_if_needed(&self) {
        let shared = &self.shared;
        if !shared.preview_stale.load(Ordering::Acquire)
            || shared.refreshing_preview.swap(true, Ordering::AcqRel)
        {
            return;
        }
        if !shared.preview_stale.swap(false, Ordering::AcqRel) {
            shared.refreshing_preview.store(false, Ordering::Release);
            return;
        }
        struct ResetGuard(Arc<Shared>);
        impl Drop for ResetGuard {
            fn drop(&mut self) {
                self.0.refreshing_preview.store(false, Ordering::Release);
            }
        }
        let worker = shared.clone();
        let started = thread::Builder::new()
            .name("preview-refresh".into())
            .spawn(move || {
                let _guard = ResetGuard(worker.clone());
                refresh_preview(&worker);
                if let Some(ctx) = &worker.repaint {
                    repaint_for_picture(ctx);
                }
            });
        if started.is_err() {
            shared.refreshing_preview.store(false, Ordering::Release);
        }
    }

    fn halt(&mut self) {
        if let Some(handle) = self.handle.take() {
            // SAFETY: `handle` is a live opaque pointer returned by `obs_mac_sc_start`;
            // `obs_mac_sc_stop` drains the capture queue before returning so no callbacks run afterward.
            unsafe {
                ffi::obs_mac_sc_stop(handle);
                ffi::obs_mac_sc_destroy(handle);
            }
        }
        if let Some(ctx) = self.callback_ctx.take() {
            // SAFETY: `ctx` was allocated with `Box::into_raw` and `obs_mac_sc_stop` ensured all
            // native callbacks have finished.
            unsafe {
                drop(Box::from_raw(ctx));
            }
        }
    }

    /// Stops capturing and hands back the encoder (if recording) and any stream error.
    pub fn stop(mut self) -> (Option<Encoder>, Option<String>) {
        self.halt();
        let error = self.shared.error.lock().unwrap().take();
        (self.shared.encoder.lock().unwrap().take(), error)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.halt();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::placement;
    use crate::config::Region;

    use crate::capture::Placement;

    #[test]
    fn the_main_screen_comes_first() {
        let displays = vec![
            DisplayInfo {
                id: 10,
                width_px: 1920,
                height_px: 1080,
                is_main: false,
                name: "Secondary".into(),
            },
            DisplayInfo {
                id: 1,
                width_px: 3024,
                height_px: 1964,
                is_main: true,
                name: "Built-in Retina Display".into(),
            },
            DisplayInfo {
                id: 20,
                width_px: 2560,
                height_px: 1440,
                is_main: false,
                name: "Studio Display".into(),
            },
        ];
        let sources = displays_to_sources(displays);
        assert_eq!(sources.first().map(|s| s.id), Some(SourceId::Monitor(1)));
        assert_eq!(
            sources.iter().map(|s| s.id).collect::<Vec<_>>(),
            vec![
                SourceId::Monitor(1),
                SourceId::Monitor(10),
                SourceId::Monitor(20),
            ]
        );
        assert!(sources[0].label.contains("3024×1964"));
        assert!(sources[0].label.contains("Built-in Retina Display"));

        let live = list_sources();
        let monitors: Vec<_> = live
            .iter()
            .filter(|s| matches!(s.id, SourceId::Monitor(_)))
            .collect();
        if !monitors.is_empty() {
            assert_eq!(live.first().map(|s| s.id), Some(monitors[0].id));
        }
    }

    #[test]
    fn window_labels_preserve_delimiter_and_avoid_duplicates() {
        assert_eq!(
            format_window_label("Inbox — Mail", "Mail"),
            "Inbox — Mail — Mail"
        );
        assert_eq!(format_window_label("Safari", "Safari"), "Safari");
        assert_eq!(format_window_label("Untitled", ""), "Untitled");
    }

    #[test]
    fn audio_apps_are_deduplicated_and_sorted() {
        let apps = dedup_and_sort_audio_apps(vec![
            AudioApp {
                pid: 10,
                exe: "Spotify".into(),
                title: "Spotify".into(),
            },
            AudioApp {
                pid: 20,
                exe: "firefox".into(),
                title: "Mozilla Firefox".into(),
            },
            AudioApp {
                pid: 30,
                exe: "spotify".into(),
                title: "Spotify Helper".into(),
            },
            AudioApp {
                pid: 40,
                exe: String::new(),
                title: "Empty".into(),
            },
        ]);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].exe, "firefox");
        assert_eq!(apps[1].exe, "Spotify");
    }

    #[test]
    fn invalid_window_ids_are_not_open_and_fail_cleanly() {
        assert!(!window_open(0));
        assert!(!window_open(-1));
        let opts = SessionOptions {
            source: SourceId::Window(0),
            fps: 30,
            cursor: false,
            preview_fps: 0,
            record: None,
        };
        assert!(Session::start(opts, None).is_err());
    }

    #[test]
    fn shared_layout_snapshot_and_hidden_preview_refresh_work() {
        let shared = Arc::new(Shared::new(None));
        let session = Session {
            handle: None,
            callback_ctx: None,
            shared: shared.clone(),
        };
        assert_eq!(session.source_size(), None);
        assert!(session.snapshot().is_err());

        let opts = SessionOptions {
            source: SourceId::Monitor(1),
            fps: 30,
            cursor: true,
            preview_fps: 15,
            record: None,
        };
        let mut state = CallbackState::new(shared.clone(), &opts);

        // 2x2 BGRA with 12-byte row stride (4 bytes padding per row).
        let blue_frame: [u8; 24] = [
            255, 0, 0, 255, 255, 0, 0, 255, 9, 9, 9, 9, // row 0
            255, 0, 0, 255, 255, 0, 0, 255, 9, 9, 9, 9, // row 1
        ];
        state.on_frame(&blue_frame, (2, 2), 12);
        assert_eq!(shared.frames.load(Ordering::Relaxed), 1);
        assert_eq!(session.source_size(), Some((2, 2)));
        assert_eq!(
            session.snapshot().unwrap(),
            (
                2,
                2,
                vec![
                    0, 0, 255, 255, 0, 0, 255, 255, // row 0 RGBA
                    0, 0, 255, 255, 0, 0, 255, 255, // row 1 RGBA
                ]
            )
        );
        assert_eq!(
            shared
                .preview
                .lock()
                .unwrap()
                .as_ref()
                .map(|p| p.rgba.clone()),
            Some(vec![
                0, 0, 255, 255, 0, 0, 255, 255, //
                0, 0, 255, 255, 0, 0, 255, 255,
            ])
        );

        // Hide preview, deliver green frame, then unhide and refresh without another frame.
        shared.preview_hidden.store(true, Ordering::Release);
        let green_frame: [u8; 16] = [
            0, 255, 0, 255, 0, 255, 0, 255, //
            0, 255, 0, 255, 0, 255, 0, 255,
        ];
        state.on_frame(&green_frame, (2, 2), 8);
        assert!(shared.preview_stale.load(Ordering::Acquire));

        shared.preview_hidden.store(false, Ordering::Release);
        session.refresh_preview_if_needed();

        let deadline = Instant::now() + Duration::from_secs(2);
        while shared.refreshing_preview.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            shared
                .preview
                .lock()
                .unwrap()
                .as_ref()
                .map(|p| p.rgba.clone()),
            Some(vec![
                0, 255, 0, 255, 0, 255, 0, 255, //
                0, 255, 0, 255, 0, 255, 0, 255,
            ])
        );
    }

    #[test]
    fn region_and_placement_match_capture_sizes() {
        let region = Region {
            x: 100,
            y: 50,
            width: 800,
            height: 600,
        };
        assert_eq!(recorded_area(Some(region), (1920, 1080)), Ok(Some(region)));
        assert!(recorded_area(Some(region), (80, 480)).is_err());
        assert_eq!(
            placement((1921, 1081), (1920, 1080), None),
            Placement::Crop((0, 0))
        );
        assert_eq!(placement((1280, 720), (1920, 1080), None), Placement::Scale);
    }
}
