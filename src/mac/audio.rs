//! Core Audio microphone and ScreenCaptureKit system/app audio capture skeleton.

use std::error::Error;

use crate::audio::{Device, InputKind, InputShared};

pub fn list_devices(_kind: InputKind) -> Vec<Device> {
    Vec::new()
}

pub fn capture(
    _kind: InputKind,
    _device_id: Option<&str>,
    _shared: &InputShared,
) -> Result<(), Box<dyn Error>> {
    // Phase 4 will deliver 48 kHz interleaved stereo samples via `InputShared::deliver`.
    let _ = InputShared::deliver;
    Err("macOS audio capture is not implemented yet".into())
}
