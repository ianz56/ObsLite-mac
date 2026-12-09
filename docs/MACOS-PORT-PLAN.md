# Obs Lite macOS Port Plan (`docs/MACOS-PORT-PLAN.md`)

**Status:** Phases 0–7 Complete — **Implemented** (Intel host + universal `.app`/`.dmg` packaging **Tested**; physical Apple Silicon runtime & interactive GUI peripherals **Not yet tested**)  
**Target repository:** `https://github.com/ianz56/ObsLite-mac.git` (`origin`)  
**Upstream reference (read-only):** `https://github.com/25Dark25/ObsLite.git` (`upstream`, `no_push`)  
**Development branch:** `feature/macos-port` (starting SHA: `e2a65f8`, Obs Lite `0.9.9`)  
**Target OS & Architectures:** macOS `13.0+` (`x86_64-apple-darwin` + `aarch64-apple-darwin`, universal Mach-O `.app` & `.dmg`)

---

## 1. Verified Repository, Toolchain & Git Workflow

### 1.1 Repository Verification (Checked on Host)
- `git branch --show-current`: `feature/macos-port`
- `git rev-parse --short HEAD`: `e2a65f8`
- `git remote -v`:
  - `origin`: `https://github.com/ianz56/ObsLite-mac.git` (fetch & push)
  - `upstream`: `https://github.com/25Dark25/ObsLite.git` (fetch only, `no_push`)
- Local toolchain verified on macOS host:
  - Rust edition `2024`, MSRV `1.95` (`Cargo.toml`), verified locally with `rustc 1.100.1 (20ddd0171 2026-11-25)`
  - Swift compiler: `Apple Swift version 6.3.3` (`swiftlang-6.3.3.1.3 clang-2100.1.1.101`)
  - SDK: CommandLineTools `MacOSX.sdk` version `26.5` (`/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk`)

### 1.2 Git & Scope Rules
1. All work happens exclusively on branch `feature/macos-port` in the `ianz56/ObsLite-mac` fork.
2. Never modify `main`, never push commits/tags/releases to `upstream`, and never force-push.
3. Never alter Windows (`src/win/`, `installer/`) or Linux (`src/linux/`, `packaging/flatpak/`) implementations or workflows (`.github/workflows/ci.yml`, `.github/workflows/release-build.yml`) merely to make macOS compile.
4. Preserve the `src/i18n.rs` invariant: `i18n::every_table_translates_every_text_with_the_same_holes` scans **every** `.rs` file under `src/` (excluding `src/i18n.rs` and `src/i18n/*.rs`) for `tr!(...)` calls and requires all 9 translation tables (`de`, `fr`, `it`, `pl`, `pt_br`, `ru`, `ja`, `zh_hans`, `zh_hant`) to contain every English literal with matching `{}`/`{:.N}` format holes and zero unused keys. Any new `tr!` strings introduced for macOS must update all 9 translation tables in the same commit, or reuse existing `tr!` literals.

---

## 2. `crate::platform` Contract Matrix & Shared Wiring

`src/main.rs` aliases the OS backend module to `crate::platform`:
- `#[cfg(target_os = "linux")] mod linux; use linux as platform;`
- `#[cfg(windows)] mod win; use win as platform;`
- **New:** `#[cfg(target_os = "macos")] mod mac; use mac as platform;`

`src/mac/mod.rs` exports the six platform submodules required by shared code:
`pub mod audio; pub mod camera; pub mod capture; pub mod encoder; pub mod hotkeys; pub mod sys;` (plus private `mod ffi;` and `mod mp4_muxer;`).

### 2.1 `crate::platform::capture` (`src/mac/capture.rs`)

