#!/usr/bin/env bash
# Builds an unsigned iOS .ipa suitable for SideStore / AltStore sideloading with a personal
# Apple ID into dist/ios/:
#
#   Bible-<version>-b<build>-unsigned.ipa   unsigned Payload/Bible.app archive, with iCloud
#                                           entitlements omitted so SideStore can re-sign it
#   ipa-metadata.json                       exact bundle ID, version, build, minOS, byte size
#                                           and SHA-256 read from the packaged app and .ipa
#
# Environment overrides:
#   VERSION_OVERRIDE  override CFBundleShortVersionString (default: Cargo.toml workspace version)
#   BUILD_NUMBER      override CFBundleVersion (default: git rev-list --count HEAD)
#   OUT_DIR           output directory (default: dist/ios)
#   IPA_NAME          output filename (default: Bible-<version>-b<build>-unsigned.ipa)
#
# Runs on macOS (bash 3.2+ compatible, matching scripts/release-ios.sh).
set -euo pipefail

die() {
  echo "error: $*" >&2
  exit 1
}
step() { printf '\n==> %s\n' "$*"; }

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
  awk 'NR > 1 && /^set / { exit } NR > 1' "$0" | sed 's/^# \{0,1\}//'
  exit 0
fi

[[ "$(uname -s)" == "Darwin" ]] || die "package-ios-sidestore.sh must run on macOS with Xcode"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

ICON="apps/ios/Bible/Assets.xcassets/AppIcon.appiconset/AppIcon.png"
sips -g hasAlpha "$ICON" | grep -q 'hasAlpha: no' || die "$ICON has an alpha channel"

BUILD_NUMBER="${BUILD_NUMBER:-$(git rev-list --count HEAD 2>/dev/null || echo 1)}"
[[ "$BUILD_NUMBER" =~ ^[0-9]+$ ]] || die "BUILD_NUMBER '$BUILD_NUMBER' must be a positive integer"

step "Rust core (device-only) and Xcode project"
BUILD_NUMBER="$BUILD_NUMBER" "$ROOT/scripts/build-ios.sh" --framework --device >/dev/null

VERSION="${VERSION_OVERRIDE:-$(sed -n 's/^MARKETING_VERSION = //p' apps/ios/Generated/Version.xcconfig)}"
[[ -n "$VERSION" ]] || die "could not determine MARKETING_VERSION"
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]]; then
  die "version '$VERSION' is not a valid CFBundleShortVersionString (expected X.Y or X.Y.Z)"
fi

OUT_DIR="${OUT_DIR:-dist/ios}"
IPA_NAME="${IPA_NAME:-Bible-${VERSION}-b${BUILD_NUMBER}-unsigned.ipa}"
ARCHIVE="$OUT_DIR/Bible.xcarchive"

rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR"

step "Archive $VERSION ($BUILD_NUMBER), unsigned without entitlements"
# Clearing CODE_SIGN_ENTITLEMENTS drops the iCloud container entitlements from
# apps/ios/Bible/Bible.entitlements so a free personal Apple ID in SideStore can re-sign the app.
# Study Library sync still works through the Files folder picker (StudyLibrary.choose).
xcodebuild -quiet \
  -project apps/ios/Bible.xcodeproj \
  -scheme Bible \
  -configuration Release \
  -destination "generic/platform=iOS" \
  -derivedDataPath target/ios/DerivedData \
  -archivePath "$ARCHIVE" \
  MARKETING_VERSION="$VERSION" \
  CURRENT_PROJECT_VERSION="$BUILD_NUMBER" \
  CODE_SIGNING_ALLOWED=NO \
  CODE_SIGNING_REQUIRED=NO \
  CODE_SIGN_IDENTITY="" \
  CODE_SIGN_ENTITLEMENTS="" \
  archive

APP="$ARCHIVE/Products/Applications/Bible.app"
[[ -d "$APP" ]] || die "archived app not found at $APP"
[[ -f "$APP/PrivacyInfo.xcprivacy" ]] || die "the archive has no privacy manifest"

step "Package unsigned $OUT_DIR/$IPA_NAME"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/Payload"
cp -R "$APP" "$STAGE/Payload/Bible.app"

PAYLOAD_APP="$STAGE/Payload/Bible.app"
rm -rf \
  "$PAYLOAD_APP/_CodeSignature" \
  "$PAYLOAD_APP/embedded.mobileprovision" \
  "$PAYLOAD_APP/archived-expanded-entitlements.xcent"

[[ ! -e "$PAYLOAD_APP/_CodeSignature" ]] || die "unexpected _CodeSignature in unsigned bundle"
[[ ! -e "$PAYLOAD_APP/embedded.mobileprovision" ]] || die "unexpected provisioning profile in unsigned bundle"
[[ ! -e "$PAYLOAD_APP/archived-expanded-entitlements.xcent" ]] || die "unexpected entitlements plist in unsigned bundle"

PLIST="$PAYLOAD_APP/Info.plist"
BUNDLE_ID="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$PLIST")"
ACTUAL_VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$PLIST")"
ACTUAL_BUILD="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$PLIST")"
MIN_OS="$(/usr/libexec/PlistBuddy -c 'Print :MinimumOSVersion' "$PLIST")"

[[ "$ACTUAL_VERSION" == "$VERSION" ]] || die "Info.plist version '$ACTUAL_VERSION' != expected '$VERSION'"
[[ "$ACTUAL_BUILD" == "$BUILD_NUMBER" ]] || die "Info.plist build '$ACTUAL_BUILD' != expected '$BUILD_NUMBER'"
[[ -n "$BUNDLE_ID" ]] || die "empty CFBundleIdentifier in Info.plist"
[[ -n "$MIN_OS" ]] || die "empty MinimumOSVersion in Info.plist"

OUT_DIR_ABS="$(cd "$OUT_DIR" && pwd)"
IPA_ABS="$OUT_DIR_ABS/$IPA_NAME"
rm -f "$IPA_ABS"
(cd "$STAGE" && zip -qr -y "$IPA_ABS" Payload)

SIZE_BYTES="$(stat -f%z "$IPA_ABS")"
SHA256="$(shasum -a 256 "$IPA_ABS" | awk '{print $1}')"

python3 - "$OUT_DIR/ipa-metadata.json" "$OUT_DIR/$IPA_NAME" "$IPA_NAME" "$BUNDLE_ID" "$ACTUAL_VERSION" "$ACTUAL_BUILD" "$MIN_OS" "$SIZE_BYTES" "$SHA256" <<'PY'
import json, sys
out_path, ipa_path, ipa_name, bundle_id, version, build_version, min_os, size_str, sha256 = sys.argv[1:]
meta = {
    "ipaPath": ipa_path,
    "ipaName": ipa_name,
    "bundleIdentifier": bundle_id,
    "version": version,
    "buildVersion": build_version,
    "minOSVersion": min_os,
    "size": int(size_str),
    "sha256": sha256,
}
with open(out_path, "w", encoding="utf-8") as f:
    json.dump(meta, f, indent=2)
    f.write("\n")
PY

echo "$OUT_DIR/$IPA_NAME"
