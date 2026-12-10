# Obs Lite

[![OpenSSF Best Practices](https://www.bestpractices.dev/projects/17716/badge)](https://www.bestpractices.dev/projects/17716)

> **macOS-Focused Unofficial Fork (`ObsLite-mac`):** `ianz56/ObsLite-mac` is an unofficial,
> macOS-focused fork of upstream [25Dark25/ObsLite](https://github.com/25Dark25/ObsLite).
> It builds, tests, packages, and releases **exclusively for macOS** (Intel `x86_64` and Apple
> Silicon `arm64` Universal `.app`/`.dmg`, minimum deployment target **macOS 13.0**) independently
> of upstream. Windows/Linux source code (`src/win/`, `src/linux/`, `installer/`,
> `packaging/flatpak/`) and shared modules are intentionally preserved for ongoing upstream
> compatibility and synchronization, while inherited Windows/Linux CI/CD workflows are retired in
> [`.github/workflows-upstream/`](.github/workflows-upstream/).

Lightweight screen recorder for Windows, Linux, and macOS, a small alternative to OBS Studio for recording:
on Windows a single ~8 MB `.exe`, on Linux a ~4 MB Flatpak, and on macOS a native universal `.app`/`.dmg` (`x86_64` + `arm64`), with no bundled browser. The interface
follows OBS Studio, so OBS users find everything where they expect it.

**Upstream website and Windows/Linux downloads: <https://25dark25.github.io/ObsLite/>** (in the same 11 languages as the app);
**macOS downloads: <https://github.com/ianz56/ObsLite-mac/releases>**

> **Obs Lite is an independent project.** It is not affiliated with, endorsed by or sponsored by
> the OBS Project or OBS Studio. "OBS" and "OBS Studio" are trademarks of their respective owners.

![Obs Lite recording: the preview, the Sources, Audio Mixer and Controls docks, and the timer](docs/images/main-window.png)

![Start Recording, a few seconds of recording, Stop Recording and the saved file](docs/images/record.gif)

| Windows | Idle (preview + audio) | Recording 1080p60 + audio |
|---|---|---|
| Private memory | ~100 MB | ~270 MB |
| CPU (16 threads) | ~0.3 % | ~1.5 % |

Measured on Windows 11 on a laptop with an RTX 4060 GPU, encoding on its Intel integrated GPU
(Quick Sync), without a webcam; your numbers will vary. About 40 MB of the recording figure is the
queue of converted frames that keeps the encoder from dropping frames when it briefly stalls.

| Linux | Idle (preview + audio) | Recording 1080p60 + audio |
|---|---|---|
| Memory (PSS) | ~115 MB | ~225 MB |
| CPU (16 threads) | ~0.2 % | ~0.7 % |

Measured with the Flatpak on Pop!_OS 24.04 (COSMIC, Wayland) on the same laptop, recording the
whole screen with VA-API on its Intel GPU, without a webcam; memory is the proportional set size of
every process in the Flatpak's sandbox. With VA-API (Intel, AMD) each frame stays on the GPU, as on
Windows. With NVENC or a software encoder it is still copied and converted on the CPU, which costs
more.

## Obs Lite vs OBS Studio

Obs Lite does one thing, record, and leaves out what it would need a much larger program for.

| | Obs Lite | OBS Studio |
|---|---|---|
| Linux Flatpak: download / installed | 4.2 MB / 13.4 MB | 225 MB / 593 MB |
| Linux, idle: memory / CPU (one core) | 115 MB / 3.5 % | 279 MB / 5.2 % |
| Linux, recording 1080p60: memory / CPU (one core) | 225 MB / 11 % | 294 MB / 9 % |
| Record the screen or a window, with desktop audio and microphone | ✓ | ✓ |
| Replay buffer | ✓ | ✓ |
| Recording kept after a crash | ✓ (fragmented MP4, repaired at the next start) | ✓ (MKV, or hybrid MP4) |
| Microphone noise suppression | ✓ (RNNoise) | ✓ (RNNoise, Speex, NVIDIA) |
| Webcam | one, anywhere, any size | any number, anywhere |
| Region of the source | ✓ | ✓ (crop filter) |
| Scenes, several sources, filters, transitions | — | ✓ |
| Streaming | — | ✓ |
| Plugins, browser source | — | ✓ |
| Formats | H.264 + AAC in MP4 | H.264, HEVC, AV1… in MP4, MKV, MOV… |
| Interface languages | 11 | many |

The sizes are OBS Studio 33.0 from Flathub (2026-10-27) and Obs Lite 0.9.9 (2026-12-07), both on
the same runtime (`org.freedesktop.Platform` 26.08), measured with `flatpak info`. Memory and CPU were
measured on 2026-10-29 on the laptop above, Obs Lite built from `main`: both showing and then
recording the whole screen with its audio, with VA-API on the Intel GPU at 12 Mbit/s, a keyframe
every 2 s and no B-frames. Recording, OBS takes a little less CPU; Obs Lite less memory.

> **Status: early (0.9.9).** Obs Lite has been tested on Windows on a single machine
> (Windows 11, laptop with Intel and NVIDIA GPUs) and, on Linux, in a virtual machine (Ubuntu
> 26.04, GNOME) and on a laptop (Pop!_OS 24.04, COSMIC, Intel and NVIDIA GPUs); see
> [docs/TESTING.md](docs/TESTING.md) for what was and was not verified. It has
> not had any security audit or independent code review. Most of the code was written with an AI
> coding assistant (Claude Code) and then built and tested as described there.
> It is not affiliated with the OBS Project and contains no OBS code.

## Requirements

- Windows 10 version 2004 or later, or Windows 11. A user reports hours of recording on Windows 10
  22H2 without problems. There, Window Capture shows a yellow border around the captured window on
  screen (not in the recording), which apps can't remove; not while the window fills its screen (a
  game in full screen), nor with Display Capture.
- A GPU with a working driver (NVIDIA, Intel or AMD). Its hardware H.264 encoder is used; without
  one, the Windows software encoder takes over (more CPU). Tested: Intel Quick Sync, and the
  software encoder.
- Linux: Flatpak, PipeWire and a desktop with the screen-sharing portal (GNOME, KDE Plasma and
  most Wayland desktops). Tested: GNOME 50 on Wayland with the x264 software encoder, and COSMIC
  (Pop!_OS 24.04) with Intel VA-API.
- macOS (`ObsLite-mac` port): macOS 13.0 (Ventura) or later on Intel (`x86_64`) or Apple Silicon
  (`aarch64`), built as a Universal Binary (`.app` / `.dmg`). Uses native Apple frameworks
  (ScreenCaptureKit, VideoToolbox H.264 with hardware-preferred and software fallback, AudioToolbox
  AAC, Core Audio, AVFoundation, Carbon, AppKit, CoreText, UserNotifications). Tested on an Intel
  macOS host; physical Apple Silicon runtime testing is not yet completed (CI builds verify
  `aarch64-apple-darwin` compilation).

### macOS TCC Permissions

macOS requires explicit Privacy & Security (TCC) consent the first time each capability is used:
- **Screen & System Audio Recording**: required for display/window capture, region recording,
  screenshots, and ScreenCaptureKit system/application audio (`System Settings › Privacy & Security ›
  Screen & System Audio Recording`).
- **Microphone**: required when enabling *Mic/Aux* (`System Settings › Privacy & Security › Microphone`).
- **Camera**: required when adding a *Video Capture Device* (`System Settings › Privacy & Security › Camera`).

## Quick start

1. Download Windows/Linux builds from upstream [Releases](https://github.com/25Dark25/ObsLite/releases)
   or macOS Universal builds from [`ObsLite-mac` Releases](https://github.com/ianz56/ObsLite-mac/releases)
   and [verify](#verifying-a-release):
   - `obs-lite-X.Y.Z-windows-x64.msi`, the installer: it needs no administrator rights, installs
     to `%LOCALAPPDATA%\Programs\obs-lite`, adds *Obs Lite* to the Start menu and, if you tick the
     box, to the desktop. A newer `.msi` upgrades it in place; uninstall it from *Settings › Apps*.
   - `obs-lite-X.Y.Z-portable-windows-x64.zip`, the portable version: unzip it anywhere and run
     `obs-lite.exe`. There is nothing to install. To keep its settings in that folder too, see
     [Configuration](#configuration).
   - `obs-lite-X.Y.Z-linux-x86_64.flatpak`, for Linux. Install it with
     `flatpak install --user obs-lite-X.Y.Z-linux-x86_64.flatpak` (it fetches the runtime from
     Flathub the first time) and start *Obs Lite* from the applications menu. A newer bundle
     installs over it.
   - **Arch Linux** (unofficial community repository, [obslite-arch](https://github.com/jaweed3/obslite-arch)):
     add the repository to `/etc/pacman.conf` and install with `sudo pacman -Syu obs-lite`
     (no Flatpak runtime required).
   - **macOS (`obs-lite-X.Y.Z-macos-universal.dmg` or `obs-lite-X.Y.Z-macos-universal-unsigned.dmg` / `.app.zip`)**:
     download from [`ObsLite-mac` Releases](https://github.com/ianz56/ObsLite-mac/releases), open the `.dmg`, and drag
     *Obs Lite.app* to *Applications*.
     > **Unsigned development builds (`-unsigned`):** When built without Developer ID signing/notarization secrets,
     > macOS Gatekeeper will block first launch from the Finder. Right-click *Obs Lite.app* › *Open*
     > (or clear the quarantine attribute on a locally trusted build with
     > `xattr -dr com.apple.quarantine "/Applications/Obs Lite.app"`).
2. Press *Start Recording* (*Iniciar Grabación* in Spanish), or `Ctrl+Alt+R`. By default it
   records the main display and desktop audio at 60 fps to your *Videos* folder (*Movies* on macOS).
   On Linux, the desktop first asks which screen or window to share; on macOS, grant Screen & System
   Audio Recording permission when prompted and relaunch if macOS requests it.

## Interface

Same layout as OBS Studio and its dark *Yami* palette, with OBS's wording
(in the system's language, on Linux its locale; change it in Settings › General):

- **Preview** on top and, below it, the **Sources**, **Audio Mixer** and **Controls** docks.
  Right-click the preview to take a screenshot, or untick *Enable Preview* to stop drawing it:
  Obs Lite then uses about half the CPU while the window is open.
- **Sources › +**: *Display Capture*, *Window Capture*, *Application Audio Capture* (the sound of
  one application, with its own mixer channel) or *Video Capture Device* (a webcam shown on the
  recording; drag it on the preview to move it, or its corner to resize it, also while recording,
  and it stays there).
  **Right-click a source** for its options: capture the cursor and *Select Region…* to record only
  part of a display or window; remove the application audio or the webcam.
- **Audio Mixer**: desktop audio and *Mic/Aux*, each with a stereo meter that holds its peaks, a
  volume slider with its level in dB (100 % in the middle, up to +12 dB for a quiet source; it
  moves only when dragged by its handle, and a double click goes back to 100 %), and a mute
  button (mute also works while recording). If the
  channels together go over the maximum, a limiter lowers the volume at those moments instead of
  letting it distort, and the mixer says so.
- **Controls**: *Start Recording* (with a pause button next to it while recording), *Start Replay
  Buffer* (with a *Save Replay* button next to it while it runs), *Settings* and *Exit*.
- **Settings**: *General* (language, minimize to tray, notifications, hide Obs Lite from capture), *Output*
  (recording path and quality, maximum replay time), *Audio* (devices, microphone noise suppression), *Video* (scaled
  output resolution, FPS and preview FPS) and *Hotkeys* (click a field and press the combination). *OK* applies,
  *Cancel* discards.
- **Status bar**: messages, CPU usage, dropped frames and the recording indicator with elapsed time.
- **File**: *Take Screenshot*, *Show Recordings* and *Export Settings*, which saves a copy of the
  settings wherever you choose (see [Configuration](#configuration)).
- **System tray icon**: grey when idle, in colour while recording, half transparent while only the
  replay buffer runs. Its menu starts/stops and pauses recording, starts/stops the replay buffer,
  saves a replay, takes a screenshot, shows the window or exits; a left click shows the window.

## Features

- **Display or window capture**, with or without the cursor, through the same Windows APIs as
  OBS Studio: a display is duplicated (DXGI Desktop Duplication), which also records a game in
  exclusive full screen; windows go through Windows Graphics Capture, and a window that fills its
  screen alone (a game in full screen) is recorded by duplicating that screen.
- **Desktop audio + microphone** mixed together, with volume, mute, meters and device selection.
- **Application audio**: the sound of a single application (and its child processes), e.g. a game
  without Discord, as its own mixer channel; desktop audio then leaves that application out, so it
  is heard once. Needs Windows 10 version 2004 or later.
- **H.264 + AAC** to MP4, which plays everywhere: the GPU's hardware encoder (NVENC / Quick Sync /
  AMF through Media Foundation), or the Windows software encoder if the GPU has none. A keyframe
  every 2 s; BT.709 colours, signalled in the file.
- **Recordings survive a crash**: the MP4 is written in fragments, so if Obs Lite or the PC stops
  mid-recording (a crash, a power cut) the file keeps all but the last fraction of a second, and
  the next time Obs Lite starts it turns that file into a regular MP4. A normal stop leaves a
  regular MP4.
- **Constant frame rate** (30 or 60 fps), suitable for video editors. When the screen does not
  change the last frame is repeated; when the machine falls behind, slots are skipped and reported
  as dropped frames.
- **Pause and resume** without gaps: paused time never reaches the file, in video or audio.
- **Replay buffer**, like OBS's: keeps the last 20 s (5–600, in Settings › Output) in memory, already
  encoded, and *Save Replay* writes them to a new MP4 (`Replay 2026-10-18 17-43-13.mp4`, or
  `Repetición …` in Spanish). It can run on its own or together with a recording; a recording
  started while it runs begins at once, on a forced keyframe. Memory: what the quality preset
  encodes in that time, about 30 MB for 20 s at 1080p60 medium.
- **Hardware scaling** to 1440p, 1080p or 720p (downscale only, aspect ratio preserved).
- **Region recording**: drag a rectangle on the preview to record only that part (cropped on the GPU).
- **Webcam overlay** (picture-in-picture) anywhere and at any size, placed by dragging it on the
  preview, also while recording, and kept for the next start.
- **Screenshots** as full-resolution PNG, with the region and webcam applied.
- **Microphone noise suppression** with RNNoise, like OBS's filter.
- **Configurable global hotkeys** for start/stop, pause/resume, the replay buffer, saving a replay,
  screenshot, muting Mic/Aux and push-to-talk (Mic/Aux heard only while the hotkey is held; on
  Windows it can be Ctrl, Alt, Shift or Caps Lock alone), from any application, each with an
  optional second combination. Defaults: `Ctrl+Alt+R` and `Ctrl+Alt+P`.
- **Hidden from capture**: like OBS's option, the Obs Lite window never appears in recordings or
  in its own preview.
- **System tray icon**, with an option to minimize to the tray.
- **Interface in English, Spanish, German, French, Italian, Polish, Brazilian Portuguese, Russian,
  Japanese and Chinese** (Simplified and Traditional). Brazilian Portuguese was translated by a
  user; all the others but English and Spanish are machine translations, so corrections are
  welcome: each language is one file in [src/i18n/](src/i18n/). Japanese and Chinese use the
  system's font for those characters (on Linux, found with fontconfig); without one, Obs Lite shows
  in English and says why.
- **Update notice**: at start-up it asks GitHub for the latest release and, if there is a newer
  one, says so in a dialog (and in the status bar) with a link to the
  [website](https://25dark25.github.io/ObsLite/), which offers the same kind of file: the
  installer if Obs Lite was installed with it, otherwise the portable zip.
  *File › Check for updates…* checks again on Windows, even with the start-up check off, and
  reports a failed check or that the app is up to date. It also shows a release you skipped.
  A copy installed with the installer also offers *Update now*: it downloads the new installer,
  checks it against its SHA-256 published by GitHub, closes, installs it with only a progress bar
  and opens again (not while recording or while the replay buffer runs), and *Web* next to it for the website. "Don't
  remind me" stops the dialog until the next release; the status-bar link opens it again. Nothing is downloaded unless
  asked; Settings › General turns the start-up check off.
- Sharp preview at 5 fps (up to 30 in Settings › Video, which uses more CPU; recordings are not
  affected): frames are scaled down to the size the preview is drawn at, averaging every pixel,
  so text stays legible.

## Linux

The same interface and recordings, with what Linux desktops allow:

- **Screen or window**: *Sources › + › Screen or Window Capture…* asks the desktop, which shows
  its sharing dialog. With *Remember this decision* ticked it asks only once; choosing the source
  again asks again. Works on Wayland and X11 (through PipeWire).
- **Global hotkeys** go through the desktop, which keeps them: Obs Lite proposes its combinations
  and GNOME asks to confirm them; they can be changed in the system's keyboard settings.
  Push-to-talk needs a desktop that tells when a shortcut is let go; otherwise Mic/Aux stays on
  after the first press.
- **Webcam**: the desktop asks for permission the first time a camera is chosen.
- **Encoding** with GStreamer: VA-API (Intel/AMD) or NVENC if the GPU has them, otherwise x264.
  With VA-API the desktop's frames go to the encoder without leaving the GPU, the region and the
  webcam included.
- **Not on Linux**: application audio, hiding Obs Lite from capture (Wayland cannot keep a window
  out of a capture) and the update notice. So a capture of the whole screen shows Obs Lite, with
  its preview inside itself; capture a window instead, or minimize Obs Lite while recording.
- **Privacy**: the Flatpak has no network access. It can use the display, the GPU, the sound
  server (desktop audio and the microphone; there is no portal for desktop audio) and the *Videos*
  folder; the screen, the webcam, hotkeys and any other folder go through the desktop, which
  asks. The full list, with the reason for each, is in
  [the manifest](packaging/flatpak/io.github._25Dark25.ObsLite.yml).

## Configuration

Everything is set from the interface (*Settings* and the docks) and saved in
`%APPDATA%\obs-lite\settings.json` (on Linux,
`~/.var/app/io.github._25Dark25.ObsLite/config/obs-lite/settings.json`; on macOS,
`~/Library/Application Support/obs-lite/settings.json`, with recordings defaulting to `~/Movies`). Delete that file to go back to the defaults: main display,
cursor captured, desktop audio on, microphone off, 60 fps, native resolution, medium quality,
output to the *Videos* folder, hotkeys `Ctrl+Alt+R` and `Ctrl+Alt+P`, Obs Lite hidden from capture,
notifications off, preview on, update check on, 20 s replay buffer.

*File › Export Settings* saves a copy of the settings in use wherever you choose, as a backup or
to take them to another copy of Obs Lite. To make the portable version fully portable, for example
on a USB drive, save it as `settings.json` next to its `obs-lite.exe` (the portable version opens
that folder in the save window). From its next start, that copy keeps its settings there and leaves
`%APPDATA%` alone. Without that file nothing changes. The folder must be one Obs Lite can write to,
so not *Program Files*.

With *Show notifications* on (*Settings › General*), a notification says when a recording, a replay
or a screenshot has been saved. On Windows the app then registers its name for notifications in
`HKCU\Software\Classes\AppUserModelId\io.github.25Dark25.ObsLite`; uninstalling removes it, and
with the portable version it can be deleted by hand. On Windows, a hotkey that starts or stops the
recording or the replay buffer also shows a small notice at the top of the screen for two seconds,
kept out of every capture (a notification there would end up in a recording of the screen).

Recordings are named after their start time (`2026-10-16 13-45-02.mp4`) and screenshots likewise
(`Screenshot 2026-10-16 13-45-02.png`, or `Captura …` in Spanish).

## Known limitations

- The hardware encoder takes 0.2–1 s to start; that span is not recorded (the status bar shows
  *Preparando…*).
- Until Obs Lite starts again, a recording cut short by a crash or a power cut is a fragmented
  MP4: it plays, but some players show no duration and some editors may not open it. Only the
  last recording started is repaired; for any other, `ffmpeg -i in.mp4 -c copy out.mp4` turns it
  into a regular MP4.
- While the Windows session is locked, Windows delivers no new frames.
- A window resized while recording keeps the recording's size: on Windows it is scaled down to
  fit (never up, so a smaller window stays sharp) and centred, with black around it; on Linux it
  is cropped or padded with black.
- On a laptop with two GPUs the image is captured, and so encoded, on the GPU driving the display
  (usually the integrated one).
- A PC without a GPU driver (for example a virtual machine without graphics acceleration) cannot
  record: colour conversion needs the GPU's video processor.
- One display or window source plus an optional webcam. No streaming, scenes, video filters or other
  codecs: Obs Lite only records.
- Minimize to tray keeps the window minimized and removes its taskbar button (a hidden window would
  stop handling hotkeys); it still appears in Alt+Tab.
- Noise suppression downmixes the microphone to mono.
- With desktop audio set to a specific output device (not *Default*), desktop audio still includes
  the application captured on its own, so that application is heard twice. The application is
  chosen among applications with a window and found again by executable name; if it starts after
  Obs Lite, its audio is picked up when the recording starts.
- Hotkeys need Ctrl or Alt (F-keys excepted), and are off while Settings is open. On Windows,
  push-to-talk can also be Ctrl, Alt, Shift or Caps Lock alone; while it is, Obs Lite is told of
  every key press (it looks only at that key), as Windows has no other way to watch a key alone.
  The key still does what it does in Windows: Caps Lock turns capitals on and off, Alt let go by
  itself selects the menu of the program in front, and Shift can bring up Sticky Keys or Filter
  Keys. On Left Ctrl, push-to-talk turns on about 40 ms late: Obs Lite waits to tell it from AltGr.
- macOS: modifier-only global hotkeys (Ctrl, Alt, Shift, or Caps Lock alone) are **unsupported**
  (Carbon `RegisterEventHotKey` requires a non-modifier key, and Obs Lite avoids requiring
  Accessibility / Input Monitoring permissions for `CGEventTap`). Combination hotkeys such as
  `Ctrl+Alt+V` or `F13` support press and release for push-to-talk.
- macOS: per-output-device system audio selection is **unsupported** (`Settings › Audio` lists
  microphones only; ScreenCaptureKit captures the system mix or per-application audio directly).
- macOS: auto-update checking (`src/update.rs`) is **unsupported** on macOS.
- macOS: native notifications (`UNUserNotificationCenter`) require running from the `.app` bundle
  (they are safely skipped when running an unbundled CLI/Cargo binary).
- macOS: unsigned development `.app`/`.dmg` artifacts trigger Gatekeeper on first launch unless
  signed and notarized with Apple Developer ID credentials, and runtime behavior on physical Apple
  Silicon hardware, physical webcams/microphones, and interactive GUI tray/hotkey flows has not yet
  been tested on physical machines.
- Neither the executable nor the installer has an Authenticode signature (they are signed with
  OpenPGP instead), so Windows SmartScreen may warn before running them the first time and the
  installer shows an unknown publisher.
- The installer is per user: each Windows account that wants Obs Lite installs it. Uninstalling
  keeps the settings in `%APPDATA%\obs-lite`.
- A replay starts at a keyframe (one every 2 s), so it is up to 2 s longer than the maximum
  replay time.
- Linux: the Flatpak bundle is not updated by `flatpak update`, and with no network access there
  is no update notice; new versions are on the Releases page.
- Linux: a folder outside *Videos* can only be chosen with *Browse*, which grants access to it.
- Linux: tested on GNOME in a virtual machine without a GPU, where the window is drawn in
  software (about 6 % of a CPU core while idle and silent, more while the meters move), and on
  COSMIC with Intel VA-API. KDE Plasma, X11, AMD and recording with NVENC have not been tested.
- COSMIC (Pop!_OS 24.04): its screen-sharing portal crashes now and then (a COSMIC bug).
  Obs Lite shares the screen again by itself; a recording keeps going, with the picture frozen
  for under a second. COSMIC has no global-shortcuts portal yet, so hotkeys do not work there (the
  status bar says so at start-up).

## macOS

`ObsLite-mac` maintains an active macOS-only CI/CD pipeline (`.github/workflows/macos.yml` and
`.github/workflows/macos-release.yml`) while preserving upstream Windows/Linux source code and
shared abstractions for periodic upstream synchronization (`upstream-sync/YYYY-MM-DD` branches
sourced from read-only `25Dark25/ObsLite`).

The macOS port implements the shared `crate::platform` interface using native Apple frameworks via
a compiled Swift static bridge (`native/macos/*.swift`) linked into Rust (`src/mac/*.rs`).

### macOS Feature Status

Status labels below follow strict evidence rules (**Implemented**, **Tested**, **Partially implemented**,
**Unsupported**, **Not yet tested**):

| Feature | Status | Details & Scope |
|---|---|---|
| ScreenCaptureKit Display / Window / Region capture, cursor, hide from capture | **Implemented** + **Tested** | Tested on Intel macOS host (live `--selftest`, region crop, screenshots, `NSWindow.sharingType` + SCK process exclusion). Physical Apple Silicon hardware is **Not yet tested**. |
| VideoToolbox H.264 (HW-preferred + SW fallback) + AudioToolbox AAC + fMP4 crash recovery | **Implemented** + **Tested** | Tested on Intel macOS host (1080p/4K benchmarks, `--selftest`, synthetic HW/SW VideoToolbox + AAC tests, `moof`/`mdat` crash truncation + `mp4::repair`). |
| Core Audio Microphone + RNNoise + ScreenCaptureKit System/App Audio | **Implemented** | Unit-tested for Core Audio device enumeration, sample normalization, and `bundleIdentifier` helper matching. Physical microphone/application audio playback and physical Apple Silicon are **Not yet tested** end-to-end. |
| AVFoundation Camera (`CameraShared` overlay) | **Implemented** | Unit-tested for enumeration safety, `best_mode`, and BGRA stride packing; synthetic webcam overlay tested via `--selftest ... webcam`. Physical webcam hardware is **Not yet tested**. |
| Replay buffer, Pause/Resume, Screenshots, Live webcam drag/resize | **Implemented** + **Tested** | Tested end-to-end via `--selftest 6 pause 720 replay preview shot region webcam` and unit tests (`a_moved_webcam_leaves_the_screen_behind_it`, `mp4_muxer`). |
| Carbon Global Hotkeys (`RegisterEventHotKey` press/release) | **Implemented** | Unit-tested for Carbon virtual keycode/modifier mapping and invalid combination reporting. Modifier-only hotkeys (Ctrl/Alt/Shift/Caps Lock alone) are **Unsupported** (`alone() == false`, avoiding `CGEventTap` Input Monitoring/Accessibility requirements). Interactive hotkey trigger tests in GUI are **Not yet tested**. |
| Per-output-device System Audio selection | **Unsupported** | `InputKind::System` returns an empty device list honestly because ScreenCaptureKit captures the system mix or per-app filter directly rather than targeting a Core Audio output device UID. |
| Auto-updater (`src/update.rs`) | **Unsupported** | `ObsLite-mac` fork does not consume upstream `25Dark25/ObsLite` Windows/Linux release feeds; update check UI remains Windows-only. |
| Native Notifications, Flash HUD, Menu Bar / Dock policy, Finder Reveal, Locale/CoreText CJK, Single-Instance | **Implemented** | Locale mapping, CoreText `.ttc` CJK font resolution, and Unix-socket single-instance are **Tested** via unit tests. Bundled `.app` `UNUserNotificationCenter` and interactive GUI tray/`NSPanel` flash HUD are **Not yet tested** interactively. |
| Universal `.app` + `.dmg` packaging | **Implemented** + **Tested** | Validated with `lipo -info` (`x86_64 arm64`), `otool -arch all -L`, `plutil -lint Info.plist`, and `hdiutil verify`. |

## Verifying a release

Each release zip, installer and Flatpak bundle has a detached signature (`.asc`) made with this
OpenPGP key:

```
A7FC EDEA D7E6 C343 7312  284A 442D A687 E0FF 73EE
```

1. Import the key and check that the fingerprint matches the one above **and** the one published
   in at least one other independent place (for example <https://github.com/25Dark25.gpg>):

   ```sh
   curl -sL https://github.com/25Dark25.gpg | gpg --import
   gpg --fingerprint A7FCEDEAD7E6C3437312284A442DA687E0FF73EE
   ```

2. Verify the signature of the zip (or, the same way, of the `.msi` or the `.flatpak`):

   ```sh
   gpg --verify obs-lite-0.9.9-portable-windows-x64.zip.asc obs-lite-0.9.9-portable-windows-x64.zip
   ```

   The output must say `Good signature` and show the fingerprint above.

3. Optionally, compare the file's SHA-256 with the one in the release notes:
   `sha256sum obs-lite-0.9.9-portable-windows-x64.zip`, or on Windows
   `Get-FileHash obs-lite-0.9.9-portable-windows-x64.zip -Algorithm SHA256`.

Releases after 0.8.0 also have a build provenance attestation from GitHub for each file. It shows
that the file was built by this repository's *Release build* workflow, and from which commit. With
the [GitHub CLI](https://cli.github.com/):

```sh
gh attestation verify obs-lite-<version>-portable-windows-x64.zip -R 25Dark25/ObsLite
```

Releases after 0.9.9 also have that attestation as a file, `obs-lite-<version>.sigstore.json`,
to verify without asking GitHub for it (add `--bundle obs-lite-<version>.sigstore.json` to the
command above), and an SBOM in CycloneDX format for each system (`*.cdx.json`): the crates
compiled into the program, with their versions, licenses and hashes.

`gpg` ships with [Gpg4win](https://gpg4win.org/) and with Git for Windows.

### Verifying macOS releases (`ObsLite-mac`)

Upstream `25Dark25`'s OpenPGP `.asc` signatures above apply only to upstream Windows and Linux releases.
Universal macOS releases from [`ianz56/ObsLite-mac`](https://github.com/ianz56/ObsLite-mac/releases)
include `SHA256SUMS`, CycloneDX SBOMs (`obs-lite-<version>-macos-{x86_64,arm64}.cdx.json`), and a
GitHub build provenance attestation bundle (`obs-lite-<version>-macos.sigstore.json`):

```sh
shasum -a 256 -c SHA256SUMS
gh attestation verify obs-lite-<version>-macos-universal-unsigned.dmg \
  -R ianz56/ObsLite-mac \
  --bundle obs-lite-<version>-macos.sigstore.json
```

When signed and notarized with Apple Developer ID credentials, also verify the bundle signature and Gatekeeper assessment:

```sh
codesign --verify --strict --verbose=2 "/Applications/Obs Lite.app"
spctl --assess --type execute --verbose "/Applications/Obs Lite.app"
```

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org).

- Committers and reviewers: [25Dark25](https://github.com/25Dark25). Pull requests from others
  are reviewed before merging, including changes to the workflows and build files.
- Approvers: [25Dark25](https://github.com/25Dark25).

Once signing starts, only `obs-lite.exe` and the MSI installer are signed, and only when built by
[`release-build.yml`](.github/workflows/release-build.yml) on GitHub's hosted runners from `main`.
Every signing request is approved by hand. Windows shows *SignPath Foundation* as the publisher.

Privacy policy: see [Privacy](#privacy). Obs Lite collects no data and has no telemetry. Its only
automatic network request is the update check at start-up, on by default, which asks GitHub for the
latest version and can be turned off in *Settings › General*.

## Development

Before a pull request, see [CONTRIBUTING.md](CONTRIBUTING.md).

Requires Rust 1.95 or later and the MSVC Build Tools with the Windows SDK (used to embed the icon).

```powershell
cargo build --release
.\target\release\obs-lite.exe
```

On Linux, the Flatpak is built from the repository root with `flatpak-builder` and the Flathub
remote (the build has no network, so the crates are vendored first):

```sh
cargo vendor --locked vendor > /dev/null
flatpak-builder --user --install-deps-from=flathub --force-clean --install \
  build-flatpak packaging/flatpak/io.github._25Dark25.ObsLite.yml
```

A build outside Flatpak needs the GStreamer development files, and a desktop entry named
`io.github._25Dark25.ObsLite.desktop` in `~/.local/share/applications` for global hotkeys (the
desktop identifies apps by it; `packaging/flatpak` has one). Ubuntu/Debian package names:

```sh
sudo apt install libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev   # to build
sudo apt install gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-bad \
  gstreamer1.0-plugins-ugly gstreamer1.0-libav     # to record: VA-API, NVENC, x264, AAC, MP4
cargo build --release
```

It uses the first H.264 encoder that is installed and encodes a test picture: VA-API (Intel/AMD),
NVENC, x264, then OpenH264.

On macOS (13.0+, Xcode Command Line Tools or Xcode installed), `build.rs` compiles `native/macos/*.swift`
into a static bridge library automatically:

```sh
cargo build --locked --release
./target/release/obs-lite --selftest 5 /tmp/selftest.mp4
```

To build a universal `.app` and `.dmg` locally from both targets:

```sh
rustup target add x86_64-apple-darwin aarch64-apple-darwin
MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --locked --release --target x86_64-apple-darwin
MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --locked --release --target aarch64-apple-darwin
icns=$(find target/aarch64-apple-darwin/release/build -name icon.icns | head -n 1)
packaging/macos/package.sh \
  --x86_64 target/x86_64-apple-darwin/release/obs-lite \
  --arm64 target/aarch64-apple-darwin/release/obs-lite \
  --icns "$icns" \
  --out-dir dist-macos
```

`--selftest` records the primary display plus desktop audio through the same pipeline as the app:

```powershell
.\target\release\obs-lite.exe --selftest 6 test.mp4            # 6 s at 1080p60
.\target\release\obs-lite.exe --selftest 6 test.mp4 pause 720  # pauses the middle third, 720p output
.\target\release\obs-lite.exe --selftest 6 test.mp4 replay     # also saves the last 3 s as test-replay.mp4
```

It prints captured, encoded and dropped frame counts. The installer is built from a release build
with [WiX](https://wixtoolset.org/) 6.0.2 (`installer/build.ps1`).

The website in `site/` is published to GitHub Pages by `.github/workflows/pages.yml`, on each push
to `site/` and each published release; `sh site/build.sh OUT_DIR` builds it locally (it needs `gh`, to
fill in the latest release's version, sizes and hashes, and `perl`). `site/index.html` is one template
for every language and `site/i18n/<language>.json` holds its texts: each language must have every
text, or the build stops. The build writes one page per language (`/es/`, `/de/`…) with its
`hreflang` links, the FAQ as structured data, and `sitemap.xml`. The main page opens in the language chosen
before in the menu or, failing that, the first of the browser's languages the site has; search
engines, which crawl in English, see every page through the `hreflang` links. After each deploy the
workflow sends the pages in `sitemap.xml` to [IndexNow](https://www.indexnow.org/) (Bing, Yandex and
others), so those search engines recrawl them without waiting.

### How it works

```
screen (Duplication) / window (WGC) ─┐
webcam (Media Foundation) ───────────┴─► GPU canvas (region crop + webcam overlay)
                                                │
recording clock ───────────────────► video thread converts the canvas every 1/fps
                                     to NV12 (GPU video processor, scaling) into a queue
WASAPI desktop + mic + app ─► mixer paced by the same clock (fills silence)
                                                │
      H.264 encoder (hardware, or software) + AAC encoder ─► packets ─┬─► MP4 writer
                                                    replay buffer (in memory) ◄─┘ ─► MP4 on save
```

- `src/app.rs`: user interface (egui) and recording lifecycle.
- `src/media.rs`: recording clock, encoded packets, recording file and replay buffer.
- `src/capture.rs`, `src/camera.rs`, `src/audio.rs`: sources, preview and picture helpers, webcam
  overlay, audio inputs, noise suppression and mixer.
- `src/linux/`: the Linux side: ScreenCast portal (`portal.rs`), PipeWire capture
  (`capture.rs`), GStreamer encoding and MP4 (`encoder.rs`), audio (`audio.rs`), webcam through
  the Camera portal (`camera.rs`), hotkeys through the GlobalShortcuts portal (`hotkeys.rs`), system
  calls (`sys.rs`).
- `src/win/`: the Windows side: capture sessions (`capture.rs`), display duplication
  (`duplication.rs`), canvas, frame queue and encoder
  (`encoder.rs`), Media Foundation (`mf.rs`), WASAPI (`audio.rs`), webcam (`camera.rs`), hotkeys
  (`hotkeys.rs`) and system calls (`sys.rs`).
- `src/mac/` and `native/macos/`: the macOS side: ScreenCaptureKit capture (`capture.rs`,
  `capture.swift`), VideoToolbox + AudioToolbox AAC encoder (`encoder.rs`, `encoder.swift`),
  pure-Rust fragmented MP4 muxer (`mp4_muxer.rs`), Core Audio + ScreenCaptureKit audio (`audio.rs`,
  `audio_camera.swift`), AVFoundation camera (`camera.rs`), Carbon hotkeys (`hotkeys.rs`,
  `system.swift`), and OS/AppKit/CoreText/UserNotifications integration (`sys.rs`).
- `src/hotkeys.rs`: hotkeys as text in the settings; registering them is platform code.
- `src/config.rs`: settings and their defaults.
- `packaging/flatpak/`: the Flatpak manifest, desktop entry and AppStream metadata.
- `packaging/macos/`: macOS `Info.plist`, `entitlements.plist`, and universal `.app`/`.dmg` packager (`package.sh`).
- `build.rs`: draws the icon (`icon64.rgba`, `.ico`, `icon256.png`, `icon.icns`) and compiles the macOS Swift static bridge on macOS targets.

## Privacy

Obs Lite collects no data: no telemetry, no analytics, no accounts. Recordings, screenshots and
settings stay on your computer, in the folders shown in Settings. On Windows it goes online only
to GitHub, in these cases:

- **Update check**, on by default: at start-up it asks `api.github.com` for the latest release.
  *Settings › General* turns it off. *File › Check for updates…* makes the same request when you
  choose it.
- ***Update now***, only when you click it: it downloads the new installer from
  `github.com/25Dark25/ObsLite/releases`.

Those requests carry nothing but the program's name and version (`obs-lite/<version>`); GitHub sees
your IP address like for any web page, under the
[GitHub Privacy Statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
Links in the app (the website, a release page) open in your browser. On Linux, Obs Lite has no
network access at all.

## Security

Please report vulnerabilities privately; see [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE). Each release also ships `THIRD-PARTY-LICENSES.html` with the licenses of the
crates compiled into `obs-lite.exe`, generated with [cargo-about](https://github.com/EmbarkStudios/cargo-about)
(`cargo about generate --locked --fail about.hbs -o THIRD-PARTY-LICENSES.html`).