| Symbol | Exact Signature & Types | Call Sites & Threading | Semantics & Error Contract | macOS Implementation Mapping |
|---|---|---|---|---|
| `list_sources` | `pub fn list_sources() -> Vec<Source>` | `capture.rs:10` -> `app.rs` (`refresh_source_list`, `pick_saved_source`, `+` menu). Called on UI thread; must not block indefinitely. | Returns `Vec<Source>` (`SourceId::Monitor(isize)` / `SourceId::Window(isize)`). Primary display **must** come first (`CGDisplayIsMain`). Returns empty `Vec` on error/denied permission. | Query `SCShareableContent` on a dedicated non-main queue with bounded wait (e.g. `DispatchSemaphore`, <= 2s). Match own process via `app.processID == getpid()` (**not** macOS 14.0+ `currentProcess`). Label monitors with `tr!("Pantalla {} ({}×{}) {}", "Display {} ({}×{}) {}", ...)` using Retina pixel dimensions; label top-level onscreen windows (excluding own PID, empty titles, desktop/menubar chrome) as `"{title} — {app_name}"` to preserve `app.rs::window_app`. |
| `list_audio_apps` | `pub fn list_audio_apps() -> Vec<AudioApp>` | `capture.rs:10` -> `app.rs` (`+` › Application Audio Capture, `start_app_audio`). | Returns sorted `Vec<AudioApp>` (`pid: u32`, `exe: String`, `title: String`), excluding own PID. | Enumerate running GUI apps via `NSRunningApplication` / `SCShareableContent` (`exe` = bundle/executable name, `pid` = `processIdentifier`). |
| `window_open` | `pub fn window_open(id: isize) -> bool` | `capture.rs:11-12`, `app.rs:617,1245` (gated `#[cfg(any(windows, target_os = "macos"))]`). | Returns `true` while window ID exists. | Query `CGWindowListCopyWindowInfo(.optionIncludingWindow, CGWindowID(id))`; `true` if non-empty. |
| `Session` | `pub struct Session { pub shared: Arc<Shared>, ... }` | `capture.rs:10` -> `main.rs`, `app.rs`. `Send` (held in `App`; `Arc<Shared>` shared across threads). | `Drop` stops capture cleanly if not explicitly stopped. | Owns opaque `SCStream` handle (`*mut c_void`), `Arc<Shared>`, and callback context cleanup. |
| `Session::start` | `pub fn start(opts: SessionOptions, repaint: Option<eframe::egui::Context>) -> Result<Self, String>` | `main.rs:104`, `app.rs:631,853`. | Returns localized `Err(String)` if source is invalid, TCC Screen Recording permission is denied, or stream fails to start. | Configure `SCContentFilter` (display filter excluding own PID when `hide_from_capture` or window filter) and `SCStreamConfiguration` (`BGRA`, Retina pixel dimensions, `showsCursor = opts.cursor`, `minimumFrameInterval = 1/opts.fps`). Filter `SCStreamFrameInfo.status` to `.complete` only. |
| `Session::is_finished` | `pub fn is_finished(&self) -> bool` | `app.rs:1237,1240`. Polled on UI thread. | `true` once stream stops/errors (window closed, display disconnected, TCC revoked). | `AtomicBool` set from `SCStreamDelegate.stream(_:didStopWithError:)` callback. |
| `Session::source_size` | `pub fn source_size(&self) -> Option<(u32, u32)>` | `app.rs:1483`. Polled on UI thread. | `None` until first frame; returns `(width, height)` in pixels. | Read from `shared.last_frame` dimensions. |
| `Session::snapshot` | `pub fn snapshot(&self) -> Result<(u32, u32, Vec<u8>), String>` | `main.rs:152`, `app.rs:1017`. | Returns tightly packed opaque RGBA `(w, h, rgba)`, or `tr!("todavía no hay imagen de la fuente", "there is no image from the source yet")`. | Convert newest retained `BGRA` frame via `crate::capture::bgra_to_rgba` respecting `CVPixelBufferGetBytesPerRow`. |
| `Session::refresh_preview_if_needed` | `pub fn refresh_preview_if_needed(&self)` | `app.rs:2380` (gated `#[cfg(any(windows, target_os = "macos"))]`). | Non-blocking; refreshes preview from `last_frame` when `preview_stale` is true (frames arrived while hidden). | Downscale `last_frame` on background thread via `crate::capture::downscale` and request UI repaint. |
| `Session::stop` | `pub fn stop(mut self) -> (Option<Encoder>, Option<String>)` | `main.rs:166`, `app.rs:923,1241,2460`. | Synchronously stops stream, drains capture callbacks, takes `shared.encoder` & `shared.error`. | Calls `obs_mac_sc_stop` (`stopCapture` + serial `captureQueue.sync` barrier so zero callbacks run afterward). |
| `capture::Shared` | `preview`, `preview_width`, `preview_hidden`, `frames`, `clock`, `encoder_ready`, `encoder`, `outputs`, `sizes` | Accessed by `main.rs`, `app.rs`, capture callback, mixer, encoder threads. | `ensure_encoder` must **not** hold `shared.encoder` lock while initializing VideoToolbox/AudioToolbox. | Mirrors `win/capture.rs::Shared` layout plus `error`, `finished`, and `preview_stale`. |

### 2.2 `crate::platform::encoder` (`src/mac/encoder.rs` + `src/mac/mp4_muxer.rs`)

| Symbol | Exact Signature & Types | Call Sites & Threading | Semantics & Error Contract | macOS Implementation Mapping |
|---|---|---|---|---|
| `Outputs` | `pub type Outputs = crate::media::Outputs<Mp4>;` | `app.rs`, `main.rs`, `capture.rs`. | Shared recording + replay buffer router backed by `Mp4`. | Pure-Rust `Mp4` implementing `crate::media::Muxer`. `Mp4::create` acquires `File::try_lock()` so `mp4::repair` sees `WouldBlock`; `Mp4::finish` flushes, `sync_data()`, drops the `File`, then runs `crate::mp4::defragment(&self.path)`. |
| `PendingFile` | `pub type PendingFile = crate::media::PendingFile<Mp4>;` | `app.rs:23,898`. | Returned by `Encoder::finish()`, finalized off UI thread in `RecState::Saving`. | `crate::media::PendingFile<Mp4>`. |
| `Encoder` | `pub struct Encoder` (`Send + Sync`) | Created on first video frame when `record: Some(...)`; held in `Shared::encoder`. | `Drop` stops threads (`STOP_WAIT = 10s`) and finishes any open `PendingFile`. | Wraps `VTCompressionSession` (HW-preferred `RequireHardwareAcceleratedVideoEncoder = true` with automatic SW fallback on create/prepare/first-frame error; `AllowFrameReordering = false`, `RealTime = true`, BT.709 color properties, `VT_MAX_IN_FLIGHT = 8` backpressure counting `lagged`, `VTCompressionSessionInvalidate` before release), `AudioToolbox` AAC-LC 192 kbps converter (`[0x11, 0x90]` / `kAudioConverterCompressionMagicCookie` at creation), BGRA canvas + webcam overlay under-rect preservation, and producer/audio-encoder threads. |
| `Encoder::name` | `pub fn name(&self) -> &str` | `main.rs:169`. | Diagnostic encoder name. | `"VideoToolbox H.264 (Hardware)"` or `"VideoToolbox H.264 (Software)"` queried via `kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder`. |
| `Encoder::overlay_rect` | `pub fn overlay_rect(&self, camera: (u32, u32)) -> Option<PixelRect>` | `main.rs:141`, `app.rs:875`. | Computes `camera::overlay_rect(input_size, camera, place)`. | Matches `win/encoder.rs`. |
| `Encoder::set_overlay_place` | `pub fn set_overlay_place(&self, place: Place)` | `app.rs:1568`. | Live overlay move/resize while recording. | Updates `Mutex<Option<Place>>`. |
| `Encoder::clear_overlay` | `pub fn clear_overlay(&self)` | `app.rs:604`. | Removes webcam overlay and restores covered canvas pixels. | Clears overlay state and restores saved under-rect pixels. |
| `Encoder::push_overlay` | `pub fn push_overlay(&self, rect: PixelRect, pixels: &[u8])` | `main.rs:144`, `app.rs:878`. | Tightly packed BGRA `rect.2 * rect.3 * 4`, called from camera thread without holding encoder main lock. | Updates overlay buffer and restores previous under-rect when `rect` moves/shrinks. |
| `Encoder::push_audio` | `pub fn push_audio(&self, pcm: Vec<u8>)` | `main.rs:132`, `app.rs:865`. | Interleaved S16LE 48 kHz stereo PCM from `Mixer`. | Bounded channel to `audio-encoder` thread feeding `AudioConverter`. |
| `Encoder::stats` | `pub fn stats(&self) -> (u64, u64)` | `main.rs:168`, `app.rs:2000`. | `(encoded, lagged)`. | `AtomicU64` counters. |
| `Encoder::finish` | `pub fn finish(mut self) -> Option<PendingFile>` | `main.rs:170`, `app.rs:940,2461`. | Stops producer, flushes `VTCompressionSessionCompleteFrames` and AAC remainder, joins threads, returns `outputs.take_file()`. | Drains video + audio encoders deterministically before returning `PendingFile`. |

