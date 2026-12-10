//! VideoToolbox H.264 + AudioToolbox AAC encoder producing constant-frame-rate MP4.

use std::collections::VecDeque;
use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::ffi::{
    obs_mac_aac_create, obs_mac_aac_destroy, obs_mac_aac_encode_s16, obs_mac_aac_flush,
    obs_mac_free_bytes, obs_mac_free_string, obs_mac_vt_create, obs_mac_vt_destroy,
    obs_mac_vt_encode_bgra, obs_mac_vt_flush, obs_mac_vt_repeat_last,
};
use super::mp4_muxer::{MediaFormat, Mp4};
use crate::audio::{CHANNELS, SAMPLE_RATE};
use crate::camera::{self, PixelRect, Place};
use crate::capture::{Placement, placement};
use crate::i18n::tr;
use crate::media::{self, Clock, Packet, TICKS_PER_SECOND};

pub type Outputs = media::Outputs<Mp4>;
pub type PendingFile = media::PendingFile<Mp4>;

/// Maximum frames queued or in-flight inside VideoToolbox before frames are dropped as lagged.
const VT_MAX_IN_FLIGHT: usize = 8;
/// Maximum queued PCM blocks before oldest blocks are dropped on backpressure.
const AUDIO_QUEUE_CAP: usize = 64;
/// Maximum pooled scratch BGRA buffers for producer -> VideoToolbox transfer.
const SCRATCH_POOL_MAX: usize = 4;
/// How long stopping waits for the encoder threads.
const STOP_WAIT: Duration = Duration::from_secs(10);
/// Default AAC-LC bitrate (192 kbps).
const AAC_BITRATE: u32 = 192_000;

pub struct EncoderSettings {
    pub origin: Option<(u32, u32)>,
    pub input: (u32, u32),
    pub output: (u32, u32),
    pub fps: u32,
    pub bitrate: u32,
    pub audio: bool,
    pub overlay: Option<Place>,
}

pub struct FrameRef<'a> {
    pub data: &'a [u8],
    pub size: (u32, u32),
    pub stride: usize,
}

struct CanvasOverlay {
    rect: PixelRect,
    picture: Vec<u8>,
    under: Vec<u8>,
    saved: bool,
}

impl CanvasOverlay {
    fn save_under(&mut self, canvas: &[u8], canvas_w: u32) {
        copy_rect_from_canvas(canvas, canvas_w, self.rect, &mut self.under);
        self.saved = true;
    }

    fn restore_under(&self, canvas: &mut [u8], canvas_w: u32) {
        if self.saved {
            paste_rect_to_canvas(canvas, canvas_w, self.rect, &self.under);
        }
    }
}

struct CanvasState {
    pixels: Vec<u8>,
    overlay: Option<CanvasOverlay>,
    generation: u64,
    dirty: bool,
    published: Option<(u64, Arc<Vec<u8>>)>,
}

struct VideoFrameJob {
    pts_100ns: i64,
    dur_100ns: i64,
    force_key: bool,
    generation: u64,
    bgra: Arc<Vec<u8>>,
}

#[derive(Default)]
struct VideoQueueState {
    jobs: VecDeque<VideoFrameJob>,
    closed: bool,
}

#[derive(Default)]
struct AudioQueueState {
    blocks: VecDeque<Vec<u8>>,
    closed: bool,
}

struct VtCallbackCtx {
    output: Arc<Mutex<Outputs>>,
    avcc: Mutex<Option<Vec<u8>>>,
    out_size: (u32, u32),
    in_flight: Arc<AtomicUsize>,
}

struct AacCallbackCtx {
    output: Arc<Mutex<Outputs>>,
}

struct VtSession {
    handle: *mut c_void,
    ctx: *mut VtCallbackCtx,
}

// SAFETY: `VtSession` owns the opaque VideoToolbox handle and callback context and is moved to
// and exclusively operated from the dedicated `"video-encoder"` thread until destroyed.
unsafe impl Send for VtSession {}

impl Drop for VtSession {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: `self.handle` was returned by `obs_mac_vt_create`; `obs_mac_vt_destroy`
            // synchronously completes and invalidates the VTCompressionSession before returning.
            unsafe { obs_mac_vt_destroy(self.handle) };
            self.handle = std::ptr::null_mut();
        }
        if !self.ctx.is_null() {
            // SAFETY: `obs_mac_vt_destroy` has invalidated the session, so no further callbacks can
            // dereference `self.ctx`; it was allocated via `Box::into_raw`.
            drop(unsafe { Box::from_raw(self.ctx) });
            self.ctx = std::ptr::null_mut();
        }
    }
}

struct AacSession {
    handle: *mut c_void,
    ctx: *mut AacCallbackCtx,
}

// SAFETY: `AacSession` owns the opaque AudioConverter handle and callback context and is moved to
// and exclusively operated from the dedicated `"audio-encoder"` thread until destroyed.
unsafe impl Send for AacSession {}

impl Drop for AacSession {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: `self.handle` was returned by `obs_mac_aac_create` and is destroyed once.
            unsafe { obs_mac_aac_destroy(self.handle) };
            self.handle = std::ptr::null_mut();
        }
        if !self.ctx.is_null() {
            // SAFETY: `obs_mac_aac_destroy` has disposed the AudioConverter; `self.ctx` was
            // allocated via `Box::into_raw`.
            drop(unsafe { Box::from_raw(self.ctx) });
            self.ctx = std::ptr::null_mut();
        }
    }
}

struct Inner {
    canvas: Mutex<CanvasState>,
    ready: AtomicBool,
    clock: Arc<Clock>,
    encoded: AtomicU64,
    lagged: AtomicU64,
    in_flight: Arc<AtomicUsize>,
    stop: AtomicBool,
    fps: u64,
    origin: Option<(u32, u32)>,
    input: (u32, u32),
    video_queue: Mutex<VideoQueueState>,
    video_cv: Condvar,
    audio_queue: Mutex<AudioQueueState>,
    audio_cv: Condvar,
    scratch_pool: Mutex<Vec<Vec<u8>>>,
    output: Arc<Mutex<Outputs>>,
}

pub struct Encoder {
    inner: Arc<Inner>,
    threads: Vec<JoinHandle<()>>,
    input: (u32, u32),
    audio_enabled: bool,
    overlay: Mutex<Option<Place>>,
    encoder_name: String,
}

impl Encoder {
    pub fn new(
        s: EncoderSettings,
        clock: Arc<Clock>,
        started: Arc<AtomicBool>,
        outputs: Arc<Mutex<Outputs>>,
    ) -> Result<Self, String> {
        let fps = s.fps.max(1);
        let input = (s.input.0.max(2) & !1, s.input.1.max(2) & !1);
        let output = (s.output.0.max(2) & !1, s.output.1.max(2) & !1);
        let in_flight = Arc::new(AtomicUsize::new(0));

        let (vt, encoder_name) = create_vt_session(
            input, output, fps, s.bitrate, &outputs, &in_flight,
        )
        .map_err(|e| {
            tr!(
                "no se pudo iniciar el codificador H.264: {}",
                "could not start the H.264 encoder: {}",
                e
            )
        })?;

        let aac = if s.audio {
            let (aac_session, asc) = create_aac_session(AAC_BITRATE, &outputs)?;
            outputs
                .lock()
                .unwrap()
                .set_audio_format(Some(MediaFormat::Audio {
                    sample_rate: SAMPLE_RATE,
                    channels: CHANNELS as u16,
                    asc,
                }));
            Some(aac_session)
        } else {
            outputs.lock().unwrap().set_audio_format(None);
            None
        };

        let canvas_bytes = input.0 as usize * input.1 as usize * 4;
        let inner = Arc::new(Inner {
            canvas: Mutex::new(CanvasState {
                pixels: vec![0u8; canvas_bytes],
                overlay: None,
                generation: 0,
                dirty: false,
                published: None,
            }),
            ready: AtomicBool::new(false),
            clock: clock.clone(),
            encoded: AtomicU64::new(0),
            lagged: AtomicU64::new(0),
            in_flight,
            stop: AtomicBool::new(false),
            fps: u64::from(fps),
            origin: s.origin,
            input,
            video_queue: Mutex::new(VideoQueueState::default()),
            video_cv: Condvar::new(),
            audio_queue: Mutex::new(AudioQueueState::default()),
            audio_cv: Condvar::new(),
            scratch_pool: Mutex::new(Vec::new()),
            output: outputs,
        });

        let mut threads: Vec<JoinHandle<()>> = Vec::new();
        let spawn =
            |threads: &mut Vec<JoinHandle<()>>, name: &str, work: Box<dyn FnOnce() + Send>| {
                match thread::Builder::new().name(name.into()).spawn(work) {
                    Ok(t) => {
                        threads.push(t);
                        Ok(())
                    }
                    Err(e) => {
                        inner.stop.store(true, Ordering::Release);
                        inner.video_queue.lock().unwrap().closed = true;
                        inner.video_cv.notify_all();
                        inner.audio_queue.lock().unwrap().closed = true;
                        inner.audio_cv.notify_all();
                        for t in threads.drain(..) {
                            let _ = t.join();
                        }
                        Err(e.to_string())
                    }
                }
            };

        spawn(
            &mut threads,
            "video-encoder",
            Box::new({
                let inner = inner.clone();
                move || encode_video(&inner, vt)
            }),
        )?;

        if let Some(aac) = aac {
            spawn(
                &mut threads,
                "audio-encoder",
                Box::new({
                    let inner = inner.clone();
                    move || encode_audio(&inner, aac)
                }),
            )?;
        }

        // Start clock right before launching the producer thread so initialization overhead is not counted as lag.
        inner.clock.restart();
        started.store(true, Ordering::Release);

        spawn(
            &mut threads,
            "video-frames",
            Box::new({
                let inner = inner.clone();
                move || produce_frames(&inner)
            }),
        )?;

        Ok(Self {
            inner,
            threads,
            input,
            audio_enabled: s.audio,
            overlay: Mutex::new(s.overlay),
            encoder_name,
        })
    }

