//! AVFoundation camera capture skeleton.

use crate::camera::{CameraDevice, CameraShared};

pub const OPENING_ASKS_USER: bool = true;

pub fn list_devices() -> Vec<CameraDevice> {
    Vec::new()
}

pub fn capture(
    _device: &str,
    _shared: &CameraShared,
    _repaint: Option<&eframe::egui::Context>,
) -> Result<(), String> {
    // Phase 4 will select modes via `best_mode` and deliver frames via `CameraShared`.
    let _ = (
        CameraShared::set_opened,
        CameraShared::deliver,
        |modes: [(u32, u32, f64); 0]| crate::camera::best_mode(modes),
    );
    Err("AVFoundation camera capture is not implemented yet".to_owned())
}
