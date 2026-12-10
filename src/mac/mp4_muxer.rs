//! Pure-Rust fragmented MP4 muxer compatible with `crate::mp4::defragment` and `crate::mp4::repair`.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::media::{Muxer, Packet};

const MOVIE_TIMESCALE: u32 = 10_000_000;
const VIDEO_TIMESCALE: u32 = 10_000_000;
const FRAGMENT_TARGET_100NS: i64 = 5_000_000; // 500 ms
const FRAGMENT_KEY_ALIGN_100NS: i64 = 2_500_000; // 250 ms
const FRAGMENT_MAX_BYTES: usize = 16 * 1024 * 1024;
const AUDIO_ONLY_FLUSH_SAMPLES: usize = 24; // ~512 ms at 1024 samples / 48 kHz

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

struct BufferedSample {
    data: Arc<[u8]>,
    duration: u32,
    key: bool,
}

struct Mp4State {
    file: Option<File>,
    fragment_seq: u32,
    video_decode_time: u64,
    audio_decode_time: u64,
    video_samples: Vec<BufferedSample>,
    audio_samples: Vec<BufferedSample>,
    fragment_video_dur_100ns: i64,
    fragment_bytes: usize,
    finished: bool,
}

pub struct Mp4 {
    path: PathBuf,
    start: i64,
    audio_rate: Option<u32>,
    state: Mutex<Mp4State>,
}

impl Muxer for Mp4 {
    type Format = MediaFormat;

    fn create(
        path: &Path,
        video: &Self::Format,
        audio: Option<&Self::Format>,
        start: i64,
    ) -> Result<Self, String> {
        let (width, height, avcc) = match video {
            MediaFormat::Video {
                width,
                height,
                avcc,
            } if *width > 0 && *height > 0 && !avcc.is_empty() => {
                (*width, *height, avcc.as_slice())
            }
            _ => return Err("invalid video format for MP4 muxer".to_owned()),
        };

        let audio_info = match audio {
            Some(MediaFormat::Audio {
                sample_rate,
                channels,
                asc,
            }) if *sample_rate > 0 && *channels > 0 && !asc.is_empty() => {
                Some((*sample_rate, *channels, asc.as_slice()))
            }
            Some(_) => return Err("invalid audio format for MP4 muxer".to_owned()),
            None => None,
        };

        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .map_err(|e| e.to_string())?;
        file.try_lock().map_err(|e| e.to_string())?;

        let mut header = Vec::with_capacity(1024);
        header.extend_from_slice(&build_ftyp());
        header.extend_from_slice(&build_init_moov(width, height, avcc, audio_info));
        file.write_all(&header).map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;

        Ok(Self {
            path: path.to_path_buf(),
            start,
            audio_rate: audio_info.map(|(rate, _, _)| rate),
            state: Mutex::new(Mp4State {
                file: Some(file),
                fragment_seq: 0,
                video_decode_time: 0,
                audio_decode_time: 0,
                video_samples: Vec::new(),
                audio_samples: Vec::new(),
                fragment_video_dur_100ns: 0,
                fragment_bytes: 0,
                finished: false,
            }),
        })
    }

    fn write(&self, video: bool, packet: &Packet) -> Result<(), String> {
        let Some(rel_time) = packet.time.checked_sub(self.start) else {
            return Ok(());
        };
        if rel_time < 0 || (!video && self.audio_rate.is_none()) {
            return Ok(());
        }
        let sample_len =
            u32::try_from(packet.data.len()).map_err(|_| "MP4 sample exceeds 4 GiB".to_owned())?;
        if sample_len == 0 {
            return Ok(());
        }

        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.file.is_none() {
            return Err("MP4 file is already closed".to_owned());
        }

        if video {
            let should_flush_before = !state.video_samples.is_empty()
                && ((packet.key && state.fragment_video_dur_100ns >= FRAGMENT_KEY_ALIGN_100NS)
                    || state.fragment_video_dur_100ns >= FRAGMENT_TARGET_100NS
                    || state.fragment_bytes >= FRAGMENT_MAX_BYTES);
            if should_flush_before {
                flush_locked(&mut state)?;
            }

            let dur_100ns = packet.duration.max(1);
            let dur = dur_100ns.min(i64::from(u32::MAX)) as u32;
            state.fragment_video_dur_100ns =
                state.fragment_video_dur_100ns.saturating_add(dur_100ns);
            state.fragment_bytes = state.fragment_bytes.saturating_add(packet.data.len());
            state.video_samples.push(BufferedSample {
                data: packet.data.clone(),
                duration: dur,
                key: packet.key,
            });
        } else if let Some(rate) = self.audio_rate {
            let dur = ((packet.duration.max(1) as u128 * u128::from(rate) + 5_000_000) / 10_000_000)
                .clamp(1, u128::from(u32::MAX)) as u32;
            state.fragment_bytes = state.fragment_bytes.saturating_add(packet.data.len());
            state.audio_samples.push(BufferedSample {
                data: packet.data.clone(),
                duration: dur,
                key: true,
            });
            if state.video_samples.is_empty()
                && (state.audio_samples.len() >= AUDIO_ONLY_FLUSH_SAMPLES
                    || state.fragment_bytes >= FRAGMENT_MAX_BYTES)
            {
                flush_locked(&mut state)?;
            }
        }

        Ok(())
    }

