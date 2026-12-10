#ifndef OBS_LITE_MAC_BRIDGE_H
#define OBS_LITE_MAC_BRIDGE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Memory helpers
void obs_mac_free_string(char* ptr);
void obs_mac_free_bytes(uint8_t* ptr);

// Enumeration
typedef void (*ObsMacDisplayCb)(
    void* ctx,
    uint32_t display_id,
    uint32_t width_px,
    uint32_t height_px,
    bool is_main,
    const char* name
);
void obs_mac_list_displays(void* ctx, ObsMacDisplayCb cb);

typedef void (*ObsMacWindowCb)(
    void* ctx,
    uint32_t window_id,
    uint32_t pid,
    const char* title,
    const char* app_name
);
void obs_mac_list_windows(void* ctx, ObsMacWindowCb cb);

typedef void (*ObsMacAudioAppCb)(
    void* ctx,
    uint32_t pid,
    const char* exe_name,
    const char* title
);
void obs_mac_list_audio_apps(void* ctx, ObsMacAudioAppCb cb);

bool obs_mac_window_open(uint32_t window_id);

typedef void (*ObsMacCameraCb)(void* ctx, const char* unique_id, const char* name);
void obs_mac_list_cameras(void* ctx, ObsMacCameraCb cb);

typedef void (*ObsMacMicDeviceCb)(void* ctx, const char* uid, const char* name);
void obs_mac_list_mic_devices(void* ctx, ObsMacMicDeviceCb cb);

// ScreenCaptureKit video capture
bool obs_mac_screen_permission_preflight(void);
bool obs_mac_screen_permission_request(void);

typedef void (*ObsMacVideoFrameCb)(
    void* ctx,
    const uint8_t* bgra_ptr,
    size_t stride,
    uint32_t width,
    uint32_t height
);
typedef void (*ObsMacStreamEndedCb)(void* ctx, const char* error_nullable);

void* obs_mac_sc_start(
    uint32_t display_id,
    uint32_t window_id,
    uint32_t fps,
    bool cursor,
    bool exclude_self,
    void* ctx,
    ObsMacVideoFrameCb on_frame,
    ObsMacStreamEndedCb on_ended,
    char** err_out
);
void obs_mac_sc_stop(void* handle);
void obs_mac_sc_destroy(void* handle);

// Audio capture (Core Audio Mic + SCK System/App Audio)
typedef void (*ObsMacAudioSamplesCb)(
    void* ctx,
    const float* interleaved_48k_stereo,
    size_t float_count
);

void* obs_mac_mic_start(
    const char* device_uid_nullable,
    void* ctx,
    ObsMacAudioSamplesCb on_samples,
    ObsMacStreamEndedCb on_ended,
    char** err_out
);
void obs_mac_mic_stop(void* handle);
void obs_mac_mic_destroy(void* handle);

void* obs_mac_sc_audio_start(
    int32_t mode, /* 0=System, 1=SystemExceptPid, 2=AppPid */
    uint32_t target_pid,
    void* ctx,
    ObsMacAudioSamplesCb on_samples,
    ObsMacStreamEndedCb on_ended,
    char** err_out
);
void obs_mac_sc_audio_stop(void* handle);
void obs_mac_sc_audio_destroy(void* handle);
bool obs_mac_test_resample_run(
    double sample_rate,
    uint32_t channels,
    uint32_t bits_per_channel,
    bool is_float,
    bool is_non_interleaved,
    const uint8_t* raw_bytes,
    size_t total_bytes,
    size_t chunk_frames,
    void* ctx,
    ObsMacAudioSamplesCb on_samples
);

// Camera (AVCaptureSession)
typedef void (*ObsMacCameraOpenedCb)(void* ctx);

void* obs_mac_camera_start(
    const char* unique_id,
    void* ctx,
    ObsMacCameraOpenedCb on_opened,
    ObsMacVideoFrameCb on_frame,
    ObsMacStreamEndedCb on_ended,
    char** err_out
);
void obs_mac_camera_stop(void* handle);
void obs_mac_camera_destroy(void* handle);

