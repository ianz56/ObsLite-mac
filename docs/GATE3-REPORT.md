# ObsLite-mac — Gate 3: Adversarial Validation & Production Hardening Report

## 1. Repository and Branch
- **Workspace**: `/Users/ianperdiansah/Developer/ObsLite-mac`
- **Verified Fork (`origin`)**: `https://github.com/ianz56/ObsLite-mac.git`
- **Upstream (`upstream`)**: `https://github.com/25Dark25/ObsLite.git` (`no_push`, read-only reference)
- **Base Port Branch**: `feature/macos-port` (untouched at baseline `d16b103`)
- **Gate 3 Branch**: `feature/gate3-hardening` (`main` untouched; PR #2 kept Draft)
- **Fork Strategy & Scope Hygiene**: `ObsLite-mac` is an unofficial macOS-focused fork building, testing, packaging, and releasing exclusively for macOS (`x86_64` + `arm64`, Universal `.app`/`.dmg`, minimum macOS 13.0) independently of upstream. Windows/Linux source code (`src/win/`, `src/linux/`, `installer/`, `packaging/flatpak/`) and shared upstream modules remain completely intact for upstream synchronization (`upstream-sync/YYYY-MM-DD` branches), while inherited Windows/Linux workflows (`ci.yml`, `release-build.yml`, `pages.yml`) are retired in `.github/workflows-upstream/`.

## 2. Starting and Code-Fix Commit SHAs
- **Starting Baseline SHA (`feature/macos-port`)**: `d16b1039d1f0f7a9656e0245e2e58ebec3b0753e` (`d16b103`)
- **Incremental Gate 3 Commits on `feature/gate3-hardening`**:
  1. `5774f5a` — `fix(macos): harden FFI callback lifetimes, hotkey teardown, and encoder shutdown`
  2. `816baaa` — `fix(macos): report VideoToolbox capability accurately and add fallback instrumentation`
  3. `9a7a5c0` — `fix(macos): harden MP4 overflow/ESDS bounds and verify real VT/AAC crash recovery with AVFoundation`
  4. `f586ff4` — `fix(macos): harden StereoResampler atomicity, RT allocations, 24-bit PCM, and audio tests`
  5. `398532d` — `fix(macos): harden ScreenCaptureKit, camera preset order, single-instance IPC, notifications, and README links`
  6. `2b43d30` — `ci(macos): filter checksums artifacts, pin ubuntu-24.04, and trigger CI on feature/gate3-hardening`

## 3. Verified GitHub Actions Run
- **Workflow**: `.github/workflows/macos.yml` (`macOS CI`)
- **Code Commit Tested**: `2b43d30` on `ianz56/ObsLite-mac` (`feature/gate3-hardening`)
- **Run URL**: `https://github.com/ianz56/ObsLite-mac/actions/runs/48554329559`
- **Job Matrix**:
  - `test (macos-15, 1.95)`: PASS (`149179341652`, 3m44s)
  - `test (macos-15, stable)`: PASS (`149179341845`, 4m0s)
  - `test (macos-15-intel, 1.95)`: PASS (`149179341764`, 6m30s)
  - `test (macos-15-intel, stable)`: PASS (`149179341987`, 9m46s)
  - `build (aarch64-apple-darwin)`: PASS (`149179341198`, 2m45s)
  - `build (x86_64-apple-darwin)`: PASS (`149179341786`, 9m26s)
  - `package (universal)`: PASS (`149185552652`, 27s)
  - **Overall Run `48554329559`**: **PASS (7/7 jobs succeeded)**

## 4. Findings, Severity, and Evidence

| ID | Severity | Area | Confirmed Defect & Evidence |
|---|---|---|---|
| **F1** | **P0** | Audio FFI | `native/macos/audio_camera.swift:1325-1354`: `blockBuffer` returned by `CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer` had no lexical use after the `guard` check, allowing Swift ARC under `-O` release optimization to release `CMBlockBuffer` while `abl[i].mData` was read inside `resampler?.process(...)`. |
| **F2** | **P0** | AAC FFI | `native/macos/encoder.swift:706, 729-738, 835-841`: `aacInputDataProc` stored a pointer escaped from `state.scratchInputBuffer.withUnsafeMutableBytes` into `ioData.pointee.mBuffers.mData` after the closure returned (Swift pointer-lifetime UB). |
| **F3** | **P0** | Carbon Hotkeys | `native/macos/system.swift:29-68, 147-164` & `src/mac/hotkeys.rs:213, 300-309`: `GlobalHotkeys` is `Send`, so `Drop` from a non-main thread could release `ObsMacHotkeysManager` and Rust `CallbackState` concurrently with an in-flight Carbon callback on the main thread; additionally `obsMacHotkeyCarbonHandler` invoked `manager.onEvent` while holding non-recursive `manager.lock`. |
| **F4** | **P0** | Window FFI | `native/macos/system.swift:178-197, 210-234`: `obs_mac_window_exclude_from_capture` and `obs_mac_activate_window` cast an unretained `NSView*`/`NSWindow*` pointer to `Int(bitPattern:)` for `DispatchQueue.main.async`, risking UAF if the window closed before the block ran. |
| **F5** | **P0** | Encoder Shutdown | `src/mac/encoder.rs:489-521, 939-1015`: `stop_threads`, `Drop`, `finish`, and FFI callbacks used `.lock().unwrap()` (panic-on-poison), and a `STOP_WAIT` timeout silently dropped unfinished `JoinHandle`s without recording an error into `Outputs`. |
| **F6** | **P0** | VideoToolbox | `native/macos/encoder.swift:169-183`: when `VTSessionCopyProperty(..., kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder)` did not return a boolean, `actualHW` was inferred from `requireHardware` instead of reported as unknown; active-recording HW failure lacked explicit diagnostic context and test instrumentation. |
| **F7** | **P0** | MP4 Muxer | `src/mac/mp4_muxer.rs:248-255, 525-554`: `build_esds` truncated `asc.len()` to 127 and wrote single-byte lengths (corrupting bit 7 on `asc.len() > 104`), and `flush_locked`/`write` used unchecked `as i32` / `+=` arithmetic. |
| **F8** | **P1** | Core Audio RT | `native/macos/audio_camera.swift:811-824`: `AudioOutputUnitStart(unit)` ran before `self.audioUnit` and `self.activeDeviceID` were assigned, creating a data race with `handleRender` and silently dropping initial audio buffers. |
| **F9** | **P2** | Audio Resampler | `native/macos/audio_camera.swift:63-115, 134-263`: `StereoResampler.updateFormat` mutated `srcFormat` and disposed the old converter before `AudioConverterNew` succeeded; lacked 24-bit signed PCM support; allocated `InputFeed` class on the Core Audio RT thread; `ObsMacMicCapture` ignored live `kAudioDevicePropertyNominalSampleRate` changes; `src/mac/audio.rs:159-164` leaked `AudioCallbackState` on `CString::new` error. |
| **F10** | **P1** | Camera | `native/macos/audio_camera.swift:1507-1541, 1727-1734`: `configureBestFormat` ran before `session.addInput(input)` (allowing `.high` preset to override the 1280px cap); `captureOutput` omitted `kCVPixelFormatType_32BGRA` and `CVPixelBufferLockBaseAddress` return-status checks. |
| **F11** | **P1** | ScreenCaptureKit | `native/macos/capture.swift:114-183, 490-517` & `src/mac/capture.rs:454, 576-586`: `maybeUpdateResolution` did not divide `contentRect` by `contentScale` and committed `configWidth`/`configHeight` before `updateConfiguration` succeeded; `captureQueue` touched main-thread-only `NSScreen`; `hide_from_capture` hardcoded `exclude_self = false` (broken on macOS 15+ where `NSWindow.SharingType.none` is ignored by SCK); `REFRESHING_PREVIEW` was a global flag wedged on panic. |
| **F12** | **P1** | Single-Instance / OS | `src/mac/sys.rs:194-228, 317-366` & `native/macos/system.swift:291, 380`: classic `flock` + `unlink` race; predictable `/tmp` IPC filenames without `0700` dir or case-insensitive path normalization; blocking `accept()` could hang `stop_show_requests()`; Flash HUD fade-out animation overwrote re-show alpha; `UNUserNotificationCenter` suppressed foreground banners without a delegate. |
| **F13** | **P1** | Documentation | `README.md:1-13, 103-123, 358-401`: lacked clear top-level `ObsLite-mac` fork/upstream attribution, linked macOS downloads to upstream `25Dark25/ObsLite/releases` instead of `ianz56/ObsLite-mac/releases`, omitted `-unsigned` filename notes and Sigstore/SHA256 verification steps. |
| **F14** | **P2** | Release CI | `.github/workflows/macos-release.yml:56, 186, 194-202`: `checksums` downloaded all workflow artifacts (`merge-multiple: true`), causing `macos-thin-*` binaries/icons to collide and leak into `SHA256SUMS` and Sigstore attestation; `sbom` and `checksums` used floating `ubuntu-latest`. |

## 5. Fixes Made
- **F1 (`native/macos/audio_camera.swift`)**: Wrapped `UnsafeMutableAudioBufferListPointer` and `resampler?.process` in `withExtendedLifetime(blockBuffer)`.
- **F2 (`native/macos/encoder.swift`)**: Replaced `[UInt8]` closure pointer escape in `AACEncoderState` with a persistent 16-byte-aligned heap buffer (`scratchInputPtr`/`scratchInputCap`) freed in `deinit`.
- **F3 (`native/macos/system.swift`)**: Added `invalidated` + `DispatchGroup` (`callbackGroup`) tracking in `ObsMacHotkeysManager`; unlocked `manager.lock` before calling `onEvent`, and waited on `callbackGroup` inside `obs_mac_hotkeys_destroy` before releasing the manager.
- **F4 (`native/macos/system.swift`)**: Retained `AnyObject` via ARC before `DispatchQueue.main.async` in `obs_mac_window_exclude_from_capture` and `obs_mac_activate_window` and eliminated `Int(bitPattern:)` smuggling.
- **F5 (`src/mac/encoder.rs`)**: Replaced `.lock().unwrap()` with poison-tolerant `.unwrap_or_else(|e| e.into_inner())` across teardown/callbacks, recorded explicit timeout errors in `stop_threads`, and documented thread-owned `VtSession`/`AacSession` lifetime proofs.
- **F6 (`native/macos/encoder.swift`, `bridge.h`, `src/mac/ffi.rs`, `src/mac/encoder.rs`)**: Added `VTEncoderBackend` (`unknown`/`hardware`/`software`), `obs_mac_vt_create_with_mode`, `obs_mac_vt_backend_status`, explicit active-recording HW error messages, and never inferred hardware acceleration without `kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder` confirmation.
- **F7 (`src/mac/mp4_muxer.rs`)**: Implemented multi-byte ISO 14496-1 expandable descriptor length encoding (`push_esds_len`) and checked integer arithmetic (`try_from` / `checked_add` / `saturating_add`).
- **F8–F9 (`native/macos/audio_camera.swift`, `src/mac/audio.rs`)**: Assigned `audioUnit`/`activeDeviceID` prior to `AudioOutputUnitStart`, made `StereoResampler.updateFormat` atomic on error, added 24-bit packed/32-bit signed PCM support, replaced `InputFeed` class with stack `struct`, observed `kAudioDevicePropertyNominalSampleRate`, and moved `CString::new` before `Box::into_raw`.
- **F10 (`native/macos/audio_camera.swift`)**: Moved `configureBestFormat` after `session.addInput` + `commitConfiguration`, and validated `kCVPixelFormatType_32BGRA` + `CVPixelBufferLockBaseAddress == kCVReturnSuccess`.
- **F11 (`native/macos/capture.swift`, `src/mac/capture.rs`, `src/mac/sys.rs`)**: Fixed `contentRect / contentScale` resize math and completion-gated `configWidth`/`configHeight`, removed off-main `NSScreen` calls in favor of CoreGraphics, moved `refreshing_preview` into `Shared` with a `Drop` reset guard, and wired `HIDE_FROM_CAPTURE` into ScreenCaptureKit `excludingApplications`.
- **F12 (`src/mac/sys.rs`, `native/macos/system.swift`)**: Added `fstat`/`lstat` inode verification on `flock`, `0700` per-user IPC directory (`$TMPDIR/obs-lite-ipc-<uid>` with `sun_path` bounds fallback), canonicalized case-insensitive settings path hashing, `O_NONBLOCK` on `listener_fd`, `NSAnimationContext` zero-duration alpha reset for Flash HUD, and `UNUserNotificationCenterDelegate` for foreground `.banner` presentation.
- **F13 (`README.md`)**: Added top-level `ianz56/ObsLite-mac` port notice, `ianz56/ObsLite-mac/releases` macOS download links, `-unsigned` artifact notes, and `SHA256SUMS`/Sigstore verification instructions.
- **F14 (`.github/workflows/macos-release.yml`, `.github/workflows/macos.yml`, `tests/macos_cli.rs`)**: Downloaded only `macos-universal` and `macos-sbom` in `checksums`, pinned `ubuntu-24.04`, added `feature/gate3-hardening` CI trigger, and added structural workflow regression assertions.

## 6. Tests Added
- `src/mac/hotkeys.rs::tests::repeated_create_bind_and_cross_thread_drop_is_safe`
- `src/mac/encoder.rs::tests::videotoolbox_runtime_capability_fallback_and_instrumentation` (verifies `Auto`, `ForceSoftwareOnly`, `SimulateHwInitFail`, `SimulateBothInitFail`)
- `src/mac/encoder.rs::tests::real_vt_aac_mp4_crash_recovery_and_avfoundation_decode` (encodes real VideoToolbox H.264 + AudioToolbox AAC into fragmented `Mp4`, verifies clean `defragment`, mid-`moof` truncation + `mp4::repair`, mid-`mdat` truncation + `mp4::repair`, and decodes real H.264 frames + AAC buffers using independent `AVURLAsset` + `AVAssetReader` via `obs_mac_verify_mp4_avfoundation`)
- `src/mac/encoder.rs::tests::aac_encoder_flushes_odd_trailing_pcm_cleanly`
- `src/mac/mp4_muxer.rs::tests::esds_encodes_long_asc_with_multibyte_iso14496_lengths`
- `src/mac/mp4_muxer.rs::tests::mp4_defragment_handles_offsets_past_4gib_with_co64`
- `src/mac/audio.rs::tests::stereo_resampler_44100_to_48000_preserves_continuity_across_buffers`
- `src/mac/audio.rs::tests::stereo_resampler_48k_passthrough_and_other_rates_and_pcm_formats`
- `tests/macos_cli.rs::package_script_and_workflows_pass_structural_checks` (expanded assertions for `ubuntu-24.04`, `name: macos-universal`, `name: macos-sbom`, and absence of `merge-multiple: true`)

## 7. Tests Executed and Results

| Check / Suite | Result | Notes |
|---|---|---|
| `rustfmt --edition 2024 --check src/mac/*.rs tests/*.rs` | **PASS** | Exit 0 across all macOS port Rust files and tests. |
| `cargo fmt --all -- --check` | **FAIL** | Expected delta on untouched upstream files (`build.rs`, `src/app.rs`, etc.) which are preserved unmodified. |
| `cargo test --locked` (unit tests) | **PASS** | `197 passed; 0 failed; 2 ignored` (`benchmark_1080p_and_4k_profiles`, plus upstream ignored test). |
| `cargo test --locked --test macos_cli` | **PASS** | `3 passed; 0 failed` (including live `--selftest 2 ... 720`). |
| `cargo clippy --locked --all-targets -- -D warnings` | **PASS** | 0 warnings. |
| `MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --locked --release --target x86_64-apple-darwin` | **PASS** | Mach-O `LC_BUILD_VERSION` `minos 13.0`. |
| `MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --locked --release --target aarch64-apple-darwin` | **PASS** | Cross-compiled locally + native build on GitHub Actions `macos-15`; `minos 13.0`. |
| `packaging/macos/package.sh` + `lipo`/`otool`/`plutil`/`hdiutil` | **PASS** | Universal `x86_64` + `arm64`, system-only frameworks/dylibs, `Info.plist: OK`, `hdiutil verify: VALID`. |
| Real VT H.264 + AAC + AVFoundation decode & crash recovery | **PASS** | Tested clean defragment, mid-`moof` truncation, and mid-`mdat` truncation with `AVAssetReader`. |
| `ffprobe` / `ffmpeg` CLI verification | **NOT APPLICABLE** | `ffprobe`/`ffmpeg` not installed in local environment; independent decode performed with Apple `AVFoundation` (`AVAssetReader`). |
| VLC / QuickTime Player / Video Editor interactive playback | **NOT TESTED** | Interactive external GUI player checks not run in headless CLI session. |
| Physical Apple Silicon runtime | **NOT TESTED** | Only native GitHub `macos-15` `arm64` compilation & unit/CLI tests ran (no physical Apple Silicon Mac available). |
| Interactive `.app` TCC prompts, tray menu, physical webcam/mic/app-audio, Carbon hotkeys | **NOT TESTED** | Requires interactive desktop session with hardware peripherals and bundled `.app` TCC grants. |
| Signed/notarized Apple Developer ID distribution | **BLOCKED** | Signing & notarization secrets are not configured in this repository; unsigned `.app`/`.dmg` packaging verified. |

## 8. Runtime Tests Performed (Intel Host)
- Ran `target/x86_64-apple-darwin/release/obs-lite --selftest 4 /tmp/gate3-selftest.mp4 720`:
  - Display: `Pantalla 1 (3200×2132) Built-in Retina Display`
  - Capture -> Output: `(3200, 2132) -> (1080, 720)`
  - Encoder: `VideoToolbox H.264 (Hardware)`
  - Stats: `captured frames: 11`, `encoded: 190`, `lagged: 21`, MP4 size `1.5 MB`
- Ran `real_vt_aac_mp4_crash_recovery_and_avfoundation_decode` decoding real H.264 + AAC frames via `AVAssetReader`.
- Ran `StereoResampler` native `AudioConverter` suite (`44.1 kHz -> 48 kHz`, `48 kHz` passthrough, `96 kHz -> 48 kHz`, `16 kHz -> 48 kHz`, mono/planar, S16/S24/S32/F32).

## 9. Hardware Used
- **Local Intel Host**: `11th Gen Intel(R) Core(TM) i5-11320H @ 3.20GHz`, 8 GiB RAM, `3200×2132` Built-in Retina Display, macOS `26.7.3` (`BuildVersion 25G342`), `x86_64`.
- **GitHub Actions Runners**: `macos-15-intel` (`x86_64`) and `macos-15` (`aarch64`).

## 10. Apple Silicon Limitations & Reproducible Interactive Test Checklist
Because physical Apple Silicon hardware was unavailable in this session, **no runtime claim is made for Apple Silicon**. Run the checklist below on both a physical Intel Mac and a physical Apple Silicon Mac:

1. **Bundle Launch & Gatekeeper**:
   - Open `obs-lite-<version>-macos-universal-unsigned.dmg`, drag `Obs Lite.app` to `/Applications`, right-click -> Open (for unsigned builds), verify clean launch and Dock/menu bar icon appearance.
2. **TCC Permissions Flow**:
   - Trigger *Screen & System Audio Recording*, *Microphone*, and *Camera* prompts from the bundled `.app`; verify denial surfaces localized recovery error and grant + relaunch enables live capture.
3. **ScreenCaptureKit & `Hide from capture`**:
   - Capture primary & secondary displays, move/resize a target window (shrink below initial size then enlarge above it — verify sharp full-resolution recovery), toggle *Hide from capture* on/off while recording on macOS 15+, test *Select Region…* and *Take Screenshot*.
4. **Audio & Camera**:
   - Enable *Mic/Aux* (with RNNoise toggle), switch default macOS input device mid-stream, unplug/replug a USB mic or switch Bluetooth HFP rate, test *Application Audio Capture* alongside desktop audio (verify no double audio), add physical webcam and drag/resize overlay during recording.
5. **Global Hotkeys, Flash HUD & Notifications**:
   - Trigger `Ctrl+Alt+R` / `Ctrl+Alt+P` from another app, verify non-activating floating HUD pill remains visible on rapid toggles and excluded from capture, enable *Show notifications* and verify foreground banner delivery on saved recording/replay/screenshot.
6. **External Player & Editor Verification**:
   - Open normal-stop and crash-repaired MP4 files in QuickTime Player, VLC, and iMovie/Final Cut/DaVinci Resolve (or `ffprobe -show_streams -show_format`) and verify A/V sync, timestamps, and scrub responsiveness.
7. **Apple Silicon Performance Benchmarks**:
   - Run `cargo test --release --locked mac::encoder::tests::benchmark_1080p_and_4k_profiles -- --ignored --nocapture` on M-series hardware and record `1080p30`, `1080p60`, `4K30`, and `4K60` metrics in `docs/TESTING.md`.

## 11. Remaining Blockers
- Physical Apple Silicon test machine required for `arm64` runtime and MediaEngine benchmarking.
- Interactive desktop session required for TCC modal prompts, physical webcam/microphone/app-audio, tray click-through, notifications, and external GUI players.
- Apple Developer ID certificate and App Store Connect API secrets (`MACOS_CERT_P12`, `MACOS_CERT_PASSWORD`, `MACOS_SIGNING_IDENTITY`, `MACOS_NOTARY_KEY`, `MACOS_NOTARY_KEY_ID`, `MACOS_NOTARY_ISSUER`) required for signed/notarized releases.

## 12. Next Milestone
1. Merge `feature/gate3-hardening` into `feature/macos-port` on `ianz56/ObsLite-mac` once final CI passes.
2. Execute the Section 10 interactive + Apple Silicon physical hardware checklist and append measured results to `docs/TESTING.md`.
3. Configure signing/notarization GitHub Actions secrets when ready to dispatch `.github/workflows/macos-release.yml`.