    fn finish(self) -> Result<(), String> {
        {
            let mut state = self.state.lock().unwrap();
            let flush_res = flush_locked(&mut state);
            if let Some(mut file) = state.file.take() {
                let _ = file.flush();
                let _ = file.sync_data();
                drop(file);
            }
            state.finished = true;
            flush_res?;
        }
        crate::mp4::defragment(&self.path).map_err(|e| e.to_string())
    }
}

impl Drop for Mp4 {
    fn drop(&mut self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.finished {
            if state.file.is_some() {
                let _ = flush_locked(&mut state);
                if let Some(mut file) = state.file.take() {
                    let _ = file.flush();
                    let _ = file.sync_data();
                }
            }
            state.finished = true;
        }
    }
}

fn flush_locked(state: &mut Mp4State) -> Result<(), String> {
    if state.video_samples.is_empty() && state.audio_samples.is_empty() {
        return Ok(());
    }
    let Some(file) = state.file.as_mut() else {
        return Err("MP4 file is already closed".to_owned());
    };

    state.fragment_seq = state.fragment_seq.saturating_add(1);
    let seq = state.fragment_seq;

    let video_bytes: usize = state.video_samples.iter().map(|s| s.data.len()).sum();
    let audio_bytes: usize = state.audio_samples.iter().map(|s| s.data.len()).sum();
    let total_mdat_payload = video_bytes
        .checked_add(audio_bytes)
        .and_then(|n| n.checked_add(8))
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| "fragment mdat exceeds 4 GiB".to_owned())?;

    let mut moof_children = Vec::new();
    moof_children.extend_from_slice(&full_box(b"mfhd", 0, 0, &seq.to_be_bytes()));

    let mut video_data_offset_pos: Option<usize> = None;
    let mut audio_data_offset_pos: Option<usize> = None;

    if !state.video_samples.is_empty() {
        let (traf, rel_offset_pos) =
            build_traf(1, state.video_decode_time, &state.video_samples, true);
        video_data_offset_pos = Some(8 + moof_children.len() + rel_offset_pos);
        moof_children.extend_from_slice(&traf);
    }

    if !state.audio_samples.is_empty() {
        let (traf, rel_offset_pos) =
            build_traf(2, state.audio_decode_time, &state.audio_samples, false);
        audio_data_offset_pos = Some(8 + moof_children.len() + rel_offset_pos);
        moof_children.extend_from_slice(&traf);
    }

    let mut moof = box_bytes(b"moof", &moof_children);
    let moof_len = moof.len();

    if let Some(pos) = video_data_offset_pos {
        let offset = moof_len
            .checked_add(8)
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| "fragment trun data_offset exceeds i32::MAX".to_owned())?;
        moof[pos..pos + 4].copy_from_slice(&offset.to_be_bytes());
    }
    if let Some(pos) = audio_data_offset_pos {
        let offset = moof_len
            .checked_add(8)
            .and_then(|n| n.checked_add(video_bytes))
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| "fragment trun data_offset exceeds i32::MAX".to_owned())?;
        moof[pos..pos + 4].copy_from_slice(&offset.to_be_bytes());
    }

    let mut out = Vec::with_capacity(moof.len() + 8 + video_bytes + audio_bytes);
    out.extend_from_slice(&moof);
    out.extend_from_slice(&total_mdat_payload.to_be_bytes());
    out.extend_from_slice(b"mdat");
    for s in &state.video_samples {
        out.extend_from_slice(&s.data);
        state.video_decode_time = state
            .video_decode_time
            .saturating_add(u64::from(s.duration));
    }
    for s in &state.audio_samples {
        out.extend_from_slice(&s.data);
        state.audio_decode_time = state
            .audio_decode_time
            .saturating_add(u64::from(s.duration));
    }

    file.write_all(&out).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;

    state.video_samples.clear();
    state.audio_samples.clear();
    state.fragment_video_dur_100ns = 0;
    state.fragment_bytes = 0;
    Ok(())
}