    pub fn name(&self) -> &str {
        &self.encoder_name
    }

    pub fn push_frame(&self, frame: &FrameRef<'_>) {
        if frame.size.0 == 0 || frame.size.1 == 0 || frame.stride < frame.size.0 as usize * 4 {
            return;
        }
        let needed = (frame.size.1 as usize - 1)
            .saturating_mul(frame.stride)
            .saturating_add(frame.size.0 as usize * 4);
        if frame.data.len() < needed {
            return;
        }

        let mut canvas = self.inner.canvas.lock().unwrap();
        let placement_mode = placement(frame.size, self.input, self.inner.origin);
        match placement_mode {
            Placement::Copy => {
                let row_bytes = self.input.0 as usize * 4;
                for y in 0..self.input.1 as usize {
                    let src_start = y * frame.stride;
                    let dst_start = y * row_bytes;
                    canvas.pixels[dst_start..dst_start + row_bytes]
                        .copy_from_slice(&frame.data[src_start..src_start + row_bytes]);
                }
            }
            Placement::Crop((ox, oy)) => {
                let (cw, ch) = (self.input.0 as usize, self.input.1 as usize);
                let (sw, sh) = (frame.size.0 as usize, frame.size.1 as usize);
                let copy_w = sw.saturating_sub(ox as usize).min(cw);
                let copy_h = sh.saturating_sub(oy as usize).min(ch);
                if copy_w < cw || copy_h < ch {
                    fill_black_bgra(&mut canvas.pixels);
                }
                if copy_w > 0 && copy_h > 0 {
                    for y in 0..copy_h {
                        let src_start = (oy as usize + y) * frame.stride + ox as usize * 4;
                        let dst_start = y * cw * 4;
                        canvas.pixels[dst_start..dst_start + copy_w * 4]
                            .copy_from_slice(&frame.data[src_start..src_start + copy_w * 4]);
                    }
                }
            }
            Placement::Scale => {
                let (left, top, fw, fh) = fit(frame.size, self.input);
                if (left, top, fw, fh) != (0, 0, self.input.0, self.input.1) {
                    fill_black_bgra(&mut canvas.pixels);
                }
                scale_bgra_bilinear(
                    frame.data,
                    frame.size,
                    frame.stride,
                    &mut canvas.pixels,
                    self.input,
                    (left, top, fw, fh),
                );
            }
        }

        let canvas_w = self.input.0;
        let CanvasState {
            pixels,
            overlay,
            generation,
            dirty,
            ..
        } = &mut *canvas;
        if let Some(ov) = overlay.as_mut() {
            ov.save_under(pixels, canvas_w);
            paste_rect_to_canvas(pixels, canvas_w, ov.rect, &ov.picture);
        }
        *generation = generation.wrapping_add(1).max(1);
        *dirty = true;
        drop(canvas);

        self.inner.ready.store(true, Ordering::Release);
    }

    pub fn overlay_rect(&self, camera: (u32, u32)) -> Option<PixelRect> {
        self.overlay
            .lock()
            .unwrap()
            .map(|place| camera::overlay_rect(self.input, camera, place))
    }

    pub fn set_overlay_place(&self, place: Place) {
        if let Some(current) = self.overlay.lock().unwrap().as_mut() {
            *current = place;
        }
    }

    pub fn clear_overlay(&self) {
        let mut canvas = self.inner.canvas.lock().unwrap();
        let CanvasState {
            pixels,
            overlay,
            generation,
            dirty,
            ..
        } = &mut *canvas;
        if let Some(old) = overlay.take() {
            old.restore_under(pixels, self.input.0);
            if old.saved {
                *generation = generation.wrapping_add(1).max(1);
                *dirty = true;
            }
        }
    }

    pub fn push_overlay(&self, rect: PixelRect, pixels: &[u8]) {
        let expected = rect.2 as usize * rect.3 as usize * 4;
        if rect.2 == 0 || rect.3 == 0 || pixels.len() < expected {
            return;
        }
        if rect.0 + rect.2 > self.input.0 || rect.1 + rect.3 > self.input.1 {
            return;
        }
        let ready = self.inner.ready.load(Ordering::Acquire);
        let mut canvas = self.inner.canvas.lock().unwrap();
        let canvas_w = self.input.0;
        let CanvasState {
            pixels: canvas_pixels,
            overlay,
            generation,
            dirty,
            ..
        } = &mut *canvas;
        update_overlay(
            canvas_pixels,
            canvas_w,
            ready,
            overlay,
            rect,
            &pixels[..expected],
        );
        if ready {
            *generation = generation.wrapping_add(1).max(1);
            *dirty = true;
        }
    }

    pub fn push_audio(&self, pcm: Vec<u8>) {
        if !self.audio_enabled || pcm.is_empty() {
            return;
        }
        let mut queue = self.inner.audio_queue.lock().unwrap();
        if queue.closed {
            return;
        }
        if queue.blocks.len() >= AUDIO_QUEUE_CAP {
            queue.blocks.pop_front();
        }
        queue.blocks.push_back(pcm);
        self.inner.audio_cv.notify_one();
    }

    pub fn stats(&self) -> (u64, u64) {
        (
            self.inner.encoded.load(Ordering::Relaxed),
            self.inner.lagged.load(Ordering::Relaxed),
        )
    }

    pub fn finish(mut self) -> Option<PendingFile> {
        self.stop_threads();
        self.inner
            .output
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take_file()
    }

    fn stop_threads(&mut self) {
        self.inner.stop.store(true, Ordering::Release);
        {
            let mut vq = self
                .inner
                .video_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            vq.closed = true;
            self.inner.video_cv.notify_all();
        }
        {
            let mut aq = self
                .inner
                .audio_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            aq.closed = true;
            self.inner.audio_cv.notify_all();
        }

        let deadline = Instant::now() + STOP_WAIT;
        while self.threads.iter().any(|t| !t.is_finished()) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let mut unfinished = 0usize;
        for t in self.threads.drain(..) {
            if t.is_finished() {
                let _ = t.join();
            } else {
                // SAFETY: `VtSession` and `AacSession` (along with their raw `VtCallbackCtx` and
                // `AacCallbackCtx` pointers) are moved into and owned exclusively by the
                // `"video-encoder"` and `"audio-encoder"` threads. Therefore dropping an unfinished
                // `JoinHandle` after timeout never frees a callback context while its native
                // encoder session is still alive on that thread; the thread owns cleanup on exit.
                unfinished += 1;
            }
        }
        if unfinished > 0 {
            self.inner
                .output
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record_error(format!(
                    "{unfinished} encoder thread(s) did not finish within {}s shutdown timeout",
                    STOP_WAIT.as_secs()
                ));
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        if !self.threads.is_empty() {
            self.stop_threads();
            if let Some(file) = self
                .inner
                .output
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take_file()
            {
                let _ = file.finish();
            }
        }
    }
}

fn update_overlay(
    canvas_pixels: &mut [u8],
    canvas_w: u32,
    ready: bool,
    overlay: &mut Option<CanvasOverlay>,
    rect: PixelRect,
    pixels: &[u8],
) {
    if overlay.as_ref().is_none_or(|o| o.rect != rect) {
        if let Some(old) = overlay.take() {
            old.restore_under(canvas_pixels, canvas_w);
        }
        let mut new_ov = CanvasOverlay {
            rect,
            picture: pixels.to_vec(),
            under: vec![0u8; pixels.len()],
            saved: false,
        };
        if ready {
            new_ov.save_under(canvas_pixels, canvas_w);
        }
        *overlay = Some(new_ov);
    } else if let Some(ov) = overlay.as_mut() {
        ov.picture.copy_from_slice(pixels);
    }

    if ready && let Some(ov) = overlay.as_ref() {
        paste_rect_to_canvas(canvas_pixels, canvas_w, ov.rect, &ov.picture);
    }
}

fn copy_rect_from_canvas(canvas: &[u8], canvas_w: u32, rect: PixelRect, dst: &mut [u8]) {
    let (x, y, w, h) = (
        rect.0 as usize,
        rect.1 as usize,
        rect.2 as usize,
        rect.3 as usize,
    );
    let stride = canvas_w as usize * 4;
    let row_bytes = w * 4;
    for row in 0..h {
        let src_start = (y + row) * stride + x * 4;
        let dst_start = row * row_bytes;
        if let (Some(src_slice), Some(dst_slice)) = (
            canvas.get(src_start..src_start + row_bytes),
            dst.get_mut(dst_start..dst_start + row_bytes),
        ) {
            dst_slice.copy_from_slice(src_slice);
        }
    }
}

fn paste_rect_to_canvas(canvas: &mut [u8], canvas_w: u32, rect: PixelRect, src: &[u8]) {
    let (x, y, w, h) = (
        rect.0 as usize,
        rect.1 as usize,
        rect.2 as usize,
        rect.3 as usize,
    );
    let stride = canvas_w as usize * 4;
    let row_bytes = w * 4;
    for row in 0..h {
        let dst_start = (y + row) * stride + x * 4;
        let src_start = row * row_bytes;
        if let (Some(dst_slice), Some(src_slice)) = (
            canvas.get_mut(dst_start..dst_start + row_bytes),
            src.get(src_start..src_start + row_bytes),
        ) {
            dst_slice.copy_from_slice(src_slice);
        }
    }
}

fn fill_black_bgra(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[0, 0, 0, 255]);
    }
}

