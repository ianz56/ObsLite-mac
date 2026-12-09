//! Pure-Rust fragmented MP4 muxer skeleton compatible with `crate::mp4::repair`.

use std::path::{Path, PathBuf};

use crate::media::{Muxer, Packet};

#[derive(Clone, Debug)]
pub enum MediaFormat {
    Video {
        width: u32,
        height: u32,
        avcc: Vec<u8>,
    },
    Audio {
        sample_rate: u32,
        channels: u16,
        asc: Vec<u8>,
    },
}

pub struct Mp4 {
    path: PathBuf,
}

impl Muxer for Mp4 {
    type Format = MediaFormat;

    fn create(
        _path: &Path,
        _video: &Self::Format,
        _audio: Option<&Self::Format>,
        _start: i64,
    ) -> Result<Self, String> {
        Err("macOS MP4 muxer is not implemented yet".to_owned())
    }

    fn write(&self, _video: bool, _packet: &Packet) -> Result<(), String> {
        Err("macOS MP4 muxer is not implemented yet".to_owned())
    }

    fn finish(self) -> Result<(), String> {
        crate::mp4::defragment(&self.path).map_err(|e| e.to_string())
    }
}
