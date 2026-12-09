//! ScreenCaptureKit screen and window capture skeleton.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};
use std::sync::{Arc, Mutex};

use super::encoder::{Encoder, Outputs};
use crate::capture::{
    bgra_to_rgba, downscale, next_preview_deadline, placement, repaint_for_picture, AudioApp,
    Placement, PreviewFrame, SessionOptions, Source, SourceId, PREVIEW_DEFAULT_WIDTH,
};
use crate::i18n::tr;
use crate::media::Clock;

pub type CaptureSizes = ((u32, u32), (u32, u32));

pub fn list_sources() -> Vec<Source> {
    // Phase 2 will construct `SourceId::Monitor` and `SourceId::Window` entries.
    let _ = (SourceId::Monitor, SourceId::Window);
    Vec::new()
}

pub fn list_audio_apps() -> Vec<AudioApp> {
    Vec::new()
}

pub fn window_open(_id: isize) -> bool {
    false
}

pub struct Shared {
    pub preview: Mutex<Option<PreviewFrame>>,
    pub preview_width: AtomicUsize,
    pub preview_hidden: AtomicBool,
    pub frames: AtomicU64,
    pub clock: Arc<Clock>,
    pub encoder_ready: Arc<AtomicBool>,
    pub encoder: Mutex<Option<Encoder>>,
    pub outputs: Arc<Mutex<Outputs>>,
    pub sizes: Mutex<Option<CaptureSizes>>,
}

impl Shared {
    fn new() -> Self {
        Self {
            preview: Mutex::new(None),
            preview_width: AtomicUsize::new(PREVIEW_DEFAULT_WIDTH),
            preview_hidden: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            clock: Arc::new(Clock::new()),
            encoder_ready: Arc::new(AtomicBool::new(false)),
            encoder: Mutex::new(None),
            outputs: Arc::default(),
            sizes: Mutex::new(None),
        }
    }
}

pub struct Session {
    pub shared: Arc<Shared>,
}

impl Session {
    pub fn start(
        opts: SessionOptions,
        _repaint: Option<eframe::egui::Context>,
    ) -> Result<Self, String> {
        let shared = Arc::new(Shared::new());
        shared.clock.restart();
        shared.outputs.lock().unwrap().set_audio_format(None);
        let _ = (opts.source, opts.fps, opts.cursor, opts.preview_fps);
        if let Some(ref rec) = opts.record {
            let out = rec.resolution.apply((1920, 1080));
            let _ = rec.quality.bitrate(out.0, out.1, opts.fps);
            let _ = (rec.audio, rec.region, rec.overlay);
        }
        // Phase 2/3 will use these shared capture helpers when frames arrive.
        let _ = (
            repaint_for_picture,
            next_preview_deadline,
            downscale,
            bgra_to_rgba,
            placement,
            Placement::Copy,
            Placement::Crop((0, 0)),
            Placement::Scale,
        );
        Err("ScreenCaptureKit capture is not implemented yet".to_owned())
    }

    pub fn is_finished(&self) -> bool {
        true
    }

    pub fn source_size(&self) -> Option<(u32, u32)> {
        None
    }

    pub fn snapshot(&self) -> Result<(u32, u32, Vec<u8>), String> {
        Err(tr!(
            "todavía no hay imagen de la fuente",
            "there is no image from the source yet"
        )
        .to_owned())
    }

    pub fn refresh_preview_if_needed(&self) {}

    pub fn stop(self) -> (Option<Encoder>, Option<String>) {
        (self.shared.encoder.lock().unwrap().take(), None)
    }
}