/// Builds a `traf` box and returns `(box_bytes, offset_of_trun_data_offset_within_traf)`.
fn build_traf(
    track_id: u32,
    base_decode_time: u64,
    samples: &[BufferedSample],
    is_video: bool,
) -> (Vec<u8>, usize) {
    let mut traf_body = Vec::new();
    // tfhd: default-base-is-moof (0x02_0000)
    traf_body.extend_from_slice(&full_box(b"tfhd", 0, 0x02_0000, &track_id.to_be_bytes()));
    // tfdt: version 1 (64-bit baseMediaDecodeTime)
    traf_body.extend_from_slice(&full_box(b"tfdt", 1, 0, &base_decode_time.to_be_bytes()));

    let trun_flags: u32 = if is_video { 0x0701 } else { 0x0301 };
    let mut trun_body = Vec::with_capacity(8 + samples.len() * if is_video { 12 } else { 8 });
    trun_body.extend_from_slice(&(samples.len() as u32).to_be_bytes());
    // Placeholder for 32-bit signed data_offset (at offset 8+4+4 = 16 inside trun box)
    trun_body.extend_from_slice(&0i32.to_be_bytes());
    for s in samples {
        trun_body.extend_from_slice(&s.duration.to_be_bytes());
        trun_body.extend_from_slice(&(s.data.len() as u32).to_be_bytes());
        if is_video {
            let flags: u32 = if s.key { 0x0200_0000 } else { 0x0101_0000 };
            trun_body.extend_from_slice(&flags.to_be_bytes());
        }
    }

    // Within traf: 8-byte traf header + existing traf_body + 8-byte trun header + 4-byte ver/flags + 4-byte sample_count
    let data_offset_pos_in_traf = 8 + traf_body.len() + 8 + 4 + 4;
    traf_body.extend_from_slice(&full_box(b"trun", 0, trun_flags, &trun_body));

    (box_bytes(b"traf", &traf_body), data_offset_pos_in_traf)
}