/// Computes centered fit `(left, top, width, height)` without upscaling, matching `win/encoder.rs`.
fn fit((w, h): (u32, u32), (cw, ch): (u32, u32)) -> PixelRect {
    let (w, h, cw, ch) = (
        u64::from(w.max(1)),
        u64::from(h.max(1)),
        u64::from(cw),
        u64::from(ch),
    );
    let (fw, fh) = if w <= cw && h <= ch {
        (w, h)
    } else if cw * h <= ch * w {
        (cw, (h * cw / w).max(1))
    } else {
        ((w * ch / h).max(1), ch)
    };
    let (left, top) = ((cw - fw) / 2, (ch - fh) / 2);
    (left as u32, top as u32, fw as u32, fh as u32)
}

fn scale_bgra_bilinear(
    src: &[u8],
    (sw, sh): (u32, u32),
    src_stride: usize,
    dst: &mut [u8],
    (cw, _ch): (u32, u32),
    (left, top, dw, dh): PixelRect,
) {
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    let dst_stride = cw as usize * 4;
    if dw == 0 || dh == 0 || sw == 0 || sh == 0 {
        return;
    }
    let fx = sw as f32 / dw as f32;
    let fy = sh as f32 / dh as f32;
    for y in 0..dh {
        let sy = ((y as f32 + 0.5) * fy - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy as usize;
        let ty = sy.fract();
        let y1 = (y0 + 1).min(sh - 1);
        let row0 = &src[y0 * src_stride..];
        let row1 = &src[y1 * src_stride..];
        let dst_row = &mut dst[(top as usize + y) * dst_stride + left as usize * 4..];
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * fx - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx as usize;
            let tx = sx.fract();
            let x1 = (x0 + 1).min(sw - 1);
            let i00 = x0 * 4;
            let i10 = x1 * 4;
            let di = x * 4;
            for c in 0..3 {
                let p00 = row0[i00 + c] as f32;
                let p10 = row0[i10 + c] as f32;
                let p01 = row1[i00 + c] as f32;
                let p11 = row1[i10 + c] as f32;
                let top_v = p00 + (p10 - p00) * tx;
                let bot_v = p01 + (p11 - p01) * tx;
                dst_row[di + c] = (top_v + (bot_v - top_v) * ty).round() as u8;
            }
            dst_row[di + 3] = 255;
        }
    }
}

fn produce_frames(inner: &Inner) {
    let fps = inner.fps;
    let frame_bytes = inner.input.0 as usize * inner.input.1 as usize * 4;
    let mut n = 0u64;
    let mut synced_first = false;

    while !inner.stop.load(Ordering::Acquire) {
        if !inner.ready.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(2));
            continue;
        }

        let now = inner.clock.elapsed();
        let current = (now.as_nanos() * u128::from(fps) / 1_000_000_000) as u64;
        if !synced_first {
            n = current;
            synced_first = true;
        }

        let due = Duration::from_nanos(n * 1_000_000_000 / fps);
        if now < due {
            thread::sleep(
                due.saturating_sub(now)
                    .clamp(Duration::from_millis(1), Duration::from_millis(5)),
            );
            continue;
        }

        if current > n + 1 {
            inner.lagged.fetch_add(current - n, Ordering::Relaxed);
            n = current;
        }

        if inner.in_flight.load(Ordering::Acquire) >= VT_MAX_IN_FLIGHT {
            inner.lagged.fetch_add(1, Ordering::Relaxed);
            n += 1;
            continue;
        }

        let (generation, bgra) = {
            let mut canvas = inner.canvas.lock().unwrap();
            if !canvas.dirty
                && let Some((published_gen, ref arc)) = canvas.published
            {
                (published_gen, arc.clone())
            } else {
                let mut buf = canvas
                    .published
                    .take()
                    .and_then(|(_, old_arc)| Arc::try_unwrap(old_arc).ok())
                    .or_else(|| inner.scratch_pool.lock().unwrap().pop())
                    .unwrap_or_else(|| vec![0u8; frame_bytes]);
                if buf.len() != frame_bytes {
                    buf.resize(frame_bytes, 0);
                }
                buf.copy_from_slice(&canvas.pixels);
                let g = canvas.generation.max(1);
                let arc = Arc::new(buf);
                canvas.published = Some((g, arc.clone()));
                canvas.dirty = false;
                (g, arc)
            }
        };

        let force_key = inner.output.lock().unwrap().take_keyframe_request();
        let pts_100ns = n as i64 * TICKS_PER_SECOND / fps as i64;
        let dur_100ns = TICKS_PER_SECOND / fps as i64;

        inner.in_flight.fetch_add(1, Ordering::AcqRel);
        {
            let mut vq = inner.video_queue.lock().unwrap();
            if vq.closed {
                saturating_sub_atomic(&inner.in_flight);
                break;
            }
            vq.jobs.push_back(VideoFrameJob {
                pts_100ns,
                dur_100ns,
                force_key,
                generation,
                bgra,
            });
            inner.video_cv.notify_one();
        }

        n += 1;
    }
}

fn encode_video(inner: &Inner, vt: VtSession) {
    let stride = inner.input.0 as usize * 4;
    let mut last_gen: u64 = 0;
    loop {
        let job = {
            let mut vq = inner.video_queue.lock().unwrap();
            while vq.jobs.is_empty() && !vq.closed {
                vq = inner.video_cv.wait(vq).unwrap();
            }
            vq.jobs.pop_front()
        };
        let Some(job) = job else { break };

        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        let ok = if job.generation == last_gen && last_gen != 0 {
            // SAFETY: `vt.handle` is a valid VideoToolbox handle owned exclusively by this thread,
            // and `obs_mac_vt_encode_bgra` already succeeded for `last_gen`.
            unsafe {
                obs_mac_vt_repeat_last(
                    vt.handle,
                    job.pts_100ns,
                    job.dur_100ns,
                    job.force_key,
                    &mut err_ptr,
                )
            }
        } else {
            // SAFETY: `vt.handle` is a valid VideoToolbox handle owned exclusively by this thread,
            // and `job.bgra` has `input.1 * stride` valid bytes.
            let encoded_ok = unsafe {
                obs_mac_vt_encode_bgra(
                    vt.handle,
                    job.bgra.as_ptr(),
                    stride,
                    job.pts_100ns,
                    job.dur_100ns,
                    job.force_key,
                    &mut err_ptr,
                )
            };
            if encoded_ok {
                last_gen = job.generation;
            }
            encoded_ok
        };

        if let Ok(reclaimed) = Arc::try_unwrap(job.bgra) {
            let mut pool = inner.scratch_pool.lock().unwrap();
            if pool.len() < SCRATCH_POOL_MAX {
                pool.push(reclaimed);
            }
        }

        if !ok {
            saturating_sub_atomic(&inner.in_flight);
            let msg = unsafe { take_c_string(err_ptr) }
                .unwrap_or_else(|| "VideoToolbox encode failed".to_owned());
            inner.output.lock().unwrap().record_error(msg);
            break;
        }
        inner.encoded.fetch_add(1, Ordering::Relaxed);
    }

    let mut err_ptr: *mut c_char = std::ptr::null_mut();
    // SAFETY: `vt.handle` is still valid and exclusively owned by this thread.
    let flushed = unsafe { obs_mac_vt_flush(vt.handle, &mut err_ptr) };
    if !flushed {
        let msg = unsafe { take_c_string(err_ptr) }
            .unwrap_or_else(|| "VideoToolbox flush failed".to_owned());
        inner.output.lock().unwrap().record_error(msg);
    }
    drop(vt);
}

fn encode_audio(inner: &Inner, aac: AacSession) {
    loop {
        let pcm = {
            let mut aq = inner.audio_queue.lock().unwrap();
            while aq.blocks.is_empty() && !aq.closed {
                aq = inner.audio_cv.wait(aq).unwrap();
            }
            aq.blocks.pop_front()
        };
        let Some(pcm) = pcm else { break };

        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        // SAFETY: `aac.handle` is a valid AudioToolbox handle owned exclusively by this thread.
        let ok =
            unsafe { obs_mac_aac_encode_s16(aac.handle, pcm.as_ptr(), pcm.len(), &mut err_ptr) };
        if !ok {
            let msg = unsafe { take_c_string(err_ptr) }
                .unwrap_or_else(|| "AudioToolbox AAC encode failed".to_owned());
            inner.output.lock().unwrap().record_error(msg);
            break;
        }
    }

    let mut err_ptr: *mut c_char = std::ptr::null_mut();
    // SAFETY: `aac.handle` is still valid and exclusively owned by this thread.
    let flushed = unsafe { obs_mac_aac_flush(aac.handle, &mut err_ptr) };
    if !flushed {
        let msg = unsafe { take_c_string(err_ptr) }
            .unwrap_or_else(|| "AudioToolbox AAC flush failed".to_owned());
        inner.output.lock().unwrap().record_error(msg);
    }
    drop(aac);
}

