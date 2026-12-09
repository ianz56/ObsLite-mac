//! Draws the app icon and embeds it in the executable, and compiles the native macOS Swift bridge.
//!
//! The same drawing is written as a multi-size .ico (for Explorer and the taskbar), as raw
//! RGBA (for the window icon), as a 256 px PNG (for the Linux desktop entry, installed by
//! the Flatpak build), and as a multi-size .icns (for the macOS .app bundle), so there is a
//! single source of truth.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Renders the icon at `size`×`size` as straight-alpha RGBA, with `ss`×`ss` supersampling.
fn render_ss(size: u32, ss: u32) -> Vec<u8> {
    let s = size as f32;
    let mut out = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let mut acc = [0f32; 4]; // premultiplied
            for sy in 0..ss {
                for sx in 0..ss {
                    let px = (x as f32 + (sx as f32 + 0.5) / ss as f32) / s;
                    let py = (y as f32 + (sy as f32 + 0.5) / ss as f32) / s;
                    let [r, g, b, a] = shade(px, py);
                    acc[0] += r * a;
                    acc[1] += g * a;
                    acc[2] += b * a;
                    acc[3] += a;
                }
            }
            let n = (ss * ss) as f32;
            let a = acc[3] / n;
            let i = ((y * size + x) * 4) as usize;
            if a > 0.0 {
                for c in 0..3 {
                    out[i + c] = ((acc[c] / n / a).clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
            out[i + 3] = (a * 255.0).round() as u8;
        }
    }
    out
}

/// Renders the icon at `size`×`size` as straight-alpha RGBA, with 4×4 supersampling.
fn render(size: u32) -> Vec<u8> {
    render_ss(size, 4)
}

/// Premultiplied 2×2 box downsample from `size`×`size` to `(size/2)`×`(size/2)`.
fn downsample_2x(rgba: &[u8], size: u32) -> Vec<u8> {
    let half = size / 2;
    let mut out = vec![0u8; (half * half * 4) as usize];
    for y in 0..half {
        for x in 0..half {
            let mut acc = [0f32; 4];
            for dy in 0..2 {
                for dx in 0..2 {
                    let si = (((y * 2 + dy) * size + (x * 2 + dx)) * 4) as usize;
                    let a = rgba[si + 3] as f32 / 255.0;
                    acc[0] += (rgba[si] as f32 / 255.0) * a;
                    acc[1] += (rgba[si + 1] as f32 / 255.0) * a;
                    acc[2] += (rgba[si + 2] as f32 / 255.0) * a;
                    acc[3] += a;
                }
            }
            let a = acc[3] / 4.0;
            let di = ((y * half + x) * 4) as usize;
            if a > 0.0 {
                for c in 0..3 {
                    out[di + c] = ((acc[c] / 4.0 / a).clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
            out[di + 3] = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    out
}

fn encode_png(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut encoder = png::Encoder::new(&mut buf, size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(rgba).unwrap();
    buf
}

/// Writes an Apple `.icns` container with `ic07` (128), `ic08` (256), `ic09` (512), `ic10` (1024).
fn write_icns(path: &Path) {
    let r1024 = render_ss(1024, 2);
    let r512 = downsample_2x(&r1024, 1024);
    let r256 = downsample_2x(&r512, 512);
    let r128 = downsample_2x(&r256, 256);

    let chunks: [(&[u8; 4], Vec<u8>); 4] = [
        (b"ic07", encode_png(128, &r128)),
        (b"ic08", encode_png(256, &r256)),
        (b"ic09", encode_png(512, &r512)),
        (b"ic10", encode_png(1024, &r1024)),
    ];

    let total_len: u32 = 8 + chunks.iter().map(|(_, data)| 8 + data.len() as u32).sum::<u32>();
    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&total_len.to_be_bytes());
    for (tag, data) in chunks {
        out.extend_from_slice(tag);
        out.extend_from_slice(&(8 + data.len() as u32).to_be_bytes());
        out.extend_from_slice(&data);
    }
    fs::write(path, out).expect("write icon.icns");
}

/// Colour at normalized coordinates: a rounded tile in the app's blue with a white ring and a red
/// dot (a dark tile looked like another recorder's icon).
fn shade(x: f32, y: f32) -> [f32; 4] {
    let (dx, dy) = (x - 0.5, y - 0.5);
    let d = (dx * dx + dy * dy).sqrt();
    if d < 0.2 {
        return [0.90, 0.28, 0.30, 1.0];
    }
    if (0.27..0.33).contains(&d) {
        return [0.95, 0.95, 0.96, 1.0];
    }
    // Rounded square with corner radius 0.22 inside a 0.04 margin.
    let (m, r) = (0.04, 0.22);
    let qx = (dx.abs() - (0.5 - m - r)).max(0.0);
    let qy = (dy.abs() - (0.5 - m - r)).max(0.0);
    if (qx * qx + qy * qy).sqrt() <= r {
        let t = y; // subtle vertical gradient, around the app's blue (#284CB8)
        return [0.18 - 0.05 * t, 0.33 - 0.07 * t, 0.76 - 0.10 * t, 1.0];
    }
    [0.0, 0.0, 0.0, 0.0]
}

/// Encodes RGBA images as an .ico with 32-bit BMP entries.
fn ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&size| bmp_entry(size, &render(size))).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&size, data) in sizes.iter().zip(&images) {
        let dim = if size >= 256 { 0 } else { size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for data in images {
        out.extend_from_slice(&data);
    }
    out
}

fn bmp_entry(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&(size as i32 * 2).to_le_bytes()); // colour + mask
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            out.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    let mask_row = size.div_ceil(32) * 4;
    out.resize(out.len() + (mask_row * size) as usize, 0);
    out
}

#[derive(Debug)]
enum Json {
    Object(BTreeMap<String, Json>),
    Array(Vec<Json>),
    Str(String),
    Other,
}

impl Json {
    fn as_object(&self) -> Option<&BTreeMap<String, Json>> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[Json]> {
        match self {
            Self::Array(arr) => Some(arr),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&Json> {
        self.as_object()?.get(key)
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn parse(input: &'a str) -> Option<Json> {
        let mut p = Self { bytes: input.as_bytes(), pos: 0 };
        p.value()
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn value(&mut self) -> Option<Json> {
        self.skip_ws();
        let b = *self.bytes.get(self.pos)?;
        match b {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => self.string().map(Json::Str),
            _ => {
                while self.pos < self.bytes.len() {
                    let c = self.bytes[self.pos];
                    if matches!(c, b',' | b'}' | b']') || c.is_ascii_whitespace() {
                        break;
                    }
                    self.pos += 1;
                }
                Some(Json::Other)
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        if *self.bytes.get(self.pos)? != b'"' {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Some(out),
                b'\\' => {
                    let esc = *self.bytes.get(self.pos)?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        _ => out.push(esc as char),
                    }
                }
                _ => out.push(b as char),
            }
        }
        None
    }

    fn array(&mut self) -> Option<Json> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if *self.bytes.get(self.pos)? == b']' {
                self.pos += 1;
                return Some(Json::Array(items));
            }
            items.push(self.value()?);
            self.skip_ws();
            match *self.bytes.get(self.pos)? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Some(Json::Array(items));
                }
                _ => return None,
            }
        }
    }

    fn object(&mut self) -> Option<Json> {
        self.pos += 1; // '{'
        let mut map = BTreeMap::new();
        loop {
            self.skip_ws();
            if *self.bytes.get(self.pos)? == b'}' {
                self.pos += 1;
                return Some(Json::Object(map));
            }
            let key = self.string()?;
            self.skip_ws();
            if *self.bytes.get(self.pos)? != b':' {
                return None;
            }
            self.pos += 1;
            let val = self.value()?;
            map.insert(key, val);
            self.skip_ws();
            match *self.bytes.get(self.pos)? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Some(Json::Object(map));
                }
                _ => return None,
            }
        }
    }
}

fn build_macos(out: &Path) {
    write_icns(&out.join("icon.icns"));

    println!("cargo:rerun-if-changed=native/macos/bridge.h");
    let swift_dir = Path::new("native/macos");
    let mut swift_files: Vec<PathBuf> = fs::read_dir(swift_dir)
        .expect("read native/macos")
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension().and_then(|e| e.to_str()) == Some("swift")).then_some(path)
        })
        .collect();
    swift_files.sort();
    assert!(!swift_files.is_empty(), "no .swift files found in native/macos");
    for file in &swift_files {
        println!("cargo:rerun-if-changed={}", file.display());
    }

    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("CARGO_CFG_TARGET_ARCH");
    let swift_target = match arch.as_str() {
        "x86_64" => "x86_64-apple-macosx13.0",
        "aarch64" => "arm64-apple-macosx13.0",
        other => panic!("unsupported macOS target arch: {other}"),
    };

    let sdk_path = env::var("SDKROOT")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let output = Command::new("xcrun")
                .args(["--show-sdk-path"])
                .output()
                .expect("run xcrun --show-sdk-path");
            assert!(output.status.success(), "xcrun --show-sdk-path failed: {}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8(output.stdout).expect("UTF-8 sdk path").trim().to_owned()
        });

    let module_cache = out.join("swift-module-cache");
    fs::create_dir_all(&module_cache).expect("create swift-module-cache");

    let static_lib = out.join("libobs_lite_mac_bridge.a");
    let mut cmd = Command::new("swiftc");
    cmd.args([
        "-emit-library",
        "-static",
        "-parse-as-library",
        "-swift-version",
        "5",
        "-target",
        swift_target,
        "-sdk",
        &sdk_path,
        "-module-cache-path",
    ])
    .arg(&module_cache);
    if env::var("OPT_LEVEL").as_deref() != Ok("0") {
        cmd.arg("-O");
    }
    for file in &swift_files {
        cmd.arg(file);
    }
    cmd.arg("-o").arg(&static_lib);

    let status = cmd.status().expect("invoke swiftc");
    assert!(status.success(), "swiftc failed to compile native/macos/*.swift");

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=obs_lite_mac_bridge");

    let target_info_out = Command::new("swiftc")
        .args(["-print-target-info", "-target", swift_target])
        .output()
        .expect("run swiftc -print-target-info");
    assert!(
        target_info_out.status.success(),
        "swiftc -print-target-info failed: {}",
        String::from_utf8_lossy(&target_info_out.stderr)
    );
    let target_info_str = String::from_utf8(target_info_out.stdout).expect("UTF-8 swiftc target info");
    let target_info = JsonParser::parse(&target_info_str).expect("parse swiftc -print-target-info JSON");

    let mut runtime_paths = Vec::new();
    if let Some(paths) = target_info.get("paths").and_then(|p| p.get("runtimeLibraryPaths")).and_then(Json::as_array) {
        for item in paths {
            if let Some(s) = item.as_str() {
                let p = PathBuf::from(s);
                if p.exists() {
                    println!("cargo:rustc-link-search=native={}", p.display());
                    runtime_paths.push(p);
                }
            }
        }
    }

    if let Some(libs) = target_info.get("target").and_then(|t| t.get("compatibilityLibraries")).and_then(Json::as_array) {
        for entry in libs {
            if let Some(name) = entry.get("libraryName").and_then(Json::as_str)
                && runtime_paths.iter().any(|dir| dir.join(format!("lib{name}.a")).exists())
            {
                println!("cargo:rustc-link-lib=static={name}");
            }
        }
    }

    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");

    for framework in [
        "ScreenCaptureKit",
        "VideoToolbox",
        "CoreMedia",
        "CoreVideo",
        "CoreAudio",
        "AudioToolbox",
        "AVFoundation",
        "IOSurface",
        "CoreGraphics",
        "CoreImage",
        "Metal",
        "Carbon",
        "UserNotifications",
        "AppKit",
        "Foundation",
        "CoreText",
        "UniformTypeIdentifiers",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out.join("icon64.rgba"), render(64)).unwrap();
    let ico_path = out.join("icon.ico");
    fs::write(&ico_path, ico(&[16, 24, 32, 48, 64, 256])).unwrap();
    fs::write(out.join("icon256.png"), encode_png(256, &render(256))).unwrap();

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap());
        res.set("FileDescription", "obs-lite");
        res.set("ProductName", "obs-lite");
        res.compile().expect("embed Windows resources");
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        build_macos(&out);
    }
}