fn box_bytes(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let size = u32::try_from(body.len().saturating_add(8)).expect("ISO BMFF box exceeds 4 GiB");
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

fn full_box(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut full_body = Vec::with_capacity(4 + body.len());
    let vf = (u32::from(version) << 24) | (flags & 0x00FF_FFFF);
    full_body.extend_from_slice(&vf.to_be_bytes());
    full_body.extend_from_slice(body);
    box_bytes(kind, &full_body)
}

fn build_ftyp() -> Vec<u8> {
    let mut body = Vec::with_capacity(20);
    body.extend_from_slice(b"mp42");
    body.extend_from_slice(&0u32.to_be_bytes());
    body.extend_from_slice(b"mp42");
    body.extend_from_slice(b"isom");
    body.extend_from_slice(b"avc1");
    box_bytes(b"ftyp", &body)
}

fn identity_matrix() -> [u8; 36] {
    let mut m = [0u8; 36];
    m[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    m[16..20].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    m[32..36].copy_from_slice(&0x4000_0000u32.to_be_bytes());
    m
}

fn build_init_moov(
    width: u32,
    height: u32,
    avcc: &[u8],
    audio: Option<(u32, u16, &[u8])>,
) -> Vec<u8> {
    let mut moov_body = Vec::new();
    let next_track_id: u32 = if audio.is_some() { 3 } else { 2 };
    moov_body.extend_from_slice(&build_mvhd(next_track_id));
    moov_body.extend_from_slice(&build_video_trak(width, height, avcc));
    if let Some((sample_rate, channels, asc)) = audio {
        moov_body.extend_from_slice(&build_audio_trak(sample_rate, channels, asc));
    }
    moov_body.extend_from_slice(&build_mvex(audio.is_some()));
    box_bytes(b"moov", &moov_body)
}

fn build_mvhd(next_track_id: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(96);
    body.extend_from_slice(&0u32.to_be_bytes()); // creation_time
    body.extend_from_slice(&0u32.to_be_bytes()); // modification_time
    body.extend_from_slice(&MOVIE_TIMESCALE.to_be_bytes()); // timescale
    body.extend_from_slice(&0u32.to_be_bytes()); // duration
    body.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
    body.extend_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
    body.extend_from_slice(&[0u8; 10]); // reserved
    body.extend_from_slice(&identity_matrix());
    body.extend_from_slice(&[0u8; 24]); // pre_defined
    body.extend_from_slice(&next_track_id.to_be_bytes());
    full_box(b"mvhd", 0, 0, &body)
}

fn build_tkhd(track_id: u32, width: u32, height: u32, is_audio: bool) -> Vec<u8> {
    let mut body = Vec::with_capacity(80);
    body.extend_from_slice(&0u32.to_be_bytes()); // creation_time
    body.extend_from_slice(&0u32.to_be_bytes()); // modification_time
    body.extend_from_slice(&track_id.to_be_bytes());
    body.extend_from_slice(&0u32.to_be_bytes()); // reserved
    body.extend_from_slice(&0u32.to_be_bytes()); // duration
    body.extend_from_slice(&[0u8; 8]); // reserved
    body.extend_from_slice(&0u16.to_be_bytes()); // layer
    body.extend_from_slice(&0u16.to_be_bytes()); // alternate_group
    body.extend_from_slice(&(if is_audio { 0x0100u16 } else { 0u16 }).to_be_bytes()); // volume
    body.extend_from_slice(&0u16.to_be_bytes()); // reserved
    body.extend_from_slice(&identity_matrix());
    body.extend_from_slice(&(width << 16).to_be_bytes());
    body.extend_from_slice(&(height << 16).to_be_bytes());
    // flags: 0x0003 = track_enabled | track_in_movie
    full_box(b"tkhd", 0, 0x03, &body)
}

fn build_mdhd(timescale: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(20);
    body.extend_from_slice(&0u32.to_be_bytes()); // creation_time
    body.extend_from_slice(&0u32.to_be_bytes()); // modification_time
    body.extend_from_slice(&timescale.to_be_bytes());
    body.extend_from_slice(&0u32.to_be_bytes()); // duration
    body.extend_from_slice(&0x55C4u16.to_be_bytes()); // language: "und"
    body.extend_from_slice(&0u16.to_be_bytes()); // pre_defined
    full_box(b"mdhd", 0, 0, &body)
}

fn build_hdlr(handler_type: &[u8; 4], name: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(20 + name.len());
    body.extend_from_slice(&0u32.to_be_bytes()); // pre_defined
    body.extend_from_slice(handler_type);
    body.extend_from_slice(&[0u8; 12]); // reserved
    body.extend_from_slice(name);
    full_box(b"hdlr", 0, 0, &body)
}

fn build_dinf() -> Vec<u8> {
    let url = full_box(b"url ", 0, 1, &[]);
    let mut dref_body = Vec::with_capacity(4 + url.len());
    dref_body.extend_from_slice(&1u32.to_be_bytes());
    dref_body.extend_from_slice(&url);
    box_bytes(b"dinf", &full_box(b"dref", 0, 0, &dref_body))
}

fn build_empty_stbl(stsd: Vec<u8>) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&stsd);
    body.extend_from_slice(&full_box(b"stts", 0, 0, &0u32.to_be_bytes()));
    body.extend_from_slice(&full_box(b"stsc", 0, 0, &0u32.to_be_bytes()));
    body.extend_from_slice(&full_box(b"stsz", 0, 0, &[0u8; 8]));
    body.extend_from_slice(&full_box(b"stco", 0, 0, &0u32.to_be_bytes()));
    box_bytes(b"stbl", &body)
}

fn build_video_trak(width: u32, height: u32, avcc: &[u8]) -> Vec<u8> {
    let mut avc1_body = Vec::with_capacity(78 + avcc.len() + 27);
    avc1_body.extend_from_slice(&[0u8; 6]); // reserved
    avc1_body.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    avc1_body.extend_from_slice(&[0u8; 16]); // pre_defined + reserved
    avc1_body.extend_from_slice(&(width as u16).to_be_bytes());
    avc1_body.extend_from_slice(&(height as u16).to_be_bytes());
    avc1_body.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // horizresolution 72 dpi
    avc1_body.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // vertresolution 72 dpi
    avc1_body.extend_from_slice(&0u32.to_be_bytes()); // reserved
    avc1_body.extend_from_slice(&1u16.to_be_bytes()); // frame_count
    avc1_body.extend_from_slice(&[0u8; 32]); // compressorname
    avc1_body.extend_from_slice(&0x0018u16.to_be_bytes()); // depth 24-bit
    avc1_body.extend_from_slice(&(-1i16).to_be_bytes()); // pre_defined
    avc1_body.extend_from_slice(&box_bytes(b"avcC", avcc));

    // BT.709 colr (nclx)
    let mut colr_body = Vec::with_capacity(11);
    colr_body.extend_from_slice(b"nclx");
    colr_body.extend_from_slice(&1u16.to_be_bytes()); // color_primaries: BT.709
    colr_body.extend_from_slice(&1u16.to_be_bytes()); // transfer_characteristics: BT.709
    colr_body.extend_from_slice(&1u16.to_be_bytes()); // matrix_coefficients: BT.709
    colr_body.push(0x00); // full_range_flag = 0 (limited range 16-235)
    avc1_body.extend_from_slice(&box_bytes(b"colr", &colr_body));

    let avc1 = box_bytes(b"avc1", &avc1_body);
    let mut stsd_body = Vec::with_capacity(4 + avc1.len());
    stsd_body.extend_from_slice(&1u32.to_be_bytes());
    stsd_body.extend_from_slice(&avc1);
    let stsd = full_box(b"stsd", 0, 0, &stsd_body);

    let vmhd = full_box(b"vmhd", 0, 1, &[0u8; 8]);
    let mut minf_body = Vec::new();
    minf_body.extend_from_slice(&vmhd);
    minf_body.extend_from_slice(&build_dinf());
    minf_body.extend_from_slice(&build_empty_stbl(stsd));
    let minf = box_bytes(b"minf", &minf_body);

    let mut mdia_body = Vec::new();
    mdia_body.extend_from_slice(&build_mdhd(VIDEO_TIMESCALE));
    mdia_body.extend_from_slice(&build_hdlr(b"vide", b"VideoHandler\0"));
    mdia_body.extend_from_slice(&minf);
    let mdia = box_bytes(b"mdia", &mdia_body);

    let mut trak_body = Vec::new();
    trak_body.extend_from_slice(&build_tkhd(1, width, height, false));
    trak_body.extend_from_slice(&mdia);
    box_bytes(b"trak", &trak_body)
}

