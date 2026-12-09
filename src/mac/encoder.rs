//! VideoToolbox H.264 + AudioToolbox AAC encoder skeleton.

use std::sync::Mutex;

use super::mp4_muxer::{MediaFormat, Mp4};
use crate::camera::{self, PixelRect, Place};
use crate::media::{self, Packet};

pub type Outputs = media::Outputs<Mp4>;
pub type PendingFile = media::PendingFile<Mp4>;

pub struct Encoder {
    name: String,
    input: (u32, u32),
    overlay: Mutex<Option<Place>>,
}

impl Encoder {
    pub fn name(&self) -> &str {
        &self.name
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

    pub fn clear_overlay(&self) {}

    pub fn push_overlay(&self, _rect: PixelRect, _pixels: &[u8]) {}

    pub fn push_audio(&self, _pcm: Vec<u8>) {}

    pub fn stats(&self) -> (u64, u64) {
        (0, 0)
    }

    pub fn finish(self) -> Option<PendingFile> {
        // Phase 3 will drive `Outputs` and `Packet` from VideoToolbox/AudioToolbox callbacks.
        let _ = (
            Outputs::take_keyframe_request,
            |o: &mut Outputs, p: Packet, f: fn() -> Result<MediaFormat, String>| o.video(p, f),
            Outputs::audio,
            Outputs::record_error,
            |p: &Packet| (p.data.len(), p.key),
        );
        None
    }
}