// VideoToolbox H.264 & AudioToolbox AAC
typedef void (*ObsMacVideoPacketCb)(
    void* ctx,
    const uint8_t* data,
    size_t len,
    int64_t pts_100ns,
    int64_t dur_100ns,
    bool is_key,
    const uint8_t* avcc_nullable,
    size_t avcc_len
);

void* obs_mac_vt_create(
    uint32_t in_w,
    uint32_t in_h,
    uint32_t out_w,
    uint32_t out_h,
    uint32_t fps,
    uint32_t bitrate,
    void* ctx,
    ObsMacVideoPacketCb on_packet,
    char** encoder_name_out,
    char** err_out
);
void* obs_mac_vt_create_with_mode(
    uint32_t in_w,
    uint32_t in_h,
    uint32_t out_w,
    uint32_t out_h,
    uint32_t fps,
    uint32_t bitrate,
    int32_t mode,
    void* ctx,
    ObsMacVideoPacketCb on_packet,
    int32_t* status_out,
    char** encoder_name_out,
    char** err_out
);
int32_t obs_mac_vt_backend_status(void* handle);
bool obs_mac_vt_encode_bgra(
    void* handle,
    const uint8_t* bgra,
    size_t stride,
    int64_t pts_100ns,
    int64_t dur_100ns,
    bool force_key,
    char** err_out
);
bool obs_mac_vt_repeat_last(
    void* handle,
    int64_t pts_100ns,
    int64_t dur_100ns,
    bool force_key,
    char** err_out
);
bool obs_mac_vt_flush(void* handle, char** err_out);
void obs_mac_vt_destroy(void* handle);

typedef void (*ObsMacAudioPacketCb)(
    void* ctx,
    const uint8_t* data,
    size_t len,
    int64_t pts_100ns,
    int64_t dur_100ns
);

void* obs_mac_aac_create(
    uint32_t bitrate,
    void* ctx,
    ObsMacAudioPacketCb on_packet,
    uint8_t** magic_cookie_out,
    size_t* magic_cookie_len_out,
    char** err_out
);
bool obs_mac_aac_encode_s16(
    void* handle,
    const uint8_t* pcm_s16le,
    size_t byte_len,
    char** err_out
);
bool obs_mac_aac_flush(void* handle, char** err_out);
void obs_mac_aac_destroy(void* handle);
bool obs_mac_verify_mp4_avfoundation(
    const char* path,
    uint32_t* video_frames_out,
    uint32_t* audio_buffers_out,
    uint64_t* duration_ms_out,
    char** err_out
);

// Carbon Hotkeys & OS Integration
typedef void (*ObsMacHotkeyEventCb)(void* ctx, uint32_t hotkey_id, bool down);

void* obs_mac_hotkeys_create(
    void* ctx,
    ObsMacHotkeyEventCb on_event,
    char** err_out
);
bool obs_mac_hotkeys_register(
    void* handle,
    uint32_t id,
    uint32_t key_code,
    uint32_t carbon_mods
);
void obs_mac_hotkeys_unregister_all(void* handle);
void obs_mac_hotkeys_destroy(void* handle);

void obs_mac_window_exclude_from_capture(void* ns_view_or_window, bool exclude);
void obs_mac_set_dock_visible(void* ns_view_or_window, bool visible);
void obs_mac_activate_window(void* ns_view_or_window);
void obs_mac_flash(const char* text, bool on);
void obs_mac_notify(const char* text);
void obs_mac_open_folder(const char* path);
void obs_mac_show_in_folder(const char* path);
char* obs_mac_preferred_language(void);
bool obs_mac_cjk_font_path(
    int32_t lang_kind, /* 0=ja, 1=zh-Hans, 2=zh-Hant */
    char** path_out,
    uint32_t* index_out
);

#ifdef __cplusplus
}
#endif

#endif // OBS_LITE_MAC_BRIDGE_H
