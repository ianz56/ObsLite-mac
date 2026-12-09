#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: package.sh [OPTIONS]

Build a universal macOS .app bundle, .app.zip, and .dmg from thin x86_64 and arm64 binaries.

Required options:
  --x86_64 <path>               Path to x86_64-apple-darwin obs-lite binary
  --arm64 <path>                Path to aarch64-apple-darwin obs-lite binary
  --icns <path>                 Path to icon.icns
  --out-dir <dir>               Output directory for Obs Lite.app, .app.zip, and .dmg

Optional options:
  --version <ver>               Bundle/package version (defaults to Cargo.toml package.version)
  --license <path>              Path to LICENSE file (defaults to <repo>/LICENSE)
  --third-party-licenses <path> Optional path to THIRD-PARTY-LICENSES.html
  --info-plist <path>           Path to Info.plist template (defaults to packaging/macos/Info.plist)
  --entitlements <path>         Path to entitlements.plist (defaults to packaging/macos/entitlements.plist)
  --sign-identity <id>          Developer ID Application signing identity (unsigned if omitted)
  --notary-profile <profile>    xcrun notarytool keychain profile name
  --notary-key <path>           App Store Connect API private key (.p8) path
  --notary-key-id <id>          App Store Connect API Key ID
  --notary-issuer <uuid>        App Store Connect API Issuer UUID
  --artifact-suffix <suffix>    Suffix before .dmg/.app.zip (e.g. "-unsigned")
  -h, --help                    Show this help message
EOF
}

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

X86_64_BIN=""
ARM64_BIN=""
ICNS_PATH=""
OUT_DIR=""
VERSION=""
LICENSE_PATH="$REPO_ROOT/LICENSE"
THIRD_PARTY_LICENSES=""
INFO_PLIST="$SCRIPT_DIR/Info.plist"
ENTITLEMENTS_PATH="$SCRIPT_DIR/entitlements.plist"
SIGN_IDENTITY=""
NOTARY_PROFILE=""
NOTARY_KEY=""
NOTARY_KEY_ID=""
NOTARY_ISSUER=""
ARTIFACT_SUFFIX=""

