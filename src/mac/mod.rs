//! macOS implementation: ScreenCaptureKit, VideoToolbox, Core Audio, AVFoundation, Carbon, and AppKit.

pub mod audio;
pub mod camera;
pub mod capture;
pub mod encoder;
#[allow(dead_code)]
mod ffi;
pub mod hotkeys;
#[allow(dead_code)]
mod mp4_muxer;
pub mod sys;
