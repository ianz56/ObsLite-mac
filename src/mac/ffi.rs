//! C-ABI FFI bindings matching `native/macos/bridge.h`.

use std::ffi::{c_char, c_void};

pub type ObsMacDisplayCb = unsafe extern "C" fn(
    ctx: *mut c_void,
    display_id: u32,
    width_px: u32,
    height_px: u32,
    is_main: bool,
    name: *const c_char,
);

pub type ObsMacWindowCb = unsafe extern "C" fn(
    ctx: *mut c_void,
    window_id: u32,
    pid: u32,
    title: *const c_char,
    app_name: *const c_char,
);

pub type ObsMacAudioAppCb =
    unsafe extern "C" fn(ctx: *mut c_void, pid: u32, exe_name: *const c_char, title: *const c_char);

pub type ObsMacCameraCb =
    unsafe extern "C" fn(ctx: *mut c_void, unique_id: *const c_char, name: *const c_char);

pub type ObsMacMicDeviceCb =
    unsafe extern "C" fn(ctx: *mut c_void, uid: *const c_char, name: *const c_char);

pub type ObsMacVideoFrameCb = unsafe extern "C" fn(
    ctx: *mut c_void,
    bgra_ptr: *const u8,
    stride: usize,
    width: u32,
    height: u32,
);

pub type ObsMacStreamEndedCb =
    unsafe extern "C" fn(ctx: *mut c_void, error_nullable: *const c_char);

pub type ObsMacAudioSamplesCb =
    unsafe extern "C" fn(ctx: *mut c_void, interleaved_48k_stereo: *const f32, float_count: usize);

pub type ObsMacCameraOpenedCb = unsafe extern "C" fn(ctx: *mut c_void);

pub type ObsMacVideoPacketCb = unsafe extern "C" fn(
    ctx: *mut c_void,
    data: *const u8,
    len: usize,
    pts_100ns: i64,
    dur_100ns: i64,
    is_key: bool,
    avcc_nullable: *const u8,
    avcc_len: usize,
);

pub type ObsMacAudioPacketCb = unsafe extern "C" fn(
    ctx: *mut c_void,
    data: *const u8,
    len: usize,
    pts_100ns: i64,
    dur_100ns: i64,
);

pub type ObsMacHotkeyEventCb = unsafe extern "C" fn(ctx: *mut c_void, hotkey_id: u32, down: bool);