### 2.3 `crate::platform::audio` (`src/mac/audio.rs`)

| Symbol | Exact Signature & Types | Call Sites & Threading | Semantics & Error Contract | macOS Implementation Mapping |
|---|---|---|---|---|
| `list_devices` | `pub fn list_devices(kind: InputKind) -> Vec<Device>` | `audio.rs:20` -> `app.rs:498-499`. | `Device { id: String, name: String }`. Safe on UI thread. | `InputKind::Microphone`: Core Audio `kAudioHardwarePropertyDevices` filtered to devices with input channels > 0 (`id` = `kAudioDevicePropertyDeviceUID`, `name` = `kAudioObjectPropertyName`).<br>`InputKind::System` / `SystemExcept(_)` / `Application(_)`: returns `Vec::new()` (honest empty list; ScreenCaptureKit captures the system/app mix directly and cannot target arbitrary Core Audio output devices by UID). |
| `capture` | `pub fn capture(kind: InputKind, device_id: Option<&str>, shared: &InputShared) -> Result<(), Box<dyn Error>>` | `audio.rs:163` on dedicated `audio-{kind:?}` thread. | Runs until `shared.stopped()` -> `Ok(())`. Unexpected exit or error -> `Err(...)`. Delivers **48,000 Hz interleaved stereo `f32`** via `shared.deliver` and calls `shared.silent()` after >50 ms silence. | **Microphone:** Verify/request `AVCaptureDevice.authorizationStatus(for: .audio)`; Core Audio HAL `AudioUnit` (`kAudioUnitSubType_HALOutput`) on `device_id` or default input (`kAudioHardwarePropertyDefaultInputDevice` listener when `None`, `kAudioDevicePropertyDeviceIsAlive` unplug listener), mono-to-stereo & sample-rate normalization to 48 kHz stereo `f32`.<br>**System / SystemExcept(pid) / Application(pid):** ScreenCaptureKit `SCStream` (`capturesAudio = true`, `sampleRate = 48000`, `channelCount = 2`, `excludesCurrentProcessAudio = true`). Match all `SCRunningApplication`s sharing the target's non-empty `bundleIdentifier` (falling back to `pid`) so multi-process apps (browsers/Electron) are neither missed nor duplicated across `SystemExcept` + `Application`. Return `Err` if target PID/helpers are not running. |

### 2.4 `crate::platform::camera` (`src/mac/camera.rs`)

| Symbol | Exact Signature & Types | Call Sites & Threading | Semantics & Error Contract | macOS Implementation Mapping |
|---|---|---|---|---|
| `OPENING_ASKS_USER` | `pub const OPENING_ASKS_USER: bool` | `camera.rs:187`. | Controls 2s teardown wait before `shared.set_opened()` so TCC modal prompts never freeze UI. | `true` on macOS (`AVCaptureDevice.requestAccess(for: .video)` can prompt the user). |
| `list_devices` | `pub fn list_devices() -> Vec<CameraDevice>` | `camera.rs:13` -> `app.rs:1689`. | `CameraDevice { id: String, name: String }`. | `AVCaptureDeviceDiscoverySession` (`#available(macOS 14.0, *)` `[.builtInWideAngleCamera, .external]`, fallback `[.builtInWideAngleCamera, .externalUnknown]` on macOS 13) returning `uniqueID` + `localizedName` without blocking on permission. |
| `capture` | `pub fn capture(device: &str, shared: &CameraShared, repaint: Option<&eframe::egui::Context>) -> Result<(), String>` | `camera.rs:188` on `"camera"` thread. | Checks/requests TCC video permission, picks mode via `crate::camera::best_mode`, calls `shared.set_opened()`, delivers tightly packed top-down BGRA `CameraFrame`, observes disconnection. | `AVCaptureSession` + `AVCaptureDeviceInput` + `AVCaptureVideoDataOutput` (`kCVPixelFormatType_32BGRA`); `stopRunning()` on stop turns off hardware camera LED immediately. |

