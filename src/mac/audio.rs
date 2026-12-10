//! Core Audio microphone and ScreenCaptureKit system/application audio capture.

use std::error::Error;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use std::sync::Mutex;

use super::ffi;
use crate::audio::{Device, InputKind, InputShared};
use crate::i18n::tr;

/// How often the capture loop checks for stop or stream-end notifications.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// How long without audio packets before the meter drops to silence.
const SILENCE_TIMEOUT_MS: u64 = 50;

/// Active input devices for `kind`.
///
/// ScreenCaptureKit captures the system mix or an application filter directly without selecting
/// a Core Audio output device by UID, so `System`, `SystemExcept`, and `Application` honestly
/// return an empty list.
pub fn list_devices(kind: InputKind) -> Vec<Device> {
    if !matches!(kind, InputKind::Microphone) {
        return Vec::new();
    }
    let mut devices = Vec::new();
    let ctx = (&mut devices as *mut Vec<Device>).cast::<c_void>();
    // SAFETY: `ctx` points to `devices` for the synchronous duration of `obs_mac_list_mic_devices`,
    // and `on_mic_device` only mutates it from the callbacks invoked before return.
    unsafe {
        ffi::obs_mac_list_mic_devices(ctx, on_mic_device);
    }
    devices
}

unsafe extern "C" fn on_mic_device(ctx: *mut c_void, uid: *const c_char, name: *const c_char) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() || uid.is_null() || name.is_null() {
            return;
        }
        // SAFETY: `ctx` is a valid `&mut Vec<Device>` passed into `obs_mac_list_mic_devices`, and
        // `uid` / `name` are valid NUL-terminated UTF-8 strings for the duration of this callback.
        unsafe {
            let devices = &mut *ctx.cast::<Vec<Device>>();
            let id = CStr::from_ptr(uid).to_string_lossy().into_owned();
            let name = CStr::from_ptr(name).to_string_lossy().into_owned();
            devices.push(Device { id, name });
        }
    }));
}

/// Shared state accessed from Swift audio callbacks while a stream is running.
struct AudioCallbackState {
    shared: *const InputShared,
    start: Instant,
    last_packet_ms: AtomicU64,
    ended: Mutex<Option<Option<String>>>,
}

// SAFETY: `shared` points to an `InputShared` (which is `Send + Sync`) whose borrow outlives
// `obs_mac_*_stop` and `Box::from_raw` in `capture`.
unsafe impl Send for AudioCallbackState {}
// SAFETY: all fields use atomic or mutex synchronization.
unsafe impl Sync for AudioCallbackState {}

enum AudioBackend {
    Mic,
    ScreenCapture,
}

struct AudioStreamGuard {
    backend: AudioBackend,
    handle: *mut c_void,
    ctx_ptr: *mut AudioCallbackState,
}

impl Drop for AudioStreamGuard {
    fn drop(&mut self) {
        // SAFETY: `stop` synchronously stops the native stream and drains/waits for all audio and
        // stream-ended callbacks to return before `destroy` releases the Swift handle and Rust
        // `ctx_ptr` is freed.
        unsafe {
            match self.backend {
                AudioBackend::Mic => {
                    ffi::obs_mac_mic_stop(self.handle);
                    ffi::obs_mac_mic_destroy(self.handle);
                }
                AudioBackend::ScreenCapture => {
                    ffi::obs_mac_sc_audio_stop(self.handle);
                    ffi::obs_mac_sc_audio_destroy(self.handle);
                }
            }
            drop(Box::from_raw(self.ctx_ptr));
        }
    }
}

unsafe extern "C" fn on_audio_samples(
    ctx: *mut c_void,
    interleaved_48k_stereo: *const f32,
    float_count: usize,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() || interleaved_48k_stereo.is_null() || float_count == 0 {
            return;
        }
        // SAFETY: `ctx` remains valid until `obs_mac_*_stop` returns and drains all callbacks;
        // `interleaved_48k_stereo` points to `float_count` readable `f32` elements for this call.
        unsafe {
            let state = &*ctx.cast::<AudioCallbackState>();
            let samples = std::slice::from_raw_parts(interleaved_48k_stereo, float_count);
            let has_signal = samples.iter().any(|&s| s != 0.0);
            if has_signal {
                let elapsed_ms = state.start.elapsed().as_millis() as u64;
                state.last_packet_ms.store(elapsed_ms, Ordering::Release);
            }
            (*state.shared).deliver(samples.to_vec());
        }
    }));
}