fn create_vt_session(
    input: (u32, u32),
    output: (u32, u32),
    fps: u32,
    bitrate: u32,
    outputs: &Arc<Mutex<Outputs>>,
    in_flight: &Arc<AtomicUsize>,
) -> Result<(VtSession, String), String> {
    let ctx = Box::into_raw(Box::new(VtCallbackCtx {
        output: outputs.clone(),
        avcc: Mutex::new(None),
        out_size: output,
        in_flight: in_flight.clone(),
    }));
    let mut name_ptr: *mut c_char = std::ptr::null_mut();
    let mut err_ptr: *mut c_char = std::ptr::null_mut();
    // SAFETY: `ctx` is a valid heap pointer that remains alive until `VtSession::drop` after
    // `obs_mac_vt_destroy`; `vt_packet_cb` matches `ObsMacVideoPacketCb`.
    let handle = unsafe {
        obs_mac_vt_create(
            input.0,
            input.1,
            output.0,
            output.1,
            fps,
            bitrate,
            ctx.cast(),
            vt_packet_cb,
            &mut name_ptr,
            &mut err_ptr,
        )
    };
    let name = unsafe { take_c_string(name_ptr) };
    let err = unsafe { take_c_string(err_ptr) };
    if handle.is_null() {
        // SAFETY: `obs_mac_vt_create` failed so no callback will ever run with `ctx`.
        drop(unsafe { Box::from_raw(ctx) });
        return Err(err.unwrap_or_else(|| "VideoToolbox session creation failed".to_owned()));
    }
    Ok((
        VtSession { handle, ctx },
        name.unwrap_or_else(|| "VideoToolbox H.264".to_owned()),
    ))
}

fn create_aac_session(
    bitrate: u32,
    outputs: &Arc<Mutex<Outputs>>,
) -> Result<(AacSession, Vec<u8>), String> {
    let ctx = Box::into_raw(Box::new(AacCallbackCtx {
        output: outputs.clone(),
    }));
    let mut cookie_ptr: *mut u8 = std::ptr::null_mut();
    let mut cookie_len: usize = 0;
    let mut err_ptr: *mut c_char = std::ptr::null_mut();
    // SAFETY: `ctx` remains valid until `AacSession::drop` after `obs_mac_aac_destroy`.
    let handle = unsafe {
        obs_mac_aac_create(
            bitrate,
            ctx.cast(),
            aac_packet_cb,
            &mut cookie_ptr,
            &mut cookie_len,
            &mut err_ptr,
        )
    };
    let asc = unsafe { take_c_bytes(cookie_ptr, cookie_len) }.unwrap_or_else(|| vec![0x11, 0x90]);
    let err = unsafe { take_c_string(err_ptr) };
    if handle.is_null() {
        // SAFETY: `obs_mac_aac_create` failed so no callback can run with `ctx`.
        drop(unsafe { Box::from_raw(ctx) });
        return Err(err.unwrap_or_else(|| "AudioToolbox AAC creation failed".to_owned()));
    }
    Ok((AacSession { handle, ctx }, asc))
}

unsafe extern "C" fn vt_packet_cb(
    ctx: *mut c_void,
    data: *const u8,
    len: usize,
    pts_100ns: i64,
    dur_100ns: i64,
    is_key: bool,
    avcc_nullable: *const u8,
    avcc_len: usize,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        // SAFETY: `ctx` is a valid `VtCallbackCtx` alive until after `obs_mac_vt_destroy`.
        let cb = unsafe { &*(ctx as *const VtCallbackCtx) };
        saturating_sub_atomic(&cb.in_flight);

        if data.is_null() || len == 0 {
            return;
        }
        if !avcc_nullable.is_null() && avcc_len > 0 {
            // SAFETY: `avcc_nullable` points to `avcc_len` valid bytes for the callback duration.
            let avcc = unsafe { std::slice::from_raw_parts(avcc_nullable, avcc_len) }.to_vec();
            *cb.avcc.lock().unwrap_or_else(|e| e.into_inner()) = Some(avcc);
        }

        // SAFETY: `data` points to `len` valid bytes for the callback duration.
        let bytes = unsafe { std::slice::from_raw_parts(data, len) };
        let packet = Packet {
            data: Arc::from(bytes),
            time: pts_100ns,
            duration: dur_100ns,
            key: is_key,
        };

        let out_size = cb.out_size;
        cb.output
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .video(packet, || {
                let avcc = cb
                    .avcc
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
                    .ok_or_else(|| "missing H.264 avcC extradata".to_owned())?;
                Ok(MediaFormat::Video {
                    width: out_size.0,
                    height: out_size.1,
                    avcc,
                })
            });
    }));
}

unsafe extern "C" fn aac_packet_cb(
    ctx: *mut c_void,
    data: *const u8,
    len: usize,
    pts_100ns: i64,
    dur_100ns: i64,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() || data.is_null() || len == 0 {
            return;
        }
        // SAFETY: `ctx` is a valid `AacCallbackCtx` alive until after `obs_mac_aac_destroy`.
        let cb = unsafe { &*(ctx as *const AacCallbackCtx) };
        // SAFETY: `data` points to `len` valid bytes for the callback duration.
        let bytes = unsafe { std::slice::from_raw_parts(data, len) };
        let packet = Packet {
            data: Arc::from(bytes),
            time: pts_100ns,
            duration: dur_100ns,
            key: true,
        };
        cb.output
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .audio(vec![packet]);
    }));
}

fn saturating_sub_atomic(counter: &AtomicUsize) {
    let mut cur = counter.load(Ordering::Acquire);
    while cur > 0 {
        match counter.compare_exchange_weak(cur, cur - 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(next) => cur = next,
        }
    }
}

/// SAFETY: `ptr` must be null or allocated by `strdup`/`malloc` in the Swift bridge.
unsafe fn take_c_string(ptr: *mut c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `ptr` is non-null, NUL-terminated UTF-8 owned by us until `obs_mac_free_string`.
    let s = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    unsafe { obs_mac_free_string(ptr) };
    Some(s)
}

/// SAFETY: `ptr` must be null or allocated by `malloc` in the Swift bridge for `len` bytes.
unsafe fn take_c_bytes(ptr: *mut u8, len: usize) -> Option<Vec<u8>> {
    if ptr.is_null() {
        return None;
    }
    let bytes = if len > 0 {
        // SAFETY: `ptr` points to `len` valid bytes allocated by `malloc`.
        Some(unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec())
    } else {
        None
    };
    unsafe { obs_mac_free_bytes(ptr) };
    bytes
}

#[cfg(test)]
mod tests {
    use super::super::ffi::{
        obs_mac_verify_mp4_avfoundation, obs_mac_vt_backend_status, obs_mac_vt_create_with_mode,
    };
    use super::*;
    use std::path::PathBuf;