### 2.5 `crate::platform::hotkeys` (`src/mac/hotkeys.rs`)

| Symbol | Exact Signature & Types | Call Sites & Threading | Semantics & Error Contract | macOS Implementation Mapping |
|---|---|---|---|---|
| `supports` | `pub fn supports(key: Key) -> bool` | `hotkeys.rs:31`. | `true` for keys mappable to Carbon `kVK_*` virtual keycodes. | Maps `egui::Key` (A–Z, 0–9, F1–F20, Space, Enter, Tab, Escape, Backspace, Delete, Home, End, PageUp/Down, Arrows, punctuation) to `<Carbon/HIToolbox/Events.h>` `kVK_*`. |
| `alone` | `pub fn alone(key: Key) -> bool` | `hotkeys.rs:51`. | `false` on macOS (Carbon `RegisterEventHotKey` cannot register standalone modifiers). | Returns `false`. |
| `other_key_down` | `pub fn other_key_down() -> bool` | `app.rs:3167`. | Only queried when `alone()` can be true. | Returns `false`. |
| `GlobalHotkeys` | `pub struct GlobalHotkeys` (`Send`) | `hotkeys.rs:6` -> `app.rs`. | `new(on_key: impl Fn(usize, bool) + Send + Sync + 'static) -> Result<Self, String>` | Installs Carbon `InstallApplicationEventHandler` (`GetApplicationEventTarget()`) on main AppKit runloop for `kEventHotKeyPressed` and `kEventHotKeyReleased` (so push-to-talk works with key combinations like `Ctrl+Alt+V` or `F13`). |
| `bind` / `unbind` / `take_error` / `take_unassigned` | `bind(&mut self, &[Binding]) -> Vec<String>`, `unbind(&mut self)`, `take_error(&self) -> Option<String>`, `take_unassigned(&self) -> Vec<usize>` | `app.rs:1082,1087,1396,1408`. | `bind` returns failed combinations synchronously; `take_error` -> `None`, `take_unassigned` -> `Vec::new()`. | Calls `RegisterEventHotKey` / `UnregisterEventHotKey` and reports conflicts (e.g. system-reserved shortcuts) honestly in `bind`'s return `Vec<String>`. |

### 2.6 `crate::platform::sys` (`src/mac/sys.rs`)

| Symbol | Exact Signature | Call Sites | macOS Implementation Mapping |
|---|---|---|---|
| `attach_console` | `pub fn attach_console()` | `main.rs:35` | No-op (macOS stdout/stderr already attached). |
| `window_handle` | `pub fn window_handle(cc: &eframe::CreationContext<'_>) -> Option<isize>` | `app.rs:358` | `HasWindowHandle` -> `RawWindowHandle::AppKit(h)` -> `h.ns_view.as_ptr() as isize`. |
| `exclude_from_capture` | `pub fn exclude_from_capture(window: isize, exclude: bool)` | `app.rs:1437` | Main-thread dispatch: `nsWindow.sharingType = exclude ? .none : .readOnly` (paired with SCK `excludingApplications` for own PID). |
| `set_taskbar_button` | `pub fn set_taskbar_button(window: isize, visible: bool)` | `app.rs:986` | Main-thread dispatch: toggles Dock visibility via `NSApp.setActivationPolicy(visible ? .regular : .accessory)` without stealing focus or unminiaturizing. |
| `activate_window` | `pub fn activate_window(window: isize)` | `app.rs:957` (`#[cfg(target_os = "macos")]` in `show_window`) | Main-thread dispatch: `deminiaturize(nil)` + `makeKeyAndOrderFront(nil)` + `NSApp.activate(ignoringOtherApps: true)`. |
| `process_cpu_time` | `pub fn process_cpu_time() -> Option<u64>` | `app.rs:2474` | `libc::getrusage(libc::RUSAGE_SELF, ...)` in **100 ns units** (`micros * 10`), matching `linux/sys.rs`. |
| `local_time` | `pub fn local_time() -> [u32; 6]` | `app.rs:2510,4577` | `libc::time` + `libc::localtime_r` returning `[year, month, day, hour, minute, second]`. |
| `system_language` | `pub fn system_language() -> Language` | `i18n.rs:63` | Iterate `Locale.preferredLanguages` with `Language::from_supported_locale(tag)`, fallback `Language::English`. |
| `cjk_font` | `pub fn cjk_font(language: Language) -> Option<(Vec<u8>, u32)>` | `app.rs:297,1339,4061` | CoreText `CTFont` -> `kCTFontURLAttribute` + `CTFontManagerCreateFontDescriptorsFromURL` matching `CTFontCopyPostScriptName` index `u32` (essential for `.ttc` collections like `PingFang.ttc` SC vs TC). |
| `open_folder` / `show_in_folder` | `pub fn open_folder(dir: &Path)` / `pub fn show_in_folder(file: &Path)` | `app.rs:1451,1956` | `NSWorkspace.shared.open(dirURL)` / `NSWorkspace.shared.activateFileViewerSelecting([fileURL])`. |
| `display_path` / `volatile` | `pub fn display_path(path: &Path) -> PathBuf` / `pub fn volatile(_path: &Path) -> bool` | `app.rs:426,760...`, `media.rs:393` | `path.to_owned()` / `false`. |
| `flash` | `pub fn flash(text: &str, on: bool)` | `app.rs:1079` | Non-activating floating `NSPanel` (`ignoresMouseEvents = true`, `sharingType = .none`, `.statusBar` level, auto-dismiss 2s); skipped in `cfg!(test)`. |
| `notify` | `pub fn notify(text: &str)` | `app.rs:1200,1216` | `UNUserNotificationCenter.current()` gated on `Bundle.main.bundleIdentifier != nil` and `!cfg!(test)` (prevents ObjC exception in unbundled CLI/test binaries). |
| `http_get` | `pub fn http_get(_url: &str) -> Result<String, String>` | `update.rs:34` | Returns `Err(not_available)` (matches Linux; `src/update.rs` targets upstream Windows/Linux releases). |
| `single_instance` / `on_show_request` / `stop_show_requests` | `single_instance(Option<&Path>) -> bool`, `on_show_request(impl Fn() + Send + 'static)`, `stop_show_requests()` | `main.rs:47`, `app.rs:393,2430` (`#[cfg(any(windows, target_os = "macos"))]`) | Separate from `config::first_instance()`'s `instance.lock`: uses `/tmp/obs-lite-<uid>-<16hex>.lock` (`flock(LOCK_EX \| LOCK_NB)`) + `.sock` Unix domain socket (`< 50` bytes, well below 104-byte `sun_path` limit) with `poll()` + wake pipe for clean shutdown. |