fn build_audio_trak(sample_rate: u32, channels: u16, asc: &[u8]) -> Vec<u8> {
    let mut mp4a_body = Vec::with_capacity(64 + asc.len());
    mp4a_body.extend_from_slice(&[0u8; 6]); // reserved
    mp4a_body.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    mp4a_body.extend_from_slice(&[0u8; 8]); // reserved
    mp4a_body.extend_from_slice(&channels.to_be_bytes());
    mp4a_body.extend_from_slice(&16u16.to_be_bytes()); // samplesize
    mp4a_body.extend_from_slice(&0u16.to_be_bytes()); // pre_defined
    mp4a_body.extend_from_slice(&0u16.to_be_bytes()); // reserved
    mp4a_body.extend_from_slice(&(sample_rate << 16).to_be_bytes()); // 16.16 fixed-point
    mp4a_body.extend_from_slice(&build_esds(asc));

    let mp4a = box_bytes(b"mp4a", &mp4a_body);
    let mut stsd_body = Vec::with_capacity(4 + mp4a.len());
    stsd_body.extend_from_slice(&1u32.to_be_bytes());
    stsd_body.extend_from_slice(&mp4a);
    let stsd = full_box(b"stsd", 0, 0, &stsd_body);

    let smhd = full_box(b"smhd", 0, 0, &[0u8; 4]);
    let mut minf_body = Vec::new();
    minf_body.extend_from_slice(&smhd);
    minf_body.extend_from_slice(&build_dinf());
    minf_body.extend_from_slice(&build_empty_stbl(stsd));
    let minf = box_bytes(b"minf", &minf_body);

    let mut mdia_body = Vec::new();
    mdia_body.extend_from_slice(&build_mdhd(sample_rate));
    mdia_body.extend_from_slice(&build_hdlr(b"soun", b"SoundHandler\0"));
    mdia_body.extend_from_slice(&minf);
    let mdia = box_bytes(b"mdia", &mdia_body);

    let mut trak_body = Vec::new();
    trak_body.extend_from_slice(&build_tkhd(2, 0, 0, true));
    trak_body.extend_from_slice(&mdia);
    box_bytes(b"trak", &trak_body)
}

fn push_esds_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
        return;
    }
    let mut parts = [0u8; 4];
    let mut count = 0usize;
    let mut rem = len;
    loop {
        parts[count] = (rem & 0x7F) as u8;
        rem >>= 7;
        count += 1;
        if rem == 0 || count == 4 {
            break;
        }
    }
    for i in (0..count).rev() {
        let mut b = parts[i];
        if i > 0 {
            b |= 0x80;
        }
        out.push(b);
    }
}

fn esds_len_encoded_size(len: usize) -> usize {
    if len < 0x80 {
        1
    } else if len < 0x4000 {
        2
    } else if len < 0x20_0000 {
        3
    } else {
        4
    }
}

