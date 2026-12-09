//! AVFoundation camera enumeration and capture.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use super::ffi;
use crate::camera::{CameraDevice, CameraFrame, CameraShared};
use crate::i18n::tr;

/// macOS prompts via TCC (`AVCaptureDevice.requestAccess(for: .video)`) the first time a camera
/// is opened, which may block waiting for the user's answer.
pub const OPENING_ASKS_USER: bool = true;

/// How often the capture loop checks for stop or disconnect notifications.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Available video capture devices (`uniqueID` and `localizedName`).
pub fn list_devices() -> Vec<CameraDevice> {
    let mut devices = Vec::new();
    let ctx = (&mut devices as *mut Vec<CameraDevice>).cast::<c_void>();
    // SAFETY: `ctx` points to `devices` for the synchronous duration of `obs_mac_list_cameras`,
    // and `on_camera_device` only mutates it from callbacks invoked before return.
    unsafe {
        ffi::obs_mac_list_cameras(ctx, on_camera_device);
    }
    devices
}

unsafe extern "C" fn on_camera_device(
    ctx: *mut c_void,
    unique_id: *const c_char,
    name: *const c_char,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() || unique_id.is_null() || name.is_null() {
            return;
        }
        // SAFETY: `ctx` is a valid `&mut Vec<CameraDevice>` passed into `obs_mac_list_cameras`, and
        // `unique_id` / `name` are valid NUL-terminated UTF-8 strings for the duration of this call.
        unsafe {
            let devices = &mut *ctx.cast::<Vec<CameraDevice>>();
            let id = CStr::from_ptr(unique_id).to_string_lossy().into_owned();
            let name = CStr::from_ptr(name).to_string_lossy().into_owned();
            devices.push(CameraDevice { id, name });
        }
    }));
}

/// Shared callback context kept alive until `obs_mac_camera_stop` returns and drains all callbacks.
struct CameraCallbackState {
    shared: *const CameraShared,
    repaint: Option<eframe::egui::Context>,
    ended: Mutex<Option<Option<String>>>,
}

// SAFETY: `shared` points to `CameraShared` (`Send + Sync`) which outlives `obs_mac_camera_stop`
// and `Box::from_raw` in `capture`; `egui::Context` is `Send + Sync`.
unsafe impl Send for CameraCallbackState {}
// SAFETY: all fields use atomic or mutex synchronization.
unsafe impl Sync for CameraCallbackState {}

struct CameraStreamGuard {
    handle: *mut c_void,
    ctx_ptr: *mut CameraCallbackState,
}

impl Drop for CameraStreamGuard {
    fn drop(&mut self) {
        // SAFETY: `obs_mac_camera_stop` synchronously stops `AVCaptureSession` on its session
        // queue and drains `sampleQueue`, guaranteeing no `on_opened`, `on_frame`, or `on_ended`
        // callback runs after it returns. Only then are `handle` and `ctx_ptr` freed.
        unsafe {
            ffi::obs_mac_camera_stop(self.handle);
            ffi::obs_mac_camera_destroy(self.handle);
            drop(Box::from_raw(self.ctx_ptr));
        }
    }
}

unsafe extern "C" fn on_camera_opened(ctx: *mut c_void) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        // SAFETY: `ctx` remains valid until `obs_mac_camera_stop` returns.
        unsafe {
            let state = &*ctx.cast::<CameraCallbackState>();
            (*state.shared).set_opened();
        }
    }));
}