### 2.7 Shared `#[cfg(...)]` Wiring Points

Verified exact locations in shared `src/*.rs` requiring `target_os = "macos"` wiring (zero impact on Windows/Linux behavior):
1. `src/main.rs`: lines 16–23 (`#[cfg(target_os = "macos")] mod mac; use mac as platform;`) and line 46 (`#[cfg(any(windows, target_os = "macos"))]` for `single_instance`).
2. `src/capture.rs`: line 11 (`#[cfg(any(windows, target_os = "macos"))] pub use crate::platform::capture::window_open;`) and lines 159, 172 (`#[cfg(any(windows, target_os = "macos", test))]` on `Placement` and `placement`).
3. `src/camera.rs`: line 285 (`#[cfg(any(windows, target_os = "macos", test))]` on `best_mode`).
4. `src/hotkeys.rs:18` & `src/i18n.rs:67`: `#[cfg_attr(not(target_os = "linux"), allow(dead_code))]` on `Binding::description` and `Language::from_locale` for `-D warnings` under `clippy --all-targets`.
5. `src/app.rs`:
   - Lines 390, 2429: `#[cfg(any(windows, target_os = "macos"))]` (`on_show_request`, `stop_show_requests`).
   - Line 957 (`show_window`): `#[cfg(target_os = "macos")]` `crate::platform::sys::activate_window(window)`.
   - Lines 615, 640, 1244, 1249, 3773: `#[cfg(any(windows, target_os = "macos"))]` for `window_open` / `follow_window` (keeping Windows-specific wording on `windows` and reusing existing `tr!` error text or updated translations on macOS).
   - Line 1635: `#[cfg_attr(not(any(windows, target_os = "macos")), allow(unused_mut))]` on `app_choice`.
   - Lines 1645, 1653, 1663: `#[cfg(any(windows, target_os = "macos"))]` for Display Capture, Window Capture, and Application Audio Capture in `+`.
   - Lines 2232–2239: keep `Updates` row under `if cfg!(windows)`, and enable `Capture` (`hide_from_capture`) under `if cfg!(any(windows, target_os = "macos"))`.
   - Line 2378: `#[cfg(any(windows, target_os = "macos"))]` for `session.refresh_preview_if_needed()`.
   - Lines 381, 1462, 2192: keep `cfg!(windows)` for `check_updates` / `open_url` (see Section 5).

---

## 3. Dependency & `Cargo.lock` Compatibility Audit

Verified directly against `Cargo.toml`, `Cargo.lock`, `deny.toml`, and `about.toml`:

| Crate | Resolved Version in `Cargo.lock` | Role on macOS (`x86_64` & `aarch64`) | `Cargo.toml` Change |
|---|---|---|---|
| `eframe` | `0.38.0` (`clipboard`, `glow`, `default_fonts`) | Cocoa/AppKit windowing & OpenGL preview via `winit` + `glutin` + `objc2-app-kit` | Unchanged (`[dependencies]`) |
| `rfd` | `0.18.0` | Native `NSOpenPanel` / `NSSavePanel` folder & export dialogs | Unchanged (`[dependencies]`) |
| `dirs` | `7.0.0` | `video_dir()` -> `~/Movies`, `config_dir()` -> `~/Library/Application Support` | Unchanged (`[dependencies]`) |
| `nnnoiseless`, `png`, `serde`, `serde_json` | `0.5.2`, `0.18.1`, `1.0.229`, `1.0.157` | Pure Rust (RNNoise, PNG screenshots, settings serialization) | Unchanged (`[dependencies]`) |
| `libc` | `0.2.191` | `getrusage`, `localtime_r`, `getpid`, `flock`, `AF_UNIX` socket | Add `libc = "0.2"` under `[target.'cfg(target_os = "macos")'.dependencies]` |
| `raw-window-handle` | `0.6.2` | `RawWindowHandle::AppKit` (`ns_view`) | Add `raw-window-handle = "0.6.2"` under `[target.'cfg(target_os = "macos")'.dependencies]` |
| `tray-icon` | `0.28.0` (`default-features = false`) | Native `NSStatusBar` menu bar tray item + `muda` menu on main thread | Add `tray-icon = { version = "0.28.0", default-features = false }` under `[target.'cfg(target_os = "macos")'.dependencies]` |
| `winresource` | `0.1.34` | Windows `.rc` embedding only (`build.rs` gates on `CARGO_CFG_TARGET_OS == "windows"`) | Unchanged (`[build-dependencies]`) |