fn build_esds(asc: &[u8]) -> Vec<u8> {
    let dsi_payload_len = asc.len();
    let dsi_box_len = 1 + esds_len_encoded_size(dsi_payload_len) + dsi_payload_len;
    let dcd_payload_len = 13 + dsi_box_len;
    let dcd_box_len = 1 + esds_len_encoded_size(dcd_payload_len) + dcd_payload_len;
    let sl_box_len = 3;
    let es_payload_len = 3 + dcd_box_len + sl_box_len;

    let mut esds = Vec::with_capacity(1 + esds_len_encoded_size(es_payload_len) + es_payload_len);
    // ES_Descriptor (tag 0x03)
    esds.push(0x03);
    push_esds_len(&mut esds, es_payload_len);
    esds.extend_from_slice(&2u16.to_be_bytes()); // ES_ID
    esds.push(0x00); // flags

    // DecoderConfigDescriptor (tag 0x04)
    esds.push(0x04);
    push_esds_len(&mut esds, dcd_payload_len);
    esds.push(0x40); // objectTypeIndication: MPEG-4 Audio
    esds.push(0x15); // streamType: AudioStream (5 << 2 | 1)
    esds.extend_from_slice(&[0x00, 0x00, 0x00]); // bufferSizeDB
    esds.extend_from_slice(&192_000u32.to_be_bytes()); // maxBitrate
    esds.extend_from_slice(&192_000u32.to_be_bytes()); // avgBitrate

    // DecoderSpecificInfo (tag 0x05)
    esds.push(0x05);
    push_esds_len(&mut esds, dsi_payload_len);
    esds.extend_from_slice(asc);

    // SLConfigDescriptor (tag 0x06)
    esds.push(0x06);
    esds.push(0x01);
    esds.push(0x02);

    full_box(b"esds", 0, 0, &esds)
}