die() {
  echo "Error: $*" >&2
  exit 1
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --x86_64)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      X86_64_BIN="$2"
      shift 2
      ;;
    --arm64)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      ARM64_BIN="$2"
      shift 2
      ;;
    --icns)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      ICNS_PATH="$2"
      shift 2
      ;;
    --out-dir)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      OUT_DIR="$2"
      shift 2
      ;;
    --version)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      VERSION="$2"
      shift 2
      ;;
    --license)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      LICENSE_PATH="$2"
      shift 2
      ;;
    --third-party-licenses)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      THIRD_PARTY_LICENSES="$2"
      shift 2
      ;;
    --info-plist)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      INFO_PLIST="$2"
      shift 2
      ;;
    --entitlements)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      ENTITLEMENTS_PATH="$2"
      shift 2
      ;;
    --sign-identity)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      SIGN_IDENTITY="$2"
      shift 2
      ;;
    --notary-profile)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      NOTARY_PROFILE="$2"
      shift 2
      ;;
    --notary-key)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      NOTARY_KEY="$2"
      shift 2
      ;;
    --notary-key-id)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      NOTARY_KEY_ID="$2"
      shift 2
      ;;
    --notary-issuer)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      NOTARY_ISSUER="$2"
      shift 2
      ;;
    --artifact-suffix)
      [[ $# -ge 2 ]] || die "Missing value for $1"
      ARTIFACT_SUFFIX="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Error: unknown argument '$1'" >&2
      usage >&2
      exit 1
      ;;
  esac
done

[[ -n "$X86_64_BIN" ]] || die "--x86_64 is required"
[[ -n "$ARM64_BIN" ]] || die "--arm64 is required"
[[ -n "$ICNS_PATH" ]] || die "--icns is required"
[[ -n "$OUT_DIR" ]] || die "--out-dir is required"

[[ -f "$X86_64_BIN" ]] || die "x86_64 binary not found: $X86_64_BIN"
[[ -f "$ARM64_BIN" ]] || die "arm64 binary not found: $ARM64_BIN"
[[ -f "$ICNS_PATH" ]] || die "icon.icns not found: $ICNS_PATH"
[[ -f "$INFO_PLIST" ]] || die "Info.plist not found: $INFO_PLIST"
[[ -f "$LICENSE_PATH" ]] || die "LICENSE not found: $LICENSE_PATH"

if [[ -n "$THIRD_PARTY_LICENSES" ]] && [[ ! -f "$THIRD_PARTY_LICENSES" ]]; then
  die "THIRD-PARTY-LICENSES.html not found: $THIRD_PARTY_LICENSES"
fi

if [[ -z "$VERSION" ]]; then
  VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO_ROOT/Cargo.toml" | head -n 1)"
  [[ -n "$VERSION" ]] || die "Could not determine version from $REPO_ROOT/Cargo.toml"
fi

NOTARY_ARGS=()
DO_NOTARIZE=0
if [[ -n "$NOTARY_PROFILE" ]]; then
  DO_NOTARIZE=1
  NOTARY_ARGS=(--keychain-profile "$NOTARY_PROFILE")
elif [[ -n "$NOTARY_KEY" || -n "$NOTARY_KEY_ID" || -n "$NOTARY_ISSUER" ]]; then
  [[ -n "$NOTARY_KEY" && -n "$NOTARY_KEY_ID" && -n "$NOTARY_ISSUER" ]] || \
    die "--notary-key, --notary-key-id, and --notary-issuer must all be provided together"
  [[ -f "$NOTARY_KEY" ]] || die "Notary key file not found: $NOTARY_KEY"
  DO_NOTARIZE=1
  NOTARY_ARGS=(--key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER")
fi

if [[ "$DO_NOTARIZE" -eq 1 && -z "$SIGN_IDENTITY" ]]; then
  die "Notarization requested without --sign-identity"
fi

if [[ -n "$SIGN_IDENTITY" ]]; then
  [[ -f "$ENTITLEMENTS_PATH" ]] || die "entitlements.plist not found: $ENTITLEMENTS_PATH"
  plutil -lint "$ENTITLEMENTS_PATH" >/dev/null
fi

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

APP_NAME="Obs Lite.app"
APP_DIR="$OUT_DIR/$APP_NAME"
BIN_OUT="$APP_DIR/Contents/MacOS/obs-lite"
PLIST_OUT="$APP_DIR/Contents/Info.plist"
RESOURCES_DIR="$APP_DIR/Contents/Resources"
APP_ZIP_OUT="$OUT_DIR/obs-lite-${VERSION}-macos-universal${ARTIFACT_SUFFIX}.app.zip"
DMG_OUT="$OUT_DIR/obs-lite-${VERSION}-macos-universal${ARTIFACT_SUFFIX}.dmg"

rm -rf "$APP_DIR" "$APP_ZIP_OUT" "$DMG_OUT"
mkdir -p "$APP_DIR/Contents/MacOS" "$RESOURCES_DIR"

echo "==> Creating universal Mach-O binary via lipo"
lipo -create "$X86_64_BIN" "$ARM64_BIN" -output "$BIN_OUT"
chmod 755 "$BIN_OUT"

LIPO_INFO="$(lipo -info "$BIN_OUT")"
echo "    $LIPO_INFO"
[[ "$LIPO_INFO" == *"x86_64"* && "$LIPO_INFO" == *"arm64"* ]] || \
  die "Universal binary missing expected x86_64/arm64 slices: $LIPO_INFO"

echo "==> Validating dynamic library dependencies (otool -arch all -L)"
OTOOL_OUT="$(otool -arch all -L "$BIN_OUT")"
if echo "$OTOOL_OUT" | grep -E '(/opt/homebrew|/usr/local|/Applications/Xcode|/Library/Developer)' >/dev/null; then
  echo "$OTOOL_OUT" >&2
  die "Disallowed non-system/Xcode/Homebrew dynamic library dependency detected"
fi

echo "==> Populating Info.plist (version $VERSION) and Resources"
cp "$INFO_PLIST" "$PLIST_OUT"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$PLIST_OUT"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $VERSION" "$PLIST_OUT"
plutil -lint "$PLIST_OUT"

cp "$ICNS_PATH" "$RESOURCES_DIR/AppIcon.icns"
cp "$LICENSE_PATH" "$RESOURCES_DIR/LICENSE"
if [[ -n "$THIRD_PARTY_LICENSES" ]]; then
  cp "$THIRD_PARTY_LICENSES" "$RESOURCES_DIR/THIRD-PARTY-LICENSES.html"
fi

submit_and_check_notary() {
  local target_path="$1"
  echo "==> Submitting $(basename "$target_path") to Apple notary service"
  local notary_json
  notary_json="$(xcrun notarytool submit "$target_path" "${NOTARY_ARGS[@]}" --wait --output-format json)"
  echo "    $notary_json"
  python3 -c 'import json, sys; data = json.load(sys.stdin); sys.exit(0 if data.get("status") == "Accepted" else 1)' <<<"$notary_json" || \
    die "Notarization was not Accepted for $target_path"
}

if [[ -n "$SIGN_IDENTITY" ]]; then
  echo "==> Signing inner executable and outer .app bundle (no --deep)"
  codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$BIN_OUT"
  codesign --force --options runtime --timestamp --entitlements "$ENTITLEMENTS_PATH" --sign "$SIGN_IDENTITY" "$APP_DIR"
  codesign --verify --strict --verbose=2 "$APP_DIR"

  if [[ "$DO_NOTARIZE" -eq 1 ]]; then
    NOTARY_APP_ZIP="$WORK_DIR/notary-app.zip"
    ditto -c -k --keepParent "$APP_DIR" "$NOTARY_APP_ZIP"
    submit_and_check_notary "$NOTARY_APP_ZIP"
    echo "==> Stapling notarization ticket to $APP_NAME"
    xcrun stapler staple "$APP_DIR"
    xcrun stapler validate "$APP_DIR"
  fi
else
  echo "==> Skipping code signing and notarization (no --sign-identity provided)"
fi

echo "==> Creating .app.zip archive: $(basename "$APP_ZIP_OUT")"
ditto -c -k --keepParent "$APP_DIR" "$APP_ZIP_OUT"

echo "==> Creating .dmg disk image: $(basename "$DMG_OUT")"
STAGING_DIR="$WORK_DIR/dmg_staging"
mkdir -p "$STAGING_DIR"
ditto "$APP_DIR" "$STAGING_DIR/$APP_NAME"
ln -s /Applications "$STAGING_DIR/Applications"
hdiutil create -volname "Obs Lite" -srcfolder "$STAGING_DIR" -ov -format UDZO "$DMG_OUT"

if [[ -n "$SIGN_IDENTITY" ]]; then
  echo "==> Signing .dmg"
  codesign --force --timestamp --sign "$SIGN_IDENTITY" "$DMG_OUT"
  codesign --verify --verbose=2 "$DMG_OUT"

  if [[ "$DO_NOTARIZE" -eq 1 ]]; then
    submit_and_check_notary "$DMG_OUT"
    echo "==> Stapling notarization ticket to $(basename "$DMG_OUT")"
    xcrun stapler staple "$DMG_OUT"
    xcrun stapler validate "$DMG_OUT"
  fi
fi

echo "==> Verifying .dmg integrity via hdiutil verify"
hdiutil verify "$DMG_OUT"

echo "==> Packaging complete:"
ls -lh "$APP_ZIP_OUT" "$DMG_OUT"