**Key Audit Finding:** `libc`, `raw-window-handle`, and `tray-icon` are **already** direct dependencies in `Cargo.lock` with exact matching versions and features. Adding them under `[target.'cfg(target_os = "macos")'.dependencies]` requires **zero new crates** and **zero modifications to `Cargo.lock`**, preserving `cargo test --locked`, `cargo clippy --locked`, `cargo-deny`, and `cargo-about` cleanly.

---

## 4. Native Apple Framework Mapping & `swiftc` Build Strategy

### 4.1 Apple Framework Mapping
- **Video Capture:** `ScreenCaptureKit` (`SCShareableContent`, `SCContentFilter`, `SCStream`, `SCStreamConfiguration`, `SCStreamOutput`), `CoreMedia` (`CMSampleBuffer`), `CoreVideo` (`CVPixelBuffer`, `CVPixelBufferPool`), `IOSurface`, `CoreGraphics` (`CGWindowListCopyWindowInfo`, `CGDisplayIsMain`, `CGPreflightScreenCaptureAccess`, `CGRequestScreenCaptureAccess`).
- **Video & Audio Encoding:** `VideoToolbox` (`VTCompressionSession`, `VTPixelTransferSession`), `AudioToolbox` (`AudioConverter` AAC-LC 48 kHz stereo + Core Audio HAL `AudioUnit`).
- **Audio Capture:** `CoreAudio` (`kAudioHardwarePropertyDevices`, `kAudioDevicePropertyDeviceUID`, `kAudioDevicePropertyDeviceIsAlive`, `kAudioHardwarePropertyDefaultInputDevice`), `ScreenCaptureKit` (`capturesAudio`, `excludesCurrentProcessAudio`, bundle-matched helper apps), `AVFoundation` (`AVCaptureDevice.authorizationStatus(for: .audio)`).
- **Camera:** `AVFoundation` (`AVCaptureDeviceDiscoverySession`, `AVCaptureSession`, `AVCaptureDeviceInput`, `AVCaptureVideoDataOutput`).
- **Hotkeys & OS Integration:** `Carbon` (`RegisterEventHotKey`, `UnregisterEventHotKey`, `InstallApplicationEventHandler`, `kEventHotKeyPressed` / `kEventHotKeyReleased`), `UserNotifications` (`UNUserNotificationCenter`), `AppKit` (`NSWindow.sharingType`, `NSApp.setActivationPolicy`, `NSPanel`, `NSWorkspace`, `NSRunningApplication`), `CoreText` (`CTFont`, `CTFontManagerCreateFontDescriptorsFromURL`), `Foundation`.

### 4.2 `swiftc` Static Library & `build.rs` Strategy
All Swift bindings live in `native/macos/*.swift` (`common.swift`, `capture.swift`, `encoder.swift`, `audio_camera.swift`, `system.swift`) with a pure C-ABI header `native/macos/bridge.h` (`@_cdecl("obs_mac_...")` functions) consumed by `src/mac/ffi.rs`.
1. **macOS-only Gate:** `build.rs` invokes `swiftc` and emits Apple link flags **only** when `CARGO_CFG_TARGET_OS == "macos"` (Windows/Linux builds never invoke `swiftc`).
2. **SDK & Target Triple:** Resolve SDK via `SDKROOT` or `xcrun --show-sdk-path`; map `CARGO_CFG_TARGET_ARCH` (`x86_64` -> `x86_64-apple-macosx13.0`, `aarch64` -> `arm64-apple-macosx13.0`).
3. **Static Archive:** Compile `native/macos/*.swift` with `swiftc -emit-library -static -parse-as-library -swift-version 5 -target <arch>-apple-macosx13.0 -sdk <sdk> -module-cache-path <OUT_DIR>/swift-module-cache [-O if OPT_LEVEL != "0"] -o <OUT_DIR>/libobs_lite_mac_bridge.a`.
4. **Swift Compatibility & Runtime Discovery:** Verified via `swiftc -print-target-info -target <arch>-apple-macosx13.0`: parse `paths.runtimeLibraryPaths` (e.g. `/Library/Developer/CommandLineTools/usr/lib/swift/macosx`) and `target.compatibilityLibraries` (e.g. `swiftCompatibilityPacks`) without adding `build-dependencies`, emit `cargo:rustc-link-search=native=<path>`, `cargo:rustc-link-lib=static=<lib>`, and `cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift`.
5. **Frameworks & `.icns`:** Link required Apple frameworks (`ScreenCaptureKit`, `VideoToolbox`, `CoreMedia`, `CoreVideo`, `CoreAudio`, `AudioToolbox`, `AVFoundation`, `IOSurface`, `CoreGraphics`, `Carbon`, `UserNotifications`, `AppKit`, `Foundation`, `CoreText`, etc.) and generate `OUT_DIR/icon.icns` (`ic07` 128px, `ic08` 256px, `ic09` 512px, `ic10` 1024px PNG entries) from the shared icon shader in `build.rs`.

### 4.3 FFI Memory & Threading Rules
- Opaque Swift contexts use `Unmanaged.passRetained(obj).toOpaque()` freed once in `obs_mac_*_destroy`.
- `obs_mac_*_stop` must synchronously quiesce callbacks (`stopCapture` + `captureQueue.sync` barrier, bounded wait) before Rust frees callback state (`Box::from_raw`).
- Never retain unbounded `CMSampleBuffer` / `CVPixelBuffer` queues (avoids ScreenCaptureKit buffer pool starvation) and never call `DispatchQueue.main.sync` from capture/audio threads or while holding locks shared with the UI thread.
- Bound `VTCompressionSession` in-flight frames (`VT_MAX_IN_FLIGHT = 8`), counting skipped slots as `lagged` rather than growing memory unboundedly.

---