fn build_mvex(has_audio: bool) -> Vec<u8> {
    let mut body = Vec::new();
    let trex = |id: u32| {
        let mut t = Vec::with_capacity(20);
        t.extend_from_slice(&id.to_be_bytes());
        t.extend_from_slice(&1u32.to_be_bytes()); // default_sample_description_index
        t.extend_from_slice(&0u32.to_be_bytes()); // default_sample_duration
        t.extend_from_slice(&0u32.to_be_bytes()); // default_sample_size
        t.extend_from_slice(&0u32.to_be_bytes()); // default_sample_flags
        full_box(b"trex", 0, 0, &t)
    };
    body.extend_from_slice(&trex(1));
    if has_audio {
        body.extend_from_slice(&trex(2));
    }
    box_bytes(b"mvex", &body)
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(1);

    fn temp_mp4(name: &str) -> PathBuf {
        let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "obs-lite-muxer-{name}-{}-{id}.mp4",
            std::process::id()
        ))
    }

    fn top_level_boxes(data: &[u8]) -> Vec<(usize, usize, [u8; 4])> {
        let mut out = Vec::new();
        let mut at = 0;
        while at + 8 <= data.len() {
            let size = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
            assert!(
                size >= 8 && at + size <= data.len(),
                "bad box at {at}: size {size}"
            );
            let kind: [u8; 4] = data[at + 4..at + 8].try_into().unwrap();
            out.push((at, size, kind));
            at += size;
        }
        assert_eq!(at, data.len());
        out
    }

    fn sample_video_format() -> MediaFormat {
        MediaFormat::Video {
            width: 1280,
            height: 720,
            // Minimal valid AVCDecoderConfigurationRecord
            avcc: vec![
                0x01, 0x64, 0x00, 0x1F, 0xFF, 0xE1, 0x00, 0x04, 0x67, 0x64, 0x00, 0x1F, 0x01, 0x00,
                0x02, 0x68, 0xEE,
            ],
        }
    }

    fn sample_audio_format() -> MediaFormat {
        MediaFormat::Audio {
            sample_rate: 48_000,
            channels: 2,
            asc: vec![0x11, 0x90],
        }
    }

    #[test]
    fn fragmented_mp4_defragments_to_regular_mp4_and_locks_while_open() {
        let path = temp_mp4("regular");
        let video = sample_video_format();
        let audio = sample_audio_format();
        let start = 1_000_000i64;
        let muxer = Mp4::create(&path, &video, Some(&audio), start).unwrap();

        // While Mp4 holds try_lock(), crate::mp4::repair must fail with WouldBlock.
        let repair_while_open = crate::mp4::repair(&path);
        assert_eq!(
            repair_while_open.map_err(|e| e.kind()),
            Err(io::ErrorKind::WouldBlock),
            "repair must not touch an actively written recording"
        );

        // Audio before `start` must be skipped cleanly.
        muxer
            .write(
                false,
                &Packet {
                    data: vec![0xAA; 128].into(),
                    time: start - 200_000,
                    duration: 213_333,
                    key: true,
                },
            )
            .unwrap();

        // Write 1.5 seconds (45 frames at 30fps) + ~70 AAC frames across multiple ~500ms fragments.
        let frame_dur = 10_000_000 / 30;
        let audio_dur = 1024 * 10_000_000 / 48_000;
        let mut next_audio = start;
        for i in 0..45i64 {
            let t = start + i * frame_dur;
            while next_audio <= t {
                muxer
                    .write(
                        false,
                        &Packet {
                            data: vec![0x22; 160].into(),
                            time: next_audio,
                            duration: audio_dur,
                            key: true,
                        },
                    )
                    .unwrap();
                next_audio += audio_dur;
            }
            muxer
                .write(
                    true,
                    &Packet {
                        data: vec![
                            if i % 15 == 0 { 0x65 } else { 0x41 };
                            if i % 15 == 0 { 4096 } else { 512 }
                        ]
                        .into(),
                        time: t,
                        duration: frame_dur,
                        key: i % 15 == 0,
                    },
                )
                .unwrap();
        }

        // Before finish, verify ftyp + moov + moof/mdat structure on disk.
        muxer.finish().unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let boxes = top_level_boxes(&bytes);
        let kinds: Vec<[u8; 4]> = boxes.iter().map(|&(_, _, k)| k).collect();
        assert_eq!(kinds.first(), Some(b"ftyp"));
        assert_eq!(kinds.last(), Some(b"moov"));
        assert!(
            kinds.contains(b"free"),
            "old moov/moofs should become free padding: {kinds:?}"
        );
        assert!(
            !kinds.contains(b"moof"),
            "no moof boxes left after defragment: {kinds:?}"
        );
        assert_eq!(kinds.iter().filter(|k| *k == b"moov").count(), 1);

        // Verify avcC, colr, and esds atoms are preserved inside the final moov.
        let (_, _, _) = boxes.last().unwrap();
        let moov_slice = &bytes[boxes.last().unwrap().0..];
        assert!(moov_slice.windows(4).any(|w| w == b"avcC"));
        assert!(moov_slice.windows(4).any(|w| w == b"colr"));
        assert!(moov_slice.windows(4).any(|w| w == b"esds"));

        // Already defragmented -> repair returns Ok(false).
        assert!(!crate::mp4::repair(&path).unwrap());

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn crash_truncation_mid_fragment_recovers_all_prior_fragments() {
        let path = temp_mp4("crash");
        let video = sample_video_format();
        let audio = sample_audio_format();
        let muxer = Mp4::create(&path, &video, Some(&audio), 0).unwrap();

        // Write 3 seconds (90 frames at 30fps) -> ~6 fragments of 500ms each.
        let frame_dur = 10_000_000 / 30;
        let audio_dur = 1024 * 10_000_000 / 48_000;
        let mut next_audio = 0;
        for i in 0..90i64 {
            let t = i * frame_dur;
            while next_audio <= t {
                muxer
                    .write(
                        false,
                        &Packet {
                            data: vec![0x33; 120].into(),
                            time: next_audio,
                            duration: audio_dur,
                            key: true,
                        },
                    )
                    .unwrap();
                next_audio += audio_dur;
            }
            muxer
                .write(
                    true,
                    &Packet {
                        data: vec![0x55; 600].into(),
                        time: t,
                        duration: frame_dur,
                        key: i % 30 == 0,
                    },
                )
                .unwrap();
        }
        // Drop without finish() so the file stays fragmented.
        drop(muxer);

        let full_bytes = std::fs::read(&path).unwrap();
        let boxes = top_level_boxes(&full_bytes);
        let moofs: Vec<(usize, usize)> = boxes
            .iter()
            .filter(|&&(_, _, k)| &k == b"moof")
            .map(|&(at, sz, _)| (at, sz))
            .collect();
        assert!(
            moofs.len() >= 4,
            "expected at least 4 fragments, got {}",
            moofs.len()
        );

        // Simulate crash mid-way through the last fragment's mdat.
        let last_moof_at = moofs.last().unwrap().0;
        let last_moof_sz = moofs.last().unwrap().1;
        let truncate_at = last_moof_at + last_moof_sz + 16;
        assert!(truncate_at < full_bytes.len());

        {
            let f = OpenOptions::new().write(true).open(&path).unwrap();
            f.set_len(truncate_at as u64).unwrap();
        }

        // Defragment fails on truncated file, but repair recovers all complete prior fragments!
        assert!(crate::mp4::defragment(&path).is_err());
        assert!(
            crate::mp4::repair(&path).unwrap(),
            "repair should recover fragmented recording"
        );
        assert!(
            !crate::mp4::repair(&path).unwrap(),
            "second repair should find regular MP4"
        );

        let repaired = std::fs::read(&path).unwrap();
        let repaired_boxes = top_level_boxes(&repaired);
        assert_eq!(repaired_boxes.first().map(|b| b.2), Some(*b"ftyp"));
        assert_eq!(repaired_boxes.last().map(|b| b.2), Some(*b"moov"));
        assert!(!repaired_boxes.iter().any(|b| &b.2 == b"moof"));

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn esds_encodes_long_asc_with_multibyte_iso14496_lengths() {
        let asc = vec![0x11; 120];
        let esds_box = build_esds(&asc);
        // Full box header (12 bytes: 4 size + 4 'esds' + 4 version/flags)
        let body = &esds_box[12..];
        assert_eq!(body[0], 0x03); // ES_Descriptor
        // payload len > 127 => 2-byte expandable length with MSB set on first byte
        assert!(
            body[1] & 0x80 != 0,
            "expected continuation bit on ES_Descriptor length"
        );
        let es_len = (((body[1] & 0x7F) as usize) << 7) | (body[2] as usize);
        assert_eq!(3 + es_len, body.len());

        // DecoderConfigDescriptor starts at offset 3 + 3 = 6
        assert_eq!(body[6], 0x04);
        assert!(
            body[7] & 0x80 != 0,
            "expected continuation bit on DecoderConfigDescriptor length"
        );
        let dcd_len = (((body[7] & 0x7F) as usize) << 7) | (body[8] as usize);
        assert_eq!(dcd_len, 13 + 2 + 120);

        // DecoderSpecificInfo starts at offset 6 + 3 + 13 = 22
        assert_eq!(body[22], 0x05);
        assert_eq!(body[23], 120);
        assert_eq!(&body[24..24 + 120], asc.as_slice());
        assert_eq!(&body[24 + 120..], &[0x06, 0x01, 0x02]);
    }

    #[test]
    fn mp4_defragment_handles_offsets_past_4gib_with_co64() {
        use std::io::{Seek, SeekFrom};

        let path = temp_mp4("past-4gib");
        let video = sample_video_format();
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();

        let ftyp = build_ftyp();
        let moov = build_init_moov(
            1280,
            720,
            match &video {
                MediaFormat::Video { avcc, .. } => avcc,
                _ => unreachable!(),
            },
            None,
        );
        f.write_all(&ftyp).unwrap();
        f.write_all(&moov).unwrap();

        // Append a huge sparse `free` box (large 64-bit size box) pushing the fragment past 4 GiB.
        let pad_size: u64 = 0x1_0000_2000;
        let mut free_hdr = Vec::with_capacity(16);
        free_hdr.extend_from_slice(&1u32.to_be_bytes());
        free_hdr.extend_from_slice(b"free");
        free_hdr.extend_from_slice(&pad_size.to_be_bytes());
        f.write_all(&free_hdr).unwrap();
        f.seek(SeekFrom::Current((pad_size - 16) as i64)).unwrap();

        let sample = BufferedSample {
            data: vec![0x65; 256].into(),
            duration: 333_333,
            key: true,
        };
        let (traf, rel_pos) = build_traf(1, 0, &[sample], true);
        let mut moof_children = Vec::new();
        moof_children.extend_from_slice(&full_box(b"mfhd", 0, 0, &1u32.to_be_bytes()));
        let offset_pos = 8 + moof_children.len() + rel_pos;
        moof_children.extend_from_slice(&traf);
        let mut moof = box_bytes(b"moof", &moof_children);
        let data_offset = (moof.len() + 8) as i32;
        moof[offset_pos..offset_pos + 4].copy_from_slice(&data_offset.to_be_bytes());

        f.write_all(&moof).unwrap();
        f.write_all(&((8 + 256) as u32).to_be_bytes()).unwrap();
        f.write_all(b"mdat").unwrap();
        f.write_all(&vec![0x65; 256]).unwrap();
        f.flush().unwrap();
        drop(f);

        crate::mp4::defragment(&path).unwrap();
        assert!(!crate::mp4::repair(&path).unwrap());

        // Inspect trailing moov box to verify co64 is emitted for >4 GiB chunk offset.
        use std::io::Read;
        let mut f = File::open(&path).unwrap();
        let file_len = f.metadata().unwrap().len();
        f.seek(SeekFrom::Start(file_len.saturating_sub(4096)))
            .unwrap();
        let mut tail = Vec::new();
        f.read_to_end(&mut tail).unwrap();
        assert!(
            tail.windows(4).any(|w| w == b"co64"),
            "expected co64 chunk offset box for >4 GiB MP4"
        );
        drop(f);
        std::fs::remove_file(&path).unwrap();
    }
}