unsafe extern "C" fn on_camera_frame(
    ctx: *mut c_void,
    bgra_ptr: *const u8,
    stride: usize,
    width: u32,
    height: u32,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() || bgra_ptr.is_null() || width == 0 || height == 0 {
            return;
        }
        // SAFETY: `ctx` remains valid until `obs_mac_camera_stop` returns and drains `sampleQueue`.
        let state = unsafe { &*ctx.cast::<CameraCallbackState>() };
        // SAFETY: `state.shared` outlives the capture stream.
        let shared = unsafe { &*state.shared };
        if shared.stopped() {
            return;
        }

        let Some(row_bytes) = (width as usize).checked_mul(4) else {
            return;
        };
        let Some(span) = stride.checked_mul((height as usize).saturating_sub(1)) else {
            return;
        };
        let Some(needed_bytes) = span.checked_add(row_bytes) else {
            return;
        };
        if stride < row_bytes {
            return;
        }

        // SAFETY: `CVPixelBuffer` base address is locked for reading in Swift for the duration of this
        // callback and contains at least `stride * (height - 1) + width * 4` bytes.
        let raw = unsafe { std::slice::from_raw_parts(bgra_ptr, needed_bytes) };
        let Some(bgra) = pack_bgra(raw, stride, width, height) else {
            return;
        };

        shared.deliver(
            CameraFrame {
                width,
                height,
                bgra,
            },
            state.repaint.as_ref(),
        );
    }));
}

unsafe extern "C" fn on_camera_ended(ctx: *mut c_void, error_nullable: *const c_char) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        // SAFETY: `ctx` remains valid until `obs_mac_camera_stop` returns; `error_nullable` is null or
        // a valid NUL-terminated UTF-8 string for the duration of this callback.
        unsafe {
            let state = &*ctx.cast::<CameraCallbackState>();
            let msg = (!error_nullable.is_null()).then(|| {
                CStr::from_ptr(error_nullable)
                    .to_string_lossy()
                    .into_owned()
            });
            if let Ok(mut ended) = state.ended.lock() {
                *ended = Some(msg);
            }
        }
    }));
}

/// Captures frames from `device` until `shared.stopped()` returns true.
pub fn capture(
    device: &str,
    shared: &CameraShared,
    repaint: Option<&eframe::egui::Context>,
) -> Result<(), String> {
    // Format selection happens in `ObsMacCameraCapture.configureBestFormat` using the exact same
    // ranking as `crate::camera::best_mode`; keep the shared helper referenced for macOS builds.
    let _ = crate::camera::best_mode([(0u32, 0u32, 0.0f64); 0]);

    let c_id = CString::new(device).map_err(|e| e.to_string())?;
    let state = Box::new(CameraCallbackState {
        shared: shared as *const CameraShared,
        repaint: repaint.cloned(),
        ended: Mutex::new(None),
    });
    let ctx_ptr = Box::into_raw(state);

    let mut err_ptr: *mut c_char = std::ptr::null_mut();
    // SAFETY: `c_id` is NUL-terminated UTF-8; `ctx_ptr` outlives `obs_mac_camera_stop` (or is
    // freed below if `obs_mac_camera_start` returns null); `err_ptr` is freed via
    // `obs_mac_free_string`.
    let handle = unsafe {
        ffi::obs_mac_camera_start(
            c_id.as_ptr(),
            ctx_ptr.cast::<c_void>(),
            on_camera_opened,
            on_camera_frame,
            on_camera_ended,
            &mut err_ptr,
        )
    };

    if handle.is_null() {
        shared.set_opened();
        let raw_err = take_ffi_error(err_ptr);
        // SAFETY: `obs_mac_camera_start` failed and returned null, so no callbacks remain active.
        unsafe {
            drop(Box::from_raw(ctx_ptr));
        }
        return Err(localize_camera_error(raw_err));
    }

    let _guard = CameraStreamGuard { handle, ctx_ptr };

    while !shared.stopped() {
        thread::sleep(POLL_INTERVAL);
        if shared.stopped() {
            break;
        }
        // SAFETY: `ctx_ptr` is kept alive by `_guard` until after `obs_mac_camera_stop` returns.
        let state = unsafe { &*ctx_ptr };
        if let Some(ended_err) = state.ended.lock().unwrap().take() {
            let why = ended_err.unwrap_or_else(|| {
                tr!(
                    "la cámara dejó de enviar imágenes",
                    "the camera stopped sending pictures"
                )
                .to_owned()
            });
            return Err(why);
        }
    }

    Ok(())
}