## 5. macOS 13.0+ Compatibility Constraints & Documented Gaps

| Area | Constraint / Limitation on macOS 13.0+ | Implemented Handling & Honest Status |
|---|---|---|
| **Modifier-only global hotkeys** | Carbon `RegisterEventHotKey` does not fire on standalone modifier keys (`Ctrl`/`Alt`/`Shift`/`CapsLock` alone), and `CGEventTap` requires Input Monitoring / Accessibility privacy permissions. | **Unsupported** for standalone modifiers (`platform::hotkeys::alone()` returns `false`). Key combinations (including push-to-talk combos such as `Ctrl+Alt+V` or `F13`) are **Implemented** for both press (`kEventHotKeyPressed`) and release (`kEventHotKeyReleased`); unit-tested for mapping/validation, interactive GUI triggers **Not yet tested**. |
| **Per-output-device system audio selection** | ScreenCaptureKit captures system/display audio directly (or per-application / excluding-application) rather than reading from an arbitrary Core Audio output device UID. | **Unsupported** (`platform::audio::list_devices(InputKind::System)` returns `Vec::new()` honestly; unit-tested). `InputKind::System`, `SystemExcept(pid)`, and `Application(pid)` use ScreenCaptureKit audio filters matching bundle ID helpers (**Implemented**, physical playback **Not yet tested** end-to-end). |
| **ScreenCaptureKit macOS 13.0 API floor** | `SCShareableContent.currentProcess` is macOS 14.0+, and macOS 13.0 SCK streams can fail on pure audio-only configs without a minimal video output config. | **Implemented** + **Tested** (Intel host): match own process via `app.processID == getpid()` in `content.applications`; SCK audio-only streams configure minimal `2×2` @ `1 fps` dummy video and discard those frames in the audio bridge. |
| **Camera discovery macOS 13.0 vs 14.0+** | `AVCaptureDevice.DeviceType.external` was introduced in macOS 14.0 (macOS 13 uses `.externalUnknown`). | **Implemented** (gated with `#available(macOS 14.0, *)` in `audio_camera.swift`); enumeration unit-tested, physical webcam hardware **Not yet tested**. |
| **`UNUserNotificationCenter` bundle requirement** | Calling `UNUserNotificationCenter.current()` from an unbundled binary (`Bundle.main.bundleIdentifier == nil`, e.g. `cargo test` or raw CLI binary) throws an Objective-C `NSInternalInconsistencyException`. | **Implemented**: `obs_mac_notify` guards on `Bundle.main.bundleIdentifier != nil` and skips in `cfg!(test)`. Bundled `.app` notification delivery is **Not yet tested** interactively. |
| **Self-update (`src/update.rs`)** | `src/update.rs:11` hardcodes `25Dark25/ObsLite` releases (Windows/Linux assets). | **Unsupported** on macOS (`mac::sys::http_get` returns `Err`, matching Linux; `check_updates` / `open_url` remain `cfg!(windows)`). |
| **Status Bar / Tray & Dock Icon** | `tray-icon` (`NSStatusBar`) requires creation/updates on the AppKit main thread; hiding Dock icon uses `NSApp.setActivationPolicy(.accessory)`. | **Implemented**: `App::new` runs on main thread; `set_taskbar_button` toggles `.regular`/`.accessory` without stealing focus, and `activate_window` handles `show_window`. Interactive GUI tray/flash **Not yet tested**. |

---

## 6. Phases 0–7 Execution & Verification Status