unsafe extern "C" fn on_audio_ended(ctx: *mut c_void, error_nullable: *const c_char) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        // SAFETY: `ctx` remains valid until `obs_mac_*_stop` returns; `error_nullable` is either null
        // or a valid NUL-terminated UTF-8 string for the duration of this callback.
        unsafe {
            let state = &*ctx.cast::<AudioCallbackState>();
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

/// Captures 48 kHz interleaved stereo `f32` audio for `kind` until `shared.stopped()` is true.
pub fn capture(
    kind: InputKind,
    device_id: Option<&str>,
    shared: &InputShared,
) -> Result<(), Box<dyn Error>> {
    let c_uid = match kind {
        InputKind::Microphone => device_id.map(CString::new).transpose()?,
        _ => None,
    };
    let state = Box::new(AudioCallbackState {
        shared: shared as *const InputShared,
        start: Instant::now(),
        last_packet_ms: AtomicU64::new(0),
        ended: Mutex::new(None),
    });
    let ctx_ptr = Box::into_raw(state);

    let mut err_ptr: *mut c_char = std::ptr::null_mut();
    let (backend, handle) = match kind {
        InputKind::Microphone => {
            let uid_ptr = c_uid.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
            // SAFETY: `ctx_ptr` is valid until freed below on failure or in `AudioStreamGuard::drop`;
            // `uid_ptr` is either null or valid NUL-terminated UTF-8; `err_ptr` receives a `strdup`
            // error string freed via `obs_mac_free_string`.
            let h = unsafe {
                ffi::obs_mac_mic_start(
                    uid_ptr,
                    ctx_ptr.cast::<c_void>(),
                    on_audio_samples,
                    on_audio_ended,
                    &mut err_ptr,
                )
            };
            (AudioBackend::Mic, h)
        }
        InputKind::System | InputKind::SystemExcept(_) | InputKind::Application(_) => {
            let (mode, target_pid) = match kind {
                InputKind::System => (0i32, 0u32),
                InputKind::SystemExcept(pid) => (1i32, pid),
                InputKind::Application(pid) => (2i32, pid),
                InputKind::Microphone => unreachable!(),
            };
            // SAFETY: `ctx_ptr` is valid until freed below on failure or in `AudioStreamGuard::drop`;
            // `err_ptr` receives a `strdup` error string freed via `obs_mac_free_string`.
            let h = unsafe {
                ffi::obs_mac_sc_audio_start(
                    mode,
                    target_pid,
                    ctx_ptr.cast::<c_void>(),
                    on_audio_samples,
                    on_audio_ended,
                    &mut err_ptr,
                )
            };
            (AudioBackend::ScreenCapture, h)
        }
    };

    if handle.is_null() {
        let message = take_ffi_error(err_ptr).unwrap_or_else(|| {
            tr!(
                "la entrada de audio dejó de enviar sonido",
                "the audio input stopped sending sound"
            )
            .to_owned()
        });
        // SAFETY: `obs_mac_*_start` failed and returned null, so no Swift handle or callbacks
        // retain `ctx_ptr`.
        unsafe {
            drop(Box::from_raw(ctx_ptr));
        }
        return Err(message.into());
    }

    let _guard = AudioStreamGuard {
        backend,
        handle,
        ctx_ptr,
    };

    while !shared.stopped() {
        thread::sleep(POLL_INTERVAL);
        if shared.stopped() {
            break;
        }
        // SAFETY: `ctx_ptr` is kept alive by `_guard` until after `obs_mac_*_stop` returns.
        let state = unsafe { &*ctx_ptr };
        if let Some(ended_err) = state.ended.lock().unwrap().take() {
            let why = ended_err.unwrap_or_else(|| {
                tr!(
                    "la entrada de audio dejó de enviar sonido",
                    "the audio input stopped sending sound"
                )
                .to_owned()
            });
            return Err(why.into());
        }
        let now_ms = state.start.elapsed().as_millis() as u64;
        let last_ms = state.last_packet_ms.load(Ordering::Acquire);
        if now_ms.saturating_sub(last_ms) >= SILENCE_TIMEOUT_MS {
            shared.silent();
        }
    }

    Ok(())
}

fn take_ffi_error(err_ptr: *mut c_char) -> Option<String> {
    if err_ptr.is_null() {
        return None;
    }
    // SAFETY: `err_ptr` was allocated by Swift (`strdup`) via `obsMacSetError` and is freed once
    // here with `obs_mac_free_string`.
    unsafe {
        let msg = CStr::from_ptr(err_ptr).to_string_lossy().into_owned();
        ffi::obs_mac_free_string(err_ptr);
        Some(msg)
    }
}

/// Normalizes planar (non-interleaved) mono or stereo `f32` channels into 2-channel interleaved
/// `f32` `[L0, R0, L1, R1, ...]` matching `InputShared::deliver`.
#[cfg(test)]
pub(crate) fn normalize_planar_to_interleaved_stereo(channels: &[&[f32]]) -> Vec<f32> {
    match channels {
        [] => Vec::new(),
        [mono] => mono.iter().flat_map(|&s| [s, s]).collect(),
        [left, right, ..] => {
            let frames = left.len().min(right.len());
            let mut out = Vec::with_capacity(frames * 2);
            for i in 0..frames {
                out.push(left[i]);
                out.push(right[i]);
            }
            out
        }
    }
}

/// Normalizes interleaved `f32` audio with `channel_count` channels (mono, stereo, or
/// multi-channel) into 2-channel interleaved stereo `f32`.
#[cfg(test)]
pub(crate) fn normalize_interleaved_to_stereo(samples: &[f32], channel_count: usize) -> Vec<f32> {
    if channel_count == 0 {
        return Vec::new();
    }
    let frames = samples.len() / channel_count;
    let mut out = Vec::with_capacity(frames * 2);
    if channel_count == 1 {
        for &s in &samples[..frames] {
            out.push(s);
            out.push(s);
        }
    } else {
        for frame in samples[..frames * channel_count].chunks_exact(channel_count) {
            out.push(frame[0]);
            out.push(frame[1]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_and_app_inputs_honestly_return_no_output_devices() {
        assert!(list_devices(InputKind::System).is_empty());
        assert!(list_devices(InputKind::SystemExcept(1234)).is_empty());
        assert!(list_devices(InputKind::Application(1234)).is_empty());
    }

    #[test]
    fn mic_device_enumeration_is_safe() {
        let devices = list_devices(InputKind::Microphone);
        for dev in devices {
            assert!(!dev.id.is_empty());
        }
    }

    #[test]
    fn planar_mono_and_stereo_normalize_to_interleaved_stereo() {
        assert_eq!(
            normalize_planar_to_interleaved_stereo(&[&[0.25, -0.5]]),
            vec![0.25, 0.25, -0.5, -0.5]
        );
        assert_eq!(
            normalize_planar_to_interleaved_stereo(&[&[0.1, 0.2, 0.3], &[-0.1, -0.2]]),
            vec![0.1, -0.1, 0.2, -0.2]
        );
        assert!(normalize_planar_to_interleaved_stereo(&[]).is_empty());
    }

    #[test]
    fn interleaved_mono_and_multichannel_normalize_to_stereo() {
        assert_eq!(
            normalize_interleaved_to_stereo(&[0.4, -0.6], 1),
            vec![0.4, 0.4, -0.6, -0.6]
        );
        assert_eq!(
            normalize_interleaved_to_stereo(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8], 4),
            vec![0.1, 0.2, 0.5, 0.6]
        );
        assert!(normalize_interleaved_to_stereo(&[0.1, 0.2], 0).is_empty());
    }

    fn run_native_resampler(
        sample_rate: f64,
        channels: u32,
        bits_per_channel: u32,
        is_float: bool,
        is_non_interleaved: bool,
        raw_bytes: &[u8],
        chunk_frames: usize,
    ) -> Vec<f32> {
        unsafe extern "C" fn collect(ctx: *mut c_void, ptr: *const f32, count: usize) {
            if ctx.is_null() || ptr.is_null() || count == 0 {
                return;
            }
            let out = unsafe { &mut *ctx.cast::<Vec<f32>>() };
            let slice = unsafe { std::slice::from_raw_parts(ptr, count) };
            out.extend_from_slice(slice);
        }

        let mut out = Vec::<f32>::new();
        let ok = unsafe {
            ffi::obs_mac_test_resample_run(
                sample_rate,
                channels,
                bits_per_channel,
                is_float,
                is_non_interleaved,
                raw_bytes.as_ptr(),
                raw_bytes.len(),
                chunk_frames,
                (&raw mut out).cast::<c_void>(),
                collect,
            )
        };
        assert!(ok, "obs_mac_test_resample_run failed");
        out
    }

    #[test]
    fn stereo_resampler_44100_to_48000_preserves_continuity_across_buffers() {
        // 10 buffers * 441 frames = 4410 frames (0.10 s) at 44.1 kHz stereo F32 -> ~4800 frames at 48 kHz.
        let frames = 4410usize;
        let freq = 440.0f32;
        let mut raw = Vec::with_capacity(frames * 8);
        for i in 0..frames {
            let s = (i as f32 * freq * std::f32::consts::TAU / 44_100.0).sin() * 0.5;
            raw.extend_from_slice(&s.to_le_bytes());
            raw.extend_from_slice(&(-s).to_le_bytes());
        }

        let out = run_native_resampler(44_100.0, 2, 32, true, false, &raw, 441);
        assert_eq!(out.len() % 2, 0);
        let out_frames = out.len() / 2;
        assert!(
            (4700..=4850).contains(&out_frames),
            "expected ~4800 resampled frames, got {out_frames}"
        );

        // Verify no NaN/Inf and smooth frame-to-frame step across buffer boundaries (no clicks).
        let max_step = 2.0 * std::f32::consts::PI * freq / 48_000.0 + 0.08;
        let mut prev_l = out[0];
        for pair in out.as_chunks::<2>().0.iter().skip(1) {
            assert!(pair[0].is_finite() && pair[1].is_finite());
            assert!(
                (pair[0] + pair[1]).abs() < 1e-4,
                "L/R phase inverted check failed"
            );
            let diff = (pair[0] - prev_l).abs();
            assert!(
                diff < max_step,
                "discontinuity/click detected: diff={diff} > {max_step}"
            );
            prev_l = pair[0];
        }
    }

    #[test]
    fn stereo_resampler_48k_passthrough_and_other_rates_and_pcm_formats() {
        // 1. 48 kHz F32 stereo passthrough (exact equality)
        let mut f32_48k = Vec::new();
        let mut raw_f32 = Vec::new();
        for i in 0..256 {
            let l = ((i as f32) / 256.0) - 0.5;
            let r = 0.25 - ((i as f32) / 512.0);
            f32_48k.push(l);
            f32_48k.push(r);
            raw_f32.extend_from_slice(&l.to_le_bytes());
            raw_f32.extend_from_slice(&r.to_le_bytes());
        }
        let passthrough = run_native_resampler(48_000.0, 2, 32, true, false, &raw_f32, 64);
        assert_eq!(passthrough, f32_48k);

        // 2. 96 kHz -> 48 kHz downsampling and 16 kHz -> 48 kHz upsampling (0.10 s each)
        let raw_96k = vec![0u8; 9600 * 8];
        let out_96k = run_native_resampler(96_000.0, 2, 32, true, false, &raw_96k, 960);
        assert!(
            out_96k.iter().all(|&s| s == 0.0),
            "silence must remain silent"
        );
        assert!((4700..=4850).contains(&(out_96k.len() / 2)));

        let raw_16k = vec![0u8; 1600 * 8];
        let out_16k = run_native_resampler(16_000.0, 2, 32, true, false, &raw_16k, 160);
        assert!(
            out_16k.iter().all(|&s| s == 0.0),
            "silence must remain silent"
        );
        assert!((4700..=4850).contains(&(out_16k.len() / 2)));

        // 3. Non-interleaved planar mono S16LE -> stereo F32
        let s16_mono: Vec<i16> = vec![16384, -16384, 0, 8192];
        let mut raw_s16 = Vec::new();
        for s in s16_mono {
            raw_s16.extend_from_slice(&s.to_le_bytes());
        }
        let out_s16 = run_native_resampler(48_000.0, 1, 16, false, true, &raw_s16, 2);
        assert_eq!(out_s16.len(), 8);
        assert!((out_s16[0] - 0.5).abs() < 1e-4 && (out_s16[1] - 0.5).abs() < 1e-4);
        assert!((out_s16[2] + 0.5).abs() < 1e-4 && (out_s16[3] + 0.5).abs() < 1e-4);

        // 4. Signed 24-bit packed LE stereo -> F32
        let val_pos: i32 = 4_194_304; // +0.5
        let val_neg: i32 = -4_194_304; // -0.5
        let mut raw_s24 = Vec::new();
        for _ in 0..4 {
            raw_s24.extend_from_slice(&val_pos.to_le_bytes()[..3]);
            raw_s24.extend_from_slice(&val_neg.to_le_bytes()[..3]);
        }
        let out_s24 = run_native_resampler(48_000.0, 2, 24, false, false, &raw_s24, 4);
        assert_eq!(out_s24.len(), 8);
        assert!((out_s24[0] - 0.5).abs() < 1e-4 && (out_s24[1] + 0.5).abs() < 1e-4);

        // 5. Signed 32-bit LE non-interleaved stereo -> F32
        let mut raw_s32 = Vec::new();
        for _ in 0..4 {
            raw_s32.extend_from_slice(&(1_073_741_824i32).to_le_bytes());
        }
        for _ in 0..4 {
            raw_s32.extend_from_slice(&(-1_073_741_824i32).to_le_bytes());
        }
        let out_s32 = run_native_resampler(48_000.0, 2, 32, false, true, &raw_s32, 4);
        assert_eq!(out_s32.len(), 8);
        assert!((out_s32[0] - 0.5).abs() < 1e-4 && (out_s32[1] + 0.5).abs() < 1e-4);
    }
}
