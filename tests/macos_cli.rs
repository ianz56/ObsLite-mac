#![cfg(target_os = "macos")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn plist_buddy_print(plist: &Path, key: &str) -> String {
    let out = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", &format!("Print :{key}")])
        .arg(plist)
        .output()
        .expect("failed to execute /usr/libexec/PlistBuddy");
    assert!(
        out.status.success(),
        "PlistBuddy failed for {} key '{key}': {}",
        plist.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn parse_top_level_boxes(data: &[u8]) -> Vec<[u8; 4]> {
    let mut kinds = Vec::new();
    let mut at = 0usize;
    while at + 8 <= data.len() {
        let size32 = u32::from_be_bytes(data[at..at + 4].try_into().unwrap());
        let kind: [u8; 4] = data[at + 4..at + 8].try_into().unwrap();
        let size = match size32 {
            0 => panic!("unexpected zero-sized MP4 box at offset {at}"),
            1 => {
                assert!(
                    at + 16 <= data.len(),
                    "truncated 64-bit MP4 box header at offset {at}"
                );
                u64::from_be_bytes(data[at + 8..at + 16].try_into().unwrap()) as usize
            }
            n => n as usize,
        };
        assert!(
            size >= 8 && at + size <= data.len(),
            "invalid MP4 box {:?} at {at}: size={size}, len={}",
            std::str::from_utf8(&kind).unwrap_or("????"),
            data.len()
        );
        kinds.push(kind);
        at += size;
    }
    assert_eq!(at, data.len(), "trailing bytes after final MP4 box");
    kinds
}

#[test]
fn packaging_plists_are_valid_and_contain_required_keys() {
    let root = repo_root();
    let info_plist = root.join("packaging/macos/Info.plist");
    let entitlements_plist = root.join("packaging/macos/entitlements.plist");

    assert!(info_plist.is_file(), "missing {}", info_plist.display());
    assert!(
        entitlements_plist.is_file(),
        "missing {}",
        entitlements_plist.display()
    );

    for plist in [&info_plist, &entitlements_plist] {
        let lint = Command::new("plutil")
            .arg("-lint")
            .arg(plist)
            .output()
            .expect("failed to execute plutil");
        assert!(
            lint.status.success(),
            "plutil -lint failed for {}: {}{}",
            plist.display(),
            String::from_utf8_lossy(&lint.stdout),
            String::from_utf8_lossy(&lint.stderr)
        );
    }

    let bundle_id = plist_buddy_print(&info_plist, "CFBundleIdentifier");
    assert!(
        !bundle_id.is_empty(),
        "CFBundleIdentifier must not be empty"
    );
    assert_eq!(
        plist_buddy_print(&info_plist, "LSMinimumSystemVersion"),
        "13.0"
    );

    for usage_key in [
        "NSScreenCaptureUsageDescription",
        "NSMicrophoneUsageDescription",
        "NSCameraUsageDescription",
    ] {
        let val = plist_buddy_print(&info_plist, usage_key);
        assert!(
            !val.is_empty(),
            "{usage_key} must be present and non-empty in Info.plist"
        );
    }

    assert_eq!(
        plist_buddy_print(&entitlements_plist, "com.apple.security.device.audio-input"),
        "true"
    );
    assert_eq!(
        plist_buddy_print(&entitlements_plist, "com.apple.security.device.camera"),
        "true"
    );
    assert_eq!(
        plist_buddy_print(&entitlements_plist, "com.apple.security.cs.allow-jit"),
        "false"
    );
}

#[test]
fn package_script_and_workflows_pass_structural_checks() {
    let root = repo_root();
    let package_sh = root.join("packaging/macos/package.sh");
    assert!(package_sh.is_file(), "missing {}", package_sh.display());

    let bash_check = Command::new("bash")
        .arg("-n")
        .arg(&package_sh)
        .output()
        .expect("failed to execute bash -n");
    assert!(
        bash_check.status.success(),
        "bash -n failed for {}: {}",
        package_sh.display(),
        String::from_utf8_lossy(&bash_check.stderr)
    );

    let script = fs::read_to_string(&package_sh).expect("read package.sh");
    for required in [
        "lipo -create",
        "otool -arch all -L",
        "plutil -lint",
        "codesign --force --options runtime",
        "hdiutil create",
        "hdiutil verify",
        "xcrun notarytool submit",
    ] {
        assert!(
            script.contains(required),
            "package.sh missing expected step '{required}'"
        );
    }

    let ci_yml = fs::read_to_string(root.join(".github/workflows/macos.yml"))
        .expect("read .github/workflows/macos.yml");
    for required in [
        "branches: [feature/macos-port, main]",
        "rustfmt --edition 2024 --check",
        "cargo test --locked",
        "cargo clippy --locked --all-targets -- -D warnings",
        "x86_64-apple-darwin",
        "aarch64-apple-darwin",
        "MACOSX_DEPLOYMENT_TARGET: \"13.0\"",
        "packaging/macos/package.sh",
        "lipo -info",
        "otool -arch all -L",
        "plutil -lint",
        "hdiutil verify",
        "cargo-deny",
        "zizmor",
    ] {
        assert!(
            ci_yml.contains(required),
            ".github/workflows/macos.yml missing expected token '{required}'"
        );
    }

    for retired in [
        ".github/workflows/ci.yml",
        ".github/workflows/release-build.yml",
        ".github/workflows/pages.yml",
    ] {
        assert!(
            !root.join(retired).exists(),
            "{retired} must be retired out of .github/workflows/"
        );
    }
    for archived in [
        ".github/workflows-upstream/ci.yml",
        ".github/workflows-upstream/release-build.yml",
        ".github/workflows-upstream/pages.yml",
    ] {
        assert!(
            root.join(archived).is_file(),
            "retired upstream workflow missing at {archived}"
        );
    }
    for preserved in ["src/win", "src/linux", "installer", "packaging/flatpak"] {
        assert!(
            root.join(preserved).exists(),
            "upstream directory {preserved} must remain preserved"
        );
    }

    let codeql_yml = fs::read_to_string(root.join(".github/workflows/codeql.yml"))
        .expect("read .github/workflows/codeql.yml");
    assert!(codeql_yml.contains("os: macos-15"));
    assert!(!codeql_yml.contains("windows-latest"));
    assert!(!codeql_yml.contains("libgstreamer1.0-dev"));

    let deny_toml = fs::read_to_string(root.join("deny.toml")).expect("read deny.toml");
    assert!(deny_toml.contains("x86_64-apple-darwin"));
    assert!(deny_toml.contains("aarch64-apple-darwin"));

    let release_yml = fs::read_to_string(root.join(".github/workflows/macos-release.yml"))
        .expect("read .github/workflows/macos-release.yml");
    for required in [
        "workflow_dispatch",
        "ubuntu-24.04",
        "x86_64-apple-darwin",
        "aarch64-apple-darwin",
        "MACOSX_DEPLOYMENT_TARGET: \"13.0\"",
        "cargo cyclonedx",
        "packaging/macos/package.sh",
        "MACOS_CERT_P12",
        "MACOS_NOTARY_KEY",
        "name: macos-universal",
        "name: macos-sbom",
        "SHA256SUMS",
        "actions/attest",
    ] {
        assert!(
            release_yml.contains(required),
            ".github/workflows/macos-release.yml missing expected token '{required}'"
        );
    }
    assert!(
        !release_yml.contains("merge-multiple: true"),
        "macos-release.yml checksums job must not download intermediate thin artifacts"
    );
}

#[test]
fn cli_selftest_720p_produces_valid_regular_mp4_or_skips_without_tcc() {
    // Avoid triggering an interactive TCC prompt in headless/unprivileged CI runners.
    // SAFETY: `CGPreflightScreenCaptureAccess` is a thread-safe CoreGraphics query with no arguments.
    if !unsafe { CGPreflightScreenCaptureAccess() } {
        eprintln!(
            "SKIP: TCC Screen Recording permission is not granted in this environment; skipping --selftest 2 <tmp.mp4> 720"
        );
        return;
    }

    let tmp_path =
        std::env::temp_dir().join(format!("obs-lite-cli-selftest-{}.mp4", std::process::id()));
    let _guard = TempFileGuard(tmp_path.clone());
    let _ = fs::remove_file(&tmp_path);

    let bin = env!("CARGO_BIN_EXE_obs-lite");
    let out = Command::new(bin)
        .arg("--selftest")
        .arg("2")
        .arg(&tmp_path)
        .arg("720")
        .output()
        .expect("failed to launch obs-lite --selftest");

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    if !out.status.success() {
        let combined = format!("{stdout}\n{stderr}");
        if combined.contains("Screen Recording permission")
            || combined.contains("TCC")
            || combined.contains("no capture sources")
            || combined.contains("Failed to query ScreenCaptureKit shareable content")
        {
            eprintln!("SKIP: ScreenCaptureKit unavailable in this environment:\n{combined}");
            return;
        }
        panic!(
            "obs-lite --selftest 2 {} 720 failed with {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            tmp_path.display(),
            out.status
        );
    }

    let meta = fs::metadata(&tmp_path).expect("selftest MP4 output file missing");
    assert!(
        meta.len() > 256,
        "expected non-zero selftest MP4 file, got {} bytes",
        meta.len()
    );

    let bytes = fs::read(&tmp_path).expect("read selftest MP4");
    let boxes = parse_top_level_boxes(&bytes);
    assert_eq!(
        boxes.first(),
        Some(b"ftyp"),
        "expected ftyp first, got {boxes:?}"
    );
    assert_eq!(
        boxes.last(),
        Some(b"moov"),
        "expected moov at end, got {boxes:?}"
    );
    assert!(
        !boxes.contains(b"moof"),
        "expected zero moof boxes in finalized regular MP4, got {boxes:?}"
    );
    assert_eq!(
        boxes.iter().filter(|k| *k == b"moov").count(),
        1,
        "expected exactly one moov box, got {boxes:?}"
    );
    assert!(
        boxes.contains(b"mdat"),
        "expected mdat box in selftest MP4, got {boxes:?}"
    );
}