| Phase | Scope & Deliverables | Owned Files | Verification Scope & Status |
|---|---|---|---|
| **0** | Architectural audit, `crate::platform` matrix, dependency & macOS 13.0+ gap audit | `docs/MACOS-PORT-PLAN.md` | **Implemented** + **Tested** (committed on `feature/macos-port`) |
| **1** | Build foundation (`Cargo.toml`, `build.rs`, `native/macos/bridge.{h,swift}` stubs, shared `#[cfg]` wiring, `src/mac/*` skeletons, plist skeletons) | `Cargo.toml`, `build.rs`, `native/macos/*`, `src/main.rs`, `src/{capture,camera,hotkeys,i18n,app}.rs`, `src/mac/*`, `packaging/macos/*.plist` | **Implemented** + **Tested** (`cargo fmt --check`, `cargo test --locked`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo build --locked --release`, zero `Cargo.lock` diff) |
| **2** | ScreenCaptureKit MVP (`list_sources`, `window_open`, `Session` start/stop/snapshot/preview, cursor, `hide_from_capture`, Retina/multi-display, TCC & stream recovery) | `native/macos/{bridge.h,capture.swift}`, `src/mac/{ffi,capture}.rs` | **Implemented** + **Tested** on Intel host (`mac::capture::tests::*`, live `--selftest` preview/screenshot/region). Physical Apple Silicon **Not yet tested**. |
| **3** | VideoToolbox H.264 (HW + automatic SW fallback, `VTPixelTransferSession`, BT.709 `avcC`, `VT_MAX_IN_FLIGHT`), AudioToolbox AAC-LC, pure-Rust fragmented `Mp4` (`src/mac/mp4_muxer.rs`) | `native/macos/{bridge.h,encoder.swift}`, `src/mac/{ffi,mp4_muxer,encoder,capture}.rs` | **Implemented** + **Tested** (`mac::mp4_muxer::tests::*`, `mac::encoder::tests::*`, `mp4::repair` crash recovery, `--selftest 5` & `benchmark_1080p_and_4k_profiles` on Intel host). |
| **4** | Core Audio HAL mic + RNNoise compatibility, ScreenCaptureKit system/app audio (bundle helper matching), AVFoundation camera (`OPENING_ASKS_USER = true`) | `native/macos/{bridge.h,audio_camera.swift}`, `src/mac/{ffi,audio,camera,capture}.rs` | **Implemented**: unit tests (`mac::audio::tests::*`, `mac::camera::tests::*`) + synthetic `--selftest ... webcam` **Tested**; physical webcam/mic/app audio playback **Not yet tested**. |
| **5** | Replay buffer, pause/resume, PNG screenshots with region+webcam, live webcam drag/resize, bounded queue & CF/CV leak hardening | `src/mac/{encoder,capture,camera,audio}.rs`, `native/macos/*.swift` | **Implemented** + **Tested** (`--selftest 6 ... pause 720 replay preview shot region webcam`, `repeated_start_stop_cycles_clean_up_and_produce_valid_mp4s`, `a_moved_webcam_leaves_the_screen_behind_it`). |
| **6** | Carbon `GlobalHotkeys`, `UserNotifications`, floating `NSPanel` flash, Dock/window activation, `NSWorkspace` Finder reveal, locale, CoreText CJK `.ttc` index resolution, Unix-socket `single_instance` | `native/macos/{bridge.h,system.swift}`, `src/mac/{ffi,hotkeys,sys}.rs` | **Implemented**: `mac::hotkeys::tests::*` & `mac::sys::tests::*` **Tested**; Carbon modifier-only hotkeys **Unsupported**; bundled `.app` notifications & interactive GUI tray/flash **Not yet tested**. |
| **7** | Universal `.app` + `.dmg` packaging, additive CI/release workflows, README/testing docs & Intel benchmarks | `packaging/macos/*`, `.github/workflows/macos.yml`, `.github/workflows/macos-release.yml`, `tests/macos_cli.rs`, `README.md`, `docs/TESTING.md`, `docs/MACOS-PORT-PLAN.md` | **Implemented** + **Tested** (`lipo -info` = `x86_64 arm64`, `otool -arch all -L`, `plutil -lint`, `hdiutil verify`, `tests/macos_cli.rs`, Intel host benchmarks in `docs/TESTING.md`); physical Apple Silicon execution & remote GitHub Actions notarization secrets **Not yet tested**. |

---

## 7. Universal Packaging & GitHub Actions CI/CD Architecture

### 7.1 Additive PR/Push Workflow (`.github/workflows/macos.yml`)
- **Preserves existing CI:** Zero edits to `.github/workflows/ci.yml` or `.github/workflows/release-build.yml`.
- **Security & permissions:** `permissions: contents: read`, `persist-credentials: false`, pinned third-party action commit SHAs matching `ci.yml` (`actions/checkout`, `Swatinem/rust-cache`, `actions/upload-artifact`, `actions/download-artifact`), and `env:` variable indirection for `zizmor` compliance.
- **Jobs:**
  1. `test` matrix (`os: [macos-15-intel, macos-15]`, `toolchain: ["1.95", stable]`): `cargo fmt --all -- --check`, `cargo test --locked`, `cargo clippy --locked --all-targets -- -D warnings`.
  2. `build` matrix (`x86_64-apple-darwin` on `macos-15-intel`, `aarch64-apple-darwin` on `macos-15`) with `MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --locked --release --target "$TARGET"`, uploading thin binaries + `icon.icns`.
  3. `package` (`macos-15`): downloads both architectures, runs `packaging/macos/package.sh` (`lipo -create`, `.app` assembly, `hdiutil create` `.dmg`), validates `lipo -info` (`x86_64 arm64`), `otool -L` (no Homebrew/Xcode-only dylibs), and `plutil -lint Info.plist`, uploading unsigned CI validation artifacts.

### 7.2 Additive Release Workflow (`.github/workflows/macos-release.yml`)
- Triggered only via `workflow_dispatch`; omits `Swatinem/rust-cache` (matching `release-build.yml`) so cached artifacts never enter releases.
- Generates per-arch CycloneDX SBOMs (`x86_64-apple-darwin`, `aarch64-apple-darwin`), `SHA256SUMS`, and `actions/attest` provenance.
- **Secret-gated signing & notarization:** When `MACOS_CERT_P12` / `MACOS_CERT_PASSWORD` / `MACOS_SIGNING_IDENTITY` and `MACOS_NOTARY_KEY` / `MACOS_NOTARY_KEY_ID` / `MACOS_NOTARY_ISSUER` are configured, imports into an ephemeral keychain (`if: always()` cleanup), signs inner binary before `.app` bundle (`--options runtime --timestamp --entitlements packaging/macos/entitlements.plist`, never `--deep`), notarizes & staples `.app` via `xcrun notarytool submit --wait` + `xcrun stapler staple`, then packages, signs, notarizes, and staples `.dmg`. Without credentials, emits clearly labeled unsigned artifacts without claiming notarization.

### 7.3 Bundle Metadata (`packaging/macos/`)
- `Info.plist`: `CFBundleIdentifier = io.github.25Dark25.ObsLite`, `LSMinimumSystemVersion = 13.0`, `NSHighResolutionCapable = true`, `NSSupportsAutomaticGraphicsSwitching = true`, and TCC privacy strings (`NSScreenCaptureUsageDescription`, `NSMicrophoneUsageDescription`, `NSCameraUsageDescription`).
- `entitlements.plist`: `com.apple.security.device.audio-input = true`, `com.apple.security.device.camera = true`, `com.apple.security.cs.allow-jit = false`.
- `.app` contents: `Contents/Info.plist`, `Contents/MacOS/obs-lite` (universal Mach-O), `Contents/Resources/AppIcon.icns`, `Contents/Resources/LICENSE`.