/// Copies `height` rows of `width` BGRA pixels separated by `stride` bytes into a tightly packed
/// `width * height * 4` buffer.
pub(crate) fn pack_bgra(data: &[u8], stride: usize, width: u32, height: u32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let row = (width as usize).checked_mul(4)?;
    if stride < row {
        return None;
    }
    let span = stride.checked_mul((height as usize).saturating_sub(1))?;
    let min_len = span.checked_add(row)?;
    if data.len() < min_len {
        return None;
    }
    let mut out = Vec::with_capacity(row.checked_mul(height as usize)?);
    for y in 0..height as usize {
        let start = y * stride;
        out.extend_from_slice(&data[start..start + row]);
    }
    Some(out)
}

fn take_ffi_error(err_ptr: *mut c_char) -> Option<String> {
    if err_ptr.is_null() {
        return None;
    }
    // SAFETY: `err_ptr` was allocated via `strdup` in Swift and is freed once here.
    unsafe {
        let msg = CStr::from_ptr(err_ptr).to_string_lossy().into_owned();
        ffi::obs_mac_free_string(err_ptr);
        Some(msg)
    }
}

fn localize_camera_error(raw: Option<String>) -> String {
    match raw.as_deref() {
        Some(msg) if msg.contains("camera access was not granted") => tr!(
            "no se concedió acceso a la cámara; elígela de nuevo o permítelo en los ajustes de privacidad del sistema",
            "camera access was not granted; choose the camera again, or allow it in the system's privacy settings"
        )
        .to_owned(),
        Some(msg) if msg.contains("camera not found") => {
            tr!("cámara no encontrada", "camera not found").to_owned()
        }
        Some(msg) => msg.to_owned(),
        None => tr!(
            "la cámara dejó de enviar imágenes",
            "the camera stopped sending pictures"
        )
        .to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_device_enumeration_is_safe() {
        let devices = list_devices();
        for dev in devices {
            assert!(!dev.id.is_empty());
        }
    }

    #[test]
    fn stride_padding_is_packed_tightly() {
        // 2x2 BGRA image with 12-byte stride; last row may omit trailing padding.
        let padded = [
            1, 2, 3, 255, 4, 5, 6, 255, 0, 0, 0, 0, // row 0 + 4 bytes padding
            7, 8, 9, 255, 10, 11, 12, 255, // row 1 without trailing padding
        ];
        assert_eq!(
            pack_bgra(&padded, 12, 2, 2),
            Some(vec![
                1, 2, 3, 255, 4, 5, 6, 255, // row 0
                7, 8, 9, 255, 10, 11, 12, 255, // row 1
            ])
        );
        assert_eq!(pack_bgra(&padded, 8, 3, 2), None);
        assert_eq!(pack_bgra(&padded[..19], 12, 2, 2), None);
        assert_eq!(pack_bgra(&padded, 8, 0, 2), None);
    }

    #[test]
    fn best_mode_prefers_25fps_and_caps_width_at_1280() {
        let modes = [
            (1920, 1080, 30.0), // wider than 1280 -> excluded
            (1280, 720, 15.0),  // too slow (< 25 fps)
            (640, 480, 30.0),   // >= 25 fps
            (1280, 720, 30.0),  // >= 25 fps and larger than 640x480
            (1280, 720, 60.0),  // same size, faster fps
        ];
        assert_eq!(crate::camera::best_mode(modes), Some(4));
    }

    #[test]
    fn localized_camera_errors_use_existing_translations() {
        let _lock = crate::i18n::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::set(crate::i18n::Language::English);
        assert_eq!(
            localize_camera_error(Some("camera not found".to_owned())),
            "camera not found"
        );
        assert!(
            localize_camera_error(Some(
                "camera access was not granted; choose the camera again, or allow it in the system's privacy settings".to_owned()
            ))
            .contains("privacy settings")
        );
    }
}