    fn temp_mp4(name: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "obs-lite-enc-{name}-{}-{id}.mp4",
            std::process::id()
        ))
    }

    #[test]
    fn a_moved_webcam_leaves_the_screen_behind_it() {
        const GREY: [u8; 4] = [128, 128, 128, 255];
        const MAGENTA: [u8; 4] = [255, 0, 255, 255];

        let mut canvas = GREY.repeat(64 * 64);
        let mut overlay = None;
        let draw = |canvas: &mut [u8], overlay: &mut Option<CanvasOverlay>, rect: PixelRect| {
            let pixels = MAGENTA.repeat(rect.2 as usize * rect.3 as usize);
            update_overlay(canvas, 64, true, overlay, rect, &pixels);
        };
        let pixel = |canvas: &[u8], x: usize, y: usize| -> [u8; 4] {
            let at = (y * 64 + x) * 4;
            [canvas[at], canvas[at + 1], canvas[at + 2], canvas[at + 3]]
        };

        draw(&mut canvas, &mut overlay, (0, 0, 16, 16));
        assert_eq!(pixel(&canvas, 5, 5), MAGENTA);
        draw(&mut canvas, &mut overlay, (32, 32, 16, 16));
        assert_eq!(pixel(&canvas, 5, 5), GREY, "first position restored");
        assert_eq!(pixel(&canvas, 40, 40), MAGENTA);
        draw(&mut canvas, &mut overlay, (32, 32, 24, 24));
        assert_eq!(pixel(&canvas, 52, 52), MAGENTA);
        overlay.take().unwrap().restore_under(&mut canvas, 64);
        assert_eq!(pixel(&canvas, 40, 40), GREY);
        assert_eq!(pixel(&canvas, 52, 52), GREY);
    }

    #[test]
    fn fit_centres_and_never_upscales() {
        assert_eq!(fit((1280, 720), (1280, 720)), (0, 0, 1280, 720));
        assert_eq!(fit((2560, 1440), (1280, 720)), (0, 0, 1280, 720));
        assert_eq!(fit((640, 480), (1280, 720)), (320, 120, 640, 480));
        assert_eq!(fit((1000, 1000), (1280, 720)), (280, 0, 720, 720));
    }

    #[test]
    fn videotoolbox_and_audiotoolbox_encode_synthetic_av_into_valid_mp4() {
        let path = temp_mp4("av");
        let clock = Arc::new(Clock::new());
        let started = Arc::new(AtomicBool::new(false));
        let outputs = Arc::new(Mutex::new(Outputs::default()));
        outputs.lock().unwrap().start_file(path.clone());

        let enc = Encoder::new(
            EncoderSettings {
                origin: None,
                input: (320, 240),
                output: (320, 240),
                fps: 30,
                bitrate: 1_500_000,
                audio: true,
                overlay: Some(Place::default()),
            },
            clock,
            started.clone(),
            outputs.clone(),
        )
        .unwrap();

        assert!(started.load(Ordering::Acquire));
        assert!(
            enc.name() == "VideoToolbox H.264 (Hardware)"
                || enc.name() == "VideoToolbox H.264 (Software)"
                || enc.name() == "VideoToolbox H.264 (Unknown)",
            "unexpected encoder name: {}",
            enc.name()
        );

        let mut frame = vec![0u8; 320 * 240 * 4];
        // Generate 480 samples (10ms) of stereo 440Hz S16LE sine wave per tick
        let mut audio_phase = 0usize;
        for i in 0..18 {
            for (idx, px) in frame.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                px[0] = ((idx + i * 17) & 0xFF) as u8;
                px[1] = ((i * 29) & 0xFF) as u8;
                px[2] = ((idx / 320 * 3 + i * 11) & 0xFF) as u8;
                px[3] = 255;
            }
            enc.push_frame(&FrameRef {
                data: &frame,
                size: (320, 240),
                stride: 320 * 4,
            });

            // ~33ms of 48kHz stereo S16LE PCM (1600 frames = 6400 bytes)
            let mut pcm = Vec::with_capacity(1600 * 4);
            for _ in 0..1600 {
                let sample = ((audio_phase as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin()
                    * 8000.0) as i16;
                pcm.extend_from_slice(&sample.to_le_bytes());
                pcm.extend_from_slice(&sample.to_le_bytes());
                audio_phase += 1;
            }
            enc.push_audio(pcm);
            thread::sleep(Duration::from_millis(34));
        }

        for _ in 0..100 {
            if enc.stats().0 > 0 {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let (encoded, _lagged) = enc.stats();
        assert!(
            encoded > 0,
            "expected encoded frames > 0 (err={:?})",
            outputs.lock().unwrap().encoder_error()
        );

        let pending = enc.finish().expect("recording file should be started");
        let saved = pending.finish().unwrap();
        assert_eq!(saved, path);

        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.len() > 256);
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|w| w == b"avcC"));
        assert!(bytes.windows(4).any(|w| w == b"colr"));
        assert!(bytes.windows(4).any(|w| w == b"esds"));
        // Already defragmented by Mp4::finish
        assert!(!crate::mp4::repair(&path).unwrap());

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn videotoolbox_scales_when_input_differs_from_output() {
        let path = temp_mp4("scale");
        let clock = Arc::new(Clock::new());
        let started = Arc::new(AtomicBool::new(false));
        let outputs = Arc::new(Mutex::new(Outputs::default()));
        outputs.lock().unwrap().start_file(path.clone());

        let enc = Encoder::new(
            EncoderSettings {
                origin: None,
                input: (640, 480),
                output: (320, 240),
                fps: 30,
                bitrate: 1_000_000,
                audio: false,
                overlay: None,
            },
            clock,
            started,
            outputs.clone(),
        )
        .unwrap();

        let frame = [64u8, 128, 192, 255].repeat(640 * 480);
        for _ in 0..8 {
            enc.push_frame(&FrameRef {
                data: &frame,
                size: (640, 480),
                stride: 640 * 4,
            });
            thread::sleep(Duration::from_millis(35));
        }

        for _ in 0..100 {
            if enc.stats().0 > 0 {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let (encoded, _) = enc.stats();
        assert!(
            encoded > 0,
            "expected encoded frames > 0 (err={:?})",
            outputs.lock().unwrap().encoder_error()
        );
        enc.finish().unwrap().finish().unwrap();
        assert!(!crate::mp4::repair(&path).unwrap());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn repeated_start_stop_cycles_clean_up_and_produce_valid_mp4s() {
        let frame = [42u8, 120, 200, 255].repeat(320 * 240);
        let pcm = vec![0u8; 1600 * 4];

        for cycle in 0..5 {
            let path = temp_mp4(&format!("cycle-{cycle}"));
            let clock = Arc::new(Clock::new());
            let started = Arc::new(AtomicBool::new(false));
            let outputs = Arc::new(Mutex::new(Outputs::default()));
            outputs.lock().unwrap().start_file(path.clone());

            let enc = Encoder::new(
                EncoderSettings {
                    origin: None,
                    input: (320, 240),
                    output: (320, 240),
                    fps: 30,
                    bitrate: 1_000_000,
                    audio: true,
                    overlay: None,
                },
                clock,
                started.clone(),
                outputs.clone(),
            )
            .unwrap();
            assert!(started.load(Ordering::Acquire));

            // Push one frame and let static-frame repeat path drive subsequent ticks.
            enc.push_frame(&FrameRef {
                data: &frame,
                size: (320, 240),
                stride: 320 * 4,
            });
            for _ in 0..6 {
                enc.push_audio(pcm.clone());
                thread::sleep(Duration::from_millis(35));
            }

            for _ in 0..50 {
                if enc.stats().0 >= 2 {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            let (encoded, _) = enc.stats();
            assert!(
                encoded >= 2,
                "cycle {cycle}: expected repeated static frames to encode (encoded={encoded}, err={:?})",
                outputs.lock().unwrap().encoder_error()
            );

            let inner_ref = enc.inner.clone();
            let saved = enc.finish().unwrap().finish().unwrap();
            assert_eq!(saved, path);
            assert_eq!(
                inner_ref.in_flight.load(Ordering::Acquire),
                0,
                "cycle {cycle}: expected in_flight to drain to 0 on shutdown"
            );

            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(&bytes[4..8], b"ftyp", "cycle {cycle}: missing ftyp");
            assert!(
                bytes.windows(4).any(|w| w == b"moov"),
                "cycle {cycle}: missing moov"
            );
            assert!(
                bytes.windows(4).any(|w| w == b"avcC"),
                "cycle {cycle}: missing avcC"
            );
            assert!(
                bytes.windows(4).any(|w| w == b"esds"),
                "cycle {cycle}: missing esds"
            );
            assert!(
                !crate::mp4::repair(&path).unwrap(),
                "cycle {cycle}: should be regular MP4"
            );
            std::fs::remove_file(&path).unwrap();
        }
    }

    #[derive(Clone, Copy)]
    struct BenchRusage {
        cpu_us: u64,
        max_rss_bytes: u64,
    }

    fn read_rusage() -> BenchRusage {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
        // SAFETY: `usage` is valid zero-initialized `libc::rusage` storage.
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
        assert_eq!(rc, 0, "getrusage(RUSAGE_SELF) failed");
        // SAFETY: `getrusage` returned 0 and initialized `usage`.
        let usage = unsafe { usage.assume_init() };
        let to_us = |tv: libc::timeval| (tv.tv_sec as u64) * 1_000_000 + (tv.tv_usec as u64);
        BenchRusage {
            cpu_us: to_us(usage.ru_utime) + to_us(usage.ru_stime),
            // On macOS/Darwin, `ru_maxrss` is reported in bytes.
            max_rss_bytes: usage.ru_maxrss.max(0) as u64,
        }
    }

    fn parse_mp4_track_durations(bytes: &[u8]) -> (Option<f64>, Option<f64>) {
        fn iter_boxes(mut slice: &[u8]) -> Vec<([u8; 4], &[u8])> {
            let mut out = Vec::new();
            while slice.len() >= 8 {
                let size32 = u32::from_be_bytes(slice[0..4].try_into().unwrap());
                let kind: [u8; 4] = slice[4..8].try_into().unwrap();
                let (size, hdr) = match size32 {
                    0 => break,
                    1 => {
                        if slice.len() < 16 {
                            break;
                        }
                        (
                            u64::from_be_bytes(slice[8..16].try_into().unwrap()) as usize,
                            16usize,
                        )
                    }
                    n => (n as usize, 8usize),
                };
                if size < hdr || size > slice.len() {
                    break;
                }
                out.push((kind, &slice[hdr..size]));
                slice = &slice[size..];
            }
            out
        }

        let top = iter_boxes(bytes);
        assert_eq!(top.first().map(|(k, _)| k), Some(b"ftyp"));
        assert_eq!(top.last().map(|(k, _)| k), Some(b"moov"));
        assert!(!top.iter().any(|(k, _)| k == b"moof"));

        let moov = top.iter().find(|(k, _)| k == b"moov").unwrap().1;
        let mut video_s = None;
        let mut audio_s = None;

        for (kind, body) in iter_boxes(moov) {
            if &kind != b"trak" {
                continue;
            }
            let Some((_, mdia)) = iter_boxes(body).into_iter().find(|(k, _)| k == b"mdia") else {
                continue;
            };
            let mdia_boxes = iter_boxes(mdia);
            let handler = mdia_boxes
                .iter()
                .find(|(k, _)| k == b"hdlr")
                .and_then(|(_, b)| b.get(8..12));
            let mdhd = mdia_boxes
                .iter()
                .find(|(k, _)| k == b"mdhd")
                .map(|(_, b)| *b);
            let (Some(handler), Some(mdhd)) = (handler, mdhd) else {
                continue;
            };
            let dur_secs = match mdhd.first() {
                Some(0) if mdhd.len() >= 20 => {
                    let timescale = u32::from_be_bytes(mdhd[12..16].try_into().unwrap());
                    let duration = u32::from_be_bytes(mdhd[16..20].try_into().unwrap());
                    f64::from(duration) / f64::from(timescale.max(1))
                }
                Some(1) if mdhd.len() >= 32 => {
                    let timescale = u32::from_be_bytes(mdhd[20..24].try_into().unwrap());
                    let duration = u64::from_be_bytes(mdhd[24..32].try_into().unwrap());
                    duration as f64 / f64::from(timescale.max(1))
                }
                _ => continue,
            };
            if handler == b"vide" {
                video_s = Some(dur_secs);
            } else if handler == b"soun" {
                audio_s = Some(dur_secs);
            }
        }

        (video_s, audio_s)
    }

    struct BenchCleanup(PathBuf);
    impl Drop for BenchCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    #[ignore]
    fn benchmark_1080p_and_4k_profiles() {
        const DURATION_SECS: u32 = 3;
        let profiles = [
            ("1080p30", 1920u32, 1080u32, 30u32),
            ("1080p60", 1920u32, 1080u32, 60u32),
            ("4K30", 3840u32, 2160u32, 30u32),
            ("4K60", 3840u32, 2160u32, 60u32),
        ];

        // Precompute 1 second of 48 kHz stereo S16LE 440 Hz sine wave PCM.
        let mut sine_1s = Vec::with_capacity(48_000 * 4);
        for n in 0..48_000usize {
            let s = ((n as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 8000.0) as i16;
            sine_1s.extend_from_slice(&s.to_le_bytes());
            sine_1s.extend_from_slice(&s.to_le_bytes());
        }

        println!(
            "\n=== VideoToolbox + AudioToolbox + Mp4 Benchmark ({DURATION_SECS}s real-time cadence per profile) ==="
        );

        for (label, w, h, fps) in profiles {
            let path = temp_mp4(&format!("bench-{label}"));
            let _cleanup = BenchCleanup(path.clone());
            let _ = std::fs::remove_file(&path);

            let bitrate = crate::config::Quality::Medium.bitrate(w, h, fps);
            let stride = w as usize * 4;
            let mut frame = vec![0u8; stride * h as usize];
            for y in 0..h as usize {
                let b = ((y * 255) / h as usize) as u8;
                let row = &mut frame[y * stride..(y + 1) * stride];
                for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    px[0] = b;
                    px[1] = ((x * 255) / w as usize) as u8;
                    px[2] = 40;
                    px[3] = 255;
                }
            }

            let samples_per_frame = 48_000 / fps as usize;
            let bytes_per_audio_tick = samples_per_frame * 4;
            let total_frames = fps * DURATION_SECS;

            let clock = Arc::new(Clock::new());
            let started = Arc::new(AtomicBool::new(false));
            let outputs = Arc::new(Mutex::new(Outputs::default()));
            outputs.lock().unwrap().start_file(path.clone());

            let usage_before = read_rusage();
            let total_wall_start = Instant::now();

            let enc = Encoder::new(
                EncoderSettings {
                    origin: None,
                    input: (w, h),
                    output: (w, h),
                    fps,
                    bitrate,
                    audio: true,
                    overlay: None,
                },
                clock,
                started.clone(),
                outputs.clone(),
            )
            .unwrap();
            let encoder_name = enc.name().to_owned();

            let mut push_sum_us = 0u128;
            let mut push_max_us = 0u128;
            let mut interval_sum_us = 0u128;
            let mut interval_max_us = 0u128;
            let mut interval_count = 0u64;

            let loop_start = Instant::now();
            let mut last_submit: Option<Instant> = None;
            let mut audio_byte_cursor = 0usize;

            for i in 0..total_frames {
                // Fast moving visual bar so every frame has real inter-frame motion.
                let band_h = 64usize.min(h as usize);
                let band_y =
                    ((i as usize * 23) % (h as usize - band_h + 1)).min(h as usize - band_h);
                let color: [u8; 4] = [
                    ((i * 19) & 0xFF) as u8,
                    ((i * 47 + 80) & 0xFF) as u8,
                    ((i * 97 + 160) & 0xFF) as u8,
                    255,
                ];
                for y in band_y..band_y + band_h {
                    let row = &mut frame[y * stride..(y + 1) * stride];
                    for px in row.as_chunks_mut::<4>().0 {
                        *px = color;
                    }
                }

                let now_submit = Instant::now();
                if let Some(prev) = last_submit {
                    let iv = now_submit.duration_since(prev).as_micros();
                    interval_sum_us += iv;
                    interval_max_us = interval_max_us.max(iv);
                    interval_count += 1;
                }
                last_submit = Some(now_submit);

                let push_start = Instant::now();
                enc.push_frame(&FrameRef {
                    data: &frame,
                    size: (w, h),
                    stride,
                });
                let push_us = push_start.elapsed().as_micros();
                push_sum_us += push_us;
                push_max_us = push_max_us.max(push_us);

                let end_cursor = audio_byte_cursor + bytes_per_audio_tick;
                let pcm = if end_cursor <= sine_1s.len() {
                    sine_1s[audio_byte_cursor..end_cursor].to_vec()
                } else {
                    let first = &sine_1s[audio_byte_cursor..];
                    let rem = end_cursor - sine_1s.len();
                    let mut v = Vec::with_capacity(bytes_per_audio_tick);
                    v.extend_from_slice(first);
                    v.extend_from_slice(&sine_1s[..rem]);
                    v
                };
                audio_byte_cursor = end_cursor % sine_1s.len();
                enc.push_audio(pcm);

                let next_deadline = loop_start
                    + Duration::from_nanos(u64::from(i + 1) * 1_000_000_000 / u64::from(fps));
                if let Some(wait) = next_deadline.checked_duration_since(Instant::now()) {
                    thread::sleep(wait);
                }
            }

            let (encoded, lagged) = enc.stats();
            let err = outputs.lock().unwrap().encoder_error().map(str::to_owned);
            let pending = enc.finish().expect("recording file should exist");
            let saved = pending.finish().expect("finalizing MP4 should succeed");
            assert_eq!(saved, path);
            assert!(err.is_none(), "{label}: encoder error: {err:?}");

            let wall_us = total_wall_start.elapsed().as_micros().max(1);
            let usage_after = read_rusage();
            let cpu_us = usage_after.cpu_us.saturating_sub(usage_before.cpu_us);
            let cpu_pct_one_core = (cpu_us as f64 / wall_us as f64) * 100.0;
            let peak_rss_mb = usage_after.max_rss_bytes as f64 / (1024.0 * 1024.0);

            assert!(
                !crate::mp4::repair(&path).unwrap(),
                "{label}: finalized MP4 must already be regular"
            );

            let bytes = std::fs::read(&path).unwrap();
            let file_mb = bytes.len() as f64 / (1024.0 * 1024.0);
            let (video_s, audio_s) = parse_mp4_track_durations(&bytes);
            let video_s = video_s.expect("missing video mdhd duration");
            let audio_s = audio_s.expect("missing audio mdhd duration");
            let av_delta_ms = (video_s - audio_s).abs() * 1000.0;

            let push_avg_ms = (push_sum_us as f64 / f64::from(total_frames)) / 1000.0;
            let push_max_ms = push_max_us as f64 / 1000.0;
            let iv_avg_ms = (interval_sum_us as f64 / interval_count.max(1) as f64) / 1000.0;
            let iv_max_ms = interval_max_us as f64 / 1000.0;

            assert!(encoded > 0, "{label}: expected encoded > 0");
            println!(
                "[{label}] {w}x{h}@{fps} ({:.1} Mbps) | encoder=\"{encoder_name}\" | encoded={encoded} lagged={lagged} | wall={:.3}s | cpu={:.2}% of 1 core ({:.3}s) | peak_rss={:.2} MB | push_frame avg/max={:.3}/{:.3} ms | cadence avg/max={:.3}/{:.3} ms | mp4_size={:.2} MB | video={:.3}s audio={:.3}s av_delta={:.2} ms",
                f64::from(bitrate) / 1_000_000.0,
                wall_us as f64 / 1_000_000.0,
                cpu_pct_one_core,
                cpu_us as f64 / 1_000_000.0,
                peak_rss_mb,
                push_avg_ms,
                push_max_ms,
                iv_avg_ms,
                iv_max_ms,
                file_mb,
                video_s,
                audio_s,
                av_delta_ms,
            );
        }
    }

    #[test]
    fn crop_past_shrunk_width_does_not_panic_and_clears_canvas() {
        let clock = Arc::new(Clock::new());
        let started = Arc::new(AtomicBool::new(false));
        let outputs = Arc::new(Mutex::new(Outputs::default()));

        let enc = Encoder::new(
            EncoderSettings {
                origin: Some((100, 50)),
                input: (200, 200),
                output: (200, 200),
                fps: 30,
                bitrate: 1_000_000,
                audio: false,
                overlay: None,
            },
            clock,
            started,
            outputs,
        )
        .unwrap();

        // Populate canvas with non-black pixels first.
        let full = [255u8, 255, 255, 255].repeat(400 * 300);
        enc.push_frame(&FrameRef {
            data: &full,
            size: (400, 300),
            stride: 400 * 4,
        });

        // Window shrinks narrower than origin.x (80 < 100) while taller than origin.y (250 > 50).
        let shrunk = [128u8, 64, 32, 255].repeat(80 * 250);
        enc.push_frame(&FrameRef {
            data: &shrunk,
            size: (80, 250),
            stride: 80 * 4,
        });

        let canvas = enc.inner.canvas.lock().unwrap();
        assert!(
            canvas
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|&px| px == [0, 0, 0, 255]),
            "canvas should be cleared to opaque black when cropped past shrunk width"
        );
        drop(canvas);
        let _ = enc.finish();
    }

    #[test]
    fn videotoolbox_runtime_capability_fallback_and_instrumentation() {
        unsafe extern "C" fn capture_pkt(
            ctx: *mut c_void,
            data: *const u8,
            len: usize,
            _pts: i64,
            _dur: i64,
            is_key: bool,
            avcc_ptr: *const u8,
            avcc_len: usize,
        ) {
            if ctx.is_null() || data.is_null() || len == 0 {
                return;
            }
            let stats = unsafe { &*(ctx as *const (AtomicUsize, AtomicBool)) };
            stats.0.fetch_add(1, Ordering::Relaxed);
            if is_key && !avcc_ptr.is_null() && avcc_len > 0 {
                stats.1.store(true, Ordering::Release);
            }
        }

        let probe = |mode: i32,
                     encode_test_frame: bool|
         -> (
            i32,
            Option<i32>,
            Option<String>,
            usize,
            bool,
            Option<String>,
        ) {
            let stats = Box::into_raw(Box::new((AtomicUsize::new(0), AtomicBool::new(false))));
            let mut status_out: i32 = 0;
            let mut name_ptr: *mut c_char = std::ptr::null_mut();
            let mut err_ptr: *mut c_char = std::ptr::null_mut();
            let handle = unsafe {
                obs_mac_vt_create_with_mode(
                    320,
                    240,
                    320,
                    240,
                    30,
                    1_000_000,
                    mode,
                    stats.cast(),
                    capture_pkt,
                    &mut status_out,
                    &mut name_ptr,
                    &mut err_ptr,
                )
            };
            let name = unsafe { take_c_string(name_ptr) };
            let err = unsafe { take_c_string(err_ptr) };
            let backend = (!handle.is_null()).then(|| unsafe { obs_mac_vt_backend_status(handle) });
            if !handle.is_null() && encode_test_frame {
                let frame = [90u8, 140, 210, 255].repeat(320 * 240);
                let mut enc_err: *mut c_char = std::ptr::null_mut();
                let ok = unsafe {
                    obs_mac_vt_encode_bgra(
                        handle,
                        frame.as_ptr(),
                        320 * 4,
                        0,
                        10_000_000 / 30,
                        true,
                        &mut enc_err,
                    )
                };
                let _ = unsafe { take_c_string(enc_err) };
                assert!(ok, "encode failed for mode {mode}");
                let mut flush_err: *mut c_char = std::ptr::null_mut();
                let flushed = unsafe { obs_mac_vt_flush(handle, &mut flush_err) };
                let _ = unsafe { take_c_string(flush_err) };
                assert!(flushed, "flush failed for mode {mode}");
            }
            if !handle.is_null() {
                unsafe { obs_mac_vt_destroy(handle) };
            }
            let stats_box = unsafe { Box::from_raw(stats) };
            (
                status_out,
                backend,
                name,
                stats_box.0.load(Ordering::Relaxed),
                stats_box.1.load(Ordering::Acquire),
                err,
            )
        };

        // mode 0 = Auto: must report accurate capability (1=HW, 2=SW, 3=Unknown, or 4=SW fallback)
        let (st0, be0, name0, pkts0, avcc0, err0) = probe(0, true);
        assert!(
            matches!(st0, 1..=4),
            "unexpected Auto init status {st0}, err={err0:?}"
        );
        assert!(
            pkts0 >= 1 && avcc0,
            "Auto mode failed to emit keyframe+avcC"
        );
        assert!(name0.is_some());
        assert!(matches!(be0, Some(0..=2)));

        // mode 2 = ForceSoftwareOnly: must report SoftwareActive (2) and backend=2
        let (st2, be2, name2, pkts2, avcc2, err2) = probe(2, true);
        assert_eq!(st2, 2, "expected SoftwareActive (2), err={err2:?}");
        assert_eq!(be2, Some(2));
        assert_eq!(name2.as_deref(), Some("VideoToolbox H.264 (Software)"));
        assert!(pkts2 >= 1 && avcc2);

        // mode 3 = SimulateHwInitFail: must fall back to software (status=4, backend=2)
        let (st3, be3, name3, pkts3, avcc3, err3) = probe(3, true);
        assert_eq!(
            st3, 4,
            "expected HardwareInitFailedSoftwareFallbackActive (4), err={err3:?}"
        );
        assert_eq!(be3, Some(2));
        assert_eq!(name3.as_deref(), Some("VideoToolbox H.264 (Software)"));
        assert!(pkts3 >= 1 && avcc3);

        // mode 4 = SimulateBothInitFail: must fail honestly with SoftwareFallbackFailed (6)
        let (st4, be4, name4, pkts4, avcc4, err4) = probe(4, false);
        assert_eq!(st4, 6);
        assert_eq!(be4, None);
        assert_eq!(name4, None);
        assert_eq!(pkts4, 0);
        assert!(!avcc4);
        assert!(err4.is_some());
    }

    fn verify_mp4_with_avfoundation(path: &std::path::Path) -> (u32, u32, u64) {
        let c_path = std::ffi::CString::new(path.to_str().expect("utf-8 temp path")).unwrap();
        let mut vframes = 0u32;
        let mut abufs = 0u32;
        let mut dur_ms = 0u64;
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        let ok = unsafe {
            obs_mac_verify_mp4_avfoundation(
                c_path.as_ptr(),
                &mut vframes,
                &mut abufs,
                &mut dur_ms,
                &mut err_ptr,
            )
        };
        let err = unsafe { take_c_string(err_ptr) };
        assert!(
            ok,
            "AVFoundation failed to decode {}: {err:?}",
            path.display()
        );
        (vframes, abufs, dur_ms)
    }

    #[test]
    fn real_vt_aac_mp4_crash_recovery_and_avfoundation_decode() {
        use crate::media::Muxer;
        use std::fs::OpenOptions;
        use std::io::Write;

        struct RealCaptureState {
            avcc: Mutex<Option<Vec<u8>>>,
            video_pkts: Mutex<Vec<Packet>>,
            audio_pkts: Mutex<Vec<Packet>>,
        }

        unsafe extern "C" fn on_vt_pkt(
            ctx: *mut c_void,
            data: *const u8,
            len: usize,
            pts: i64,
            dur: i64,
            is_key: bool,
            avcc_ptr: *const u8,
            avcc_len: usize,
        ) {
            if ctx.is_null() || data.is_null() || len == 0 {
                return;
            }
            let st = unsafe { &*(ctx as *const RealCaptureState) };
            if !avcc_ptr.is_null() && avcc_len > 0 {
                let avcc = unsafe { std::slice::from_raw_parts(avcc_ptr, avcc_len) }.to_vec();
                *st.avcc.lock().unwrap() = Some(avcc);
            }
            let bytes = unsafe { std::slice::from_raw_parts(data, len) };
            st.video_pkts.lock().unwrap().push(Packet {
                data: Arc::from(bytes),
                time: pts,
                duration: dur,
                key: is_key,
            });
        }

        unsafe extern "C" fn on_aac_pkt(
            ctx: *mut c_void,
            data: *const u8,
            len: usize,
            pts: i64,
            dur: i64,
        ) {
            if ctx.is_null() || data.is_null() || len == 0 {
                return;
            }
            let st = unsafe { &*(ctx as *const RealCaptureState) };
            let bytes = unsafe { std::slice::from_raw_parts(data, len) };
            st.audio_pkts.lock().unwrap().push(Packet {
                data: Arc::from(bytes),
                time: pts,
                duration: dur,
                key: true,
            });
        }

        let st = Box::into_raw(Box::new(RealCaptureState {
            avcc: Mutex::new(None),
            video_pkts: Mutex::new(Vec::new()),
            audio_pkts: Mutex::new(Vec::new()),
        }));

        let mut vt_name: *mut c_char = std::ptr::null_mut();
        let mut vt_err: *mut c_char = std::ptr::null_mut();
        let vt = unsafe {
            obs_mac_vt_create(
                320,
                240,
                320,
                240,
                30,
                1_200_000,
                st.cast(),
                on_vt_pkt,
                &mut vt_name,
                &mut vt_err,
            )
        };
        let _ = unsafe { take_c_string(vt_name) };
        let vt_err_s = unsafe { take_c_string(vt_err) };
        assert!(!vt.is_null(), "vt create failed: {vt_err_s:?}");

        let mut cookie_ptr: *mut u8 = std::ptr::null_mut();
        let mut cookie_len = 0usize;
        let mut aac_err: *mut c_char = std::ptr::null_mut();
        let aac = unsafe {
            obs_mac_aac_create(
                AAC_BITRATE,
                st.cast(),
                on_aac_pkt,
                &mut cookie_ptr,
                &mut cookie_len,
                &mut aac_err,
            )
        };
        let asc =
            unsafe { take_c_bytes(cookie_ptr, cookie_len) }.unwrap_or_else(|| vec![0x11, 0x90]);
        let aac_err_s = unsafe { take_c_string(aac_err) };
        assert!(!aac.is_null(), "aac create failed: {aac_err_s:?}");

        // Encode 75 video frames (2.5 s at 30 fps) and matching 2.5 s of 440 Hz stereo audio.
        let mut frame = vec![0u8; 320 * 240 * 4];
        let frame_dur = TICKS_PER_SECOND / 30;
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        for i in 0..75i64 {
            for (idx, px) in frame.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                px[0] = ((idx + i as usize * 13) & 0xFF) as u8;
                px[1] = ((i as usize * 29) & 0xFF) as u8;
                px[2] = ((idx / 320 * 5) & 0xFF) as u8;
                px[3] = 255;
            }
            let ok = unsafe {
                obs_mac_vt_encode_bgra(
                    vt,
                    frame.as_ptr(),
                    320 * 4,
                    i * frame_dur,
                    frame_dur,
                    i % 30 == 0,
                    &mut err_ptr,
                )
            };
            let _ = unsafe { take_c_string(err_ptr) };
            assert!(ok, "vt encode frame {i} failed");
        }
        assert!(unsafe { obs_mac_vt_flush(vt, &mut err_ptr) });
        let _ = unsafe { take_c_string(err_ptr) };

        let mut pcm = Vec::with_capacity(48_000 * 5 / 2 * 4);
        for n in 0..(48_000 * 5 / 2) {
            let s = ((n as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 9000.0) as i16;
            pcm.extend_from_slice(&s.to_le_bytes());
            pcm.extend_from_slice(&s.to_le_bytes());
        }
        assert!(unsafe { obs_mac_aac_encode_s16(aac, pcm.as_ptr(), pcm.len(), &mut err_ptr) });
        let _ = unsafe { take_c_string(err_ptr) };
        assert!(unsafe { obs_mac_aac_flush(aac, &mut err_ptr) });
        let _ = unsafe { take_c_string(err_ptr) };

        unsafe {
            obs_mac_vt_destroy(vt);
            obs_mac_aac_destroy(aac);
        }
        let st = unsafe { Box::from_raw(st) };
        let avcc = st.avcc.into_inner().unwrap().expect("missing real avcC");
        let v_pkts = st.video_pkts.into_inner().unwrap();
        let a_pkts = st.audio_pkts.into_inner().unwrap();
        assert_eq!(v_pkts.len(), 75);
        assert!(a_pkts.len() >= 100);

        // Write real H.264 + AAC packets into fragmented Mp4, then drop without calling finish().
        let frag_path = temp_mp4("real-frag-src");
        let _frag_guard = BenchCleanup(frag_path.clone());
        {
            let muxer = Mp4::create(
                &frag_path,
                &MediaFormat::Video {
                    width: 320,
                    height: 240,
                    avcc,
                },
                Some(&MediaFormat::Audio {
                    sample_rate: SAMPLE_RATE,
                    channels: CHANNELS as u16,
                    asc,
                }),
                0,
            )
            .unwrap();

            let mut ai = 0usize;
            for vp in &v_pkts {
                while ai < a_pkts.len() && a_pkts[ai].time <= vp.time {
                    muxer.write(false, &a_pkts[ai]).unwrap();
                    ai += 1;
                }
                muxer.write(true, vp).unwrap();
            }
            while ai < a_pkts.len() {
                muxer.write(false, &a_pkts[ai]).unwrap();
                ai += 1;
            }
            drop(muxer); // Intentionally stays fragmented on disk (simulates abrupt exit after fragment flushes).
        }

        let frag_bytes = std::fs::read(&frag_path).unwrap();
        let mut moofs: Vec<(usize, usize)> = Vec::new();
        let mut at = 0usize;
        while at + 8 <= frag_bytes.len() {
            let sz = u32::from_be_bytes(frag_bytes[at..at + 4].try_into().unwrap()) as usize;
            let kind: [u8; 4] = frag_bytes[at + 4..at + 8].try_into().unwrap();
            if &kind == b"moof" {
                moofs.push((at, sz));
            }
            at += sz;
        }
        assert!(
            moofs.len() >= 4,
            "expected >= 4 fragments, got {}",
            moofs.len()
        );

        // 1. Clean defragment + AVFoundation real decode
        let clean_path = temp_mp4("real-clean");
        let _clean_guard = BenchCleanup(clean_path.clone());
        std::fs::copy(&frag_path, &clean_path).unwrap();
        crate::mp4::defragment(&clean_path).unwrap();
        assert!(!crate::mp4::repair(&clean_path).unwrap());
        let (vf, ab, dur_ms) = verify_mp4_with_avfoundation(&clean_path);
        assert!(vf >= 70, "expected >= 70 decoded H.264 frames, got {vf}");
        assert!(ab > 0, "expected decoded AAC buffers > 0, got {ab}");
        assert!(dur_ms >= 2200, "expected duration >= 2200ms, got {dur_ms}");

        // 2. Truncate mid-way inside final moof -> repair + AVFoundation decode
        let trunc_moof_path = temp_mp4("real-trunc-moof");
        let _moof_guard = BenchCleanup(trunc_moof_path.clone());
        let (last_moof_at, last_moof_sz) = *moofs.last().unwrap();
        {
            let mut f = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&trunc_moof_path)
                .unwrap();
            f.write_all(&frag_bytes[..last_moof_at + (last_moof_sz / 2)])
                .unwrap();
        }
        assert!(crate::mp4::defragment(&trunc_moof_path).is_err());
        assert!(crate::mp4::repair(&trunc_moof_path).unwrap());
        assert!(!crate::mp4::repair(&trunc_moof_path).unwrap());
        let (vf_m, ab_m, _) = verify_mp4_with_avfoundation(&trunc_moof_path);
        assert!(vf_m >= 45, "mid-moof repair decoded only {vf_m} frames");
        assert!(ab_m > 0, "mid-moof repair decoded 0 audio buffers");

        // 3. Truncate mid-way inside final mdat -> repair + AVFoundation decode
        let trunc_mdat_path = temp_mp4("real-trunc-mdat");
        let _mdat_guard = BenchCleanup(trunc_mdat_path.clone());
        {
            let mut f = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&trunc_mdat_path)
                .unwrap();
            f.write_all(&frag_bytes[..last_moof_at + last_moof_sz + 16])
                .unwrap();
        }
        assert!(crate::mp4::defragment(&trunc_mdat_path).is_err());
        assert!(crate::mp4::repair(&trunc_mdat_path).unwrap());
        assert!(!crate::mp4::repair(&trunc_mdat_path).unwrap());
        let (vf_d, ab_d, _) = verify_mp4_with_avfoundation(&trunc_mdat_path);
        assert!(vf_d >= 45, "mid-mdat repair decoded only {vf_d} frames");
        assert!(ab_d > 0, "mid-mdat repair decoded 0 audio buffers");
    }

    #[test]
    fn aac_encoder_flushes_odd_trailing_pcm_cleanly() {
        unsafe extern "C" fn count_aac(
            ctx: *mut c_void,
            data: *const u8,
            len: usize,
            _pts: i64,
            _dur: i64,
        ) {
            if !ctx.is_null() && !data.is_null() && len > 0 {
                let c = unsafe { &*(ctx as *const AtomicUsize) };
                c.fetch_add(1, Ordering::Relaxed);
            }
        }

        let emitted = Box::into_raw(Box::new(AtomicUsize::new(0)));
        let mut cookie_ptr: *mut u8 = std::ptr::null_mut();
        let mut cookie_len = 0usize;
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        let aac = unsafe {
            obs_mac_aac_create(
                AAC_BITRATE,
                emitted.cast(),
                count_aac,
                &mut cookie_ptr,
                &mut cookie_len,
                &mut err_ptr,
            )
        };
        let _ = unsafe { take_c_bytes(cookie_ptr, cookie_len) };
        let err_s = unsafe { take_c_string(err_ptr) };
        assert!(!aac.is_null(), "aac create failed: {err_s:?}");

        // Feed 1500 frames (odd relative to 1024-sample AAC frame size) + 2 stray unaligned bytes.
        let mut pcm = vec![0u8; 1500 * 4 + 2];
        for n in 0..1500usize {
            let s = ((n as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 6000.0) as i16;
            pcm[n * 4..n * 4 + 2].copy_from_slice(&s.to_le_bytes());
            pcm[n * 4 + 2..n * 4 + 4].copy_from_slice(&s.to_le_bytes());
        }
        assert!(unsafe { obs_mac_aac_encode_s16(aac, pcm.as_ptr(), pcm.len(), &mut err_ptr) });
        let _ = unsafe { take_c_string(err_ptr) };
        assert!(unsafe { obs_mac_aac_flush(aac, &mut err_ptr) });
        let _ = unsafe { take_c_string(err_ptr) };

        unsafe { obs_mac_aac_destroy(aac) };
        let count = unsafe { Box::from_raw(emitted) }.load(Ordering::Relaxed);
        assert!(
            count >= 2,
            "expected >= 2 AAC packets after flush, got {count}"
        );
    }
}