unsafe extern "C" {
    pub fn obs_mac_free_string(ptr: *mut c_char);
    pub fn obs_mac_free_bytes(ptr: *mut u8);

    pub fn obs_mac_list_displays(ctx: *mut c_void, cb: ObsMacDisplayCb);
    pub fn obs_mac_list_windows(ctx: *mut c_void, cb: ObsMacWindowCb);
    pub fn obs_mac_list_audio_apps(ctx: *mut c_void, cb: ObsMacAudioAppCb);
    pub fn obs_mac_window_open(window_id: u32) -> bool;
    pub fn obs_mac_list_cameras(ctx: *mut c_void, cb: ObsMacCameraCb);
    pub fn obs_mac_list_mic_devices(ctx: *mut c_void, cb: ObsMacMicDeviceCb);

    pub fn obs_mac_screen_permission_preflight() -> bool;
    pub fn obs_mac_screen_permission_request() -> bool;
    pub fn obs_mac_sc_start(
        display_id: u32,
        window_id: u32,
        fps: u32,
        cursor: bool,
        exclude_self: bool,
        ctx: *mut c_void,
        on_frame: ObsMacVideoFrameCb,
        on_ended: ObsMacStreamEndedCb,
        err_out: *mut *mut c_char,
    ) -> *mut c_void;
    pub fn obs_mac_sc_stop(handle: *mut c_void);
    pub fn obs_mac_sc_destroy(handle: *mut c_void);

    pub fn obs_mac_mic_start(
        device_uid_nullable: *const c_char,
        ctx: *mut c_void,
        on_samples: ObsMacAudioSamplesCb,
        on_ended: ObsMacStreamEndedCb,
        err_out: *mut *mut c_char,
    ) -> *mut c_void;
    pub fn obs_mac_mic_stop(handle: *mut c_void);
    pub fn obs_mac_mic_destroy(handle: *mut c_void);

    pub fn obs_mac_sc_audio_start(
        mode: i32,
        target_pid: u32,
        ctx: *mut c_void,
        on_samples: ObsMacAudioSamplesCb,
        on_ended: ObsMacStreamEndedCb,
        err_out: *mut *mut c_char,
    ) -> *mut c_void;
    pub fn obs_mac_sc_audio_stop(handle: *mut c_void);
    pub fn obs_mac_sc_audio_destroy(handle: *mut c_void);
    pub fn obs_mac_test_resample_run(
        sample_rate: f64,
        channels: u32,
        bits_per_channel: u32,
        is_float: bool,
        is_non_interleaved: bool,
        raw_bytes: *const u8,
        total_bytes: usize,
        chunk_frames: usize,
        ctx: *mut c_void,
        on_samples: ObsMacAudioSamplesCb,
    ) -> bool;

    pub fn obs_mac_camera_start(
        unique_id: *const c_char,
        ctx: *mut c_void,
        on_opened: ObsMacCameraOpenedCb,
        on_frame: ObsMacVideoFrameCb,
        on_ended: ObsMacStreamEndedCb,
        err_out: *mut *mut c_char,
    ) -> *mut c_void;
    pub fn obs_mac_camera_stop(handle: *mut c_void);
    pub fn obs_mac_camera_destroy(handle: *mut c_void);

    pub fn obs_mac_vt_create(
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        fps: u32,
        bitrate: u32,
        ctx: *mut c_void,
        on_packet: ObsMacVideoPacketCb,
        encoder_name_out: *mut *mut c_char,
        err_out: *mut *mut c_char,
    ) -> *mut c_void;
    pub fn obs_mac_vt_create_with_mode(
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        fps: u32,
        bitrate: u32,
        mode: i32,
        ctx: *mut c_void,
        on_packet: ObsMacVideoPacketCb,
        status_out: *mut i32,
        encoder_name_out: *mut *mut c_char,
        err_out: *mut *mut c_char,
    ) -> *mut c_void;
    pub fn obs_mac_vt_backend_status(handle: *mut c_void) -> i32;
    pub fn obs_mac_vt_encode_bgra(
        handle: *mut c_void,
        bgra: *const u8,
        stride: usize,
        pts_100ns: i64,
        dur_100ns: i64,
        force_key: bool,
        err_out: *mut *mut c_char,
    ) -> bool;
    pub fn obs_mac_vt_repeat_last(
        handle: *mut c_void,
        pts_100ns: i64,
        dur_100ns: i64,
        force_key: bool,
        err_out: *mut *mut c_char,
    ) -> bool;
    pub fn obs_mac_vt_flush(handle: *mut c_void, err_out: *mut *mut c_char) -> bool;
    pub fn obs_mac_vt_destroy(handle: *mut c_void);

    pub fn obs_mac_aac_create(
        bitrate: u32,
        ctx: *mut c_void,
        on_packet: ObsMacAudioPacketCb,
        magic_cookie_out: *mut *mut u8,
        magic_cookie_len_out: *mut usize,
        err_out: *mut *mut c_char,
    ) -> *mut c_void;
    pub fn obs_mac_aac_encode_s16(
        handle: *mut c_void,
        pcm_s16le: *const u8,
        byte_len: usize,
        err_out: *mut *mut c_char,
    ) -> bool;
    pub fn obs_mac_aac_flush(handle: *mut c_void, err_out: *mut *mut c_char) -> bool;
    pub fn obs_mac_aac_destroy(handle: *mut c_void);
    pub fn obs_mac_verify_mp4_avfoundation(
        path: *const c_char,
        video_frames_out: *mut u32,
        audio_buffers_out: *mut u32,
        duration_ms_out: *mut u64,
        err_out: *mut *mut c_char,
    ) -> bool;

    pub fn obs_mac_hotkeys_create(
        ctx: *mut c_void,
        on_event: ObsMacHotkeyEventCb,
        err_out: *mut *mut c_char,
    ) -> *mut c_void;
    pub fn obs_mac_hotkeys_register(
        handle: *mut c_void,
        id: u32,
        key_code: u32,
        carbon_mods: u32,
    ) -> bool;
    pub fn obs_mac_hotkeys_unregister_all(handle: *mut c_void);
    pub fn obs_mac_hotkeys_destroy(handle: *mut c_void);

    pub fn obs_mac_window_exclude_from_capture(ns_view_or_window: *mut c_void, exclude: bool);
    pub fn obs_mac_set_dock_visible(ns_view_or_window: *mut c_void, visible: bool);
    pub fn obs_mac_activate_window(ns_view_or_window: *mut c_void);
    pub fn obs_mac_flash(text: *const c_char, on: bool);
    pub fn obs_mac_notify(text: *const c_char);
    pub fn obs_mac_open_folder(path: *const c_char);
    pub fn obs_mac_show_in_folder(path: *const c_char);
    pub fn obs_mac_preferred_language() -> *mut c_char;
    pub fn obs_mac_cjk_font_path(
        lang_kind: i32,
        path_out: *mut *mut c_char,
        index_out: *mut u32,
    ) -> bool;
}
