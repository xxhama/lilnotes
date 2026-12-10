#!/bin/bash
# Post-build fixup: copy sherpa-rs / onnxruntime dylibs into the .app bundle
# and fix rpath so the binary can find them at runtime.
#
# Tauri's bundler doesn't know about Rust dependency dylibs (sherpa-onnx,
# onnxruntime) — this script bridges that gap for production builds.
#
# Run automatically via: npm run tauri:build
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
TARGET="$ROOT/src-tauri/target/release"
BUNDLE_DIR="$TARGET/bundle/macos"

APP="$BUNDLE_DIR/LilNotes.app"
BIN="$APP/Contents/MacOS/lilnotes"
FRAMEWORKS="$APP/Contents/Frameworks"

if [ ! -d "$APP" ]; then
  echo "fix-bundle: LilNotes.app not found at $APP — was 'tauri build' run?" >&2
  exit 1
fi

# Dylibs shipped by sherpa-rs that the binary links via @rpath.
DYLIBS=(
  "libonnxruntime.1.17.1.dylib"
  "libsherpa-onnx-c-api.dylib"
)

echo "fix-bundle: copying dylibs into $APP/Contents/Frameworks/"
mkdir -p "$FRAMEWORKS"

for lib in "${DYLIBS[@]}"; do
  SRC="$TARGET/$lib"
  if [ ! -f "$SRC" ]; then
    # Hard error: the app cannot run without these. A restored CI cache can
    # leave the sherpa-rs build script "fresh" without re-copying its dylibs
    # into target/release — shipping without them means a crash on launch.
    echo "fix-bundle: ERROR: $lib not found in $TARGET" >&2
    exit 1
  fi
  cp "$SRC" "$FRAMEWORKS/$lib"
  echo "  ✓ $lib"
done

# Ensure the binary has an rpath pointing at ../Frameworks.
if otool -l "$BIN" | grep -q "@executable_path/../Frameworks"; then
  echo "fix-bundle: rpath already set"
else
  install_name_tool -add_rpath @executable_path/../Frameworks "$BIN"
  echo "fix-bundle: added rpath @executable_path/../Frameworks"
fi

# Fix the install name of sherpa-onnx (it itself links onnxruntime via @rpath).
install_name_tool -id @rpath/libsherpa-onnx-c-api.dylib "$FRAMEWORKS/libsherpa-onnx-c-api.dylib" 2>/dev/null || true

# Re-sign the bundle. Tauri's bundler signed the app before we added dylibs
# and modified rpaths, which invalidated that signature. Without re-signing,
# Gatekeeper kills the app on launch.
#
# When APPLE_SIGNING_IDENTITY is set (Developer ID Application: ...), sign
# with Hardened Runtime so the result can be notarized. Otherwise ad-hoc
# sign, which is what local and CI builds do until a Developer ID exists.
ENTITLEMENTS="$ROOT/src-tauri/entitlements.plist"
if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
  echo "fix-bundle: signing with Developer ID ($APPLE_SIGNING_IDENTITY)…"
  for lib in "${DYLIBS[@]}"; do
    codesign --force --sign "$APPLE_SIGNING_IDENTITY" --options runtime --timestamp \
      "$FRAMEWORKS/$lib"
  done
  codesign --force --sign "$APPLE_SIGNING_IDENTITY" --options runtime --timestamp \
    --entitlements "$ENTITLEMENTS" "$APP"
else
  echo "fix-bundle: re-signing bundle (ad-hoc)…"
  codesign --force --deep --sign - "$APP"
fi
echo "  ✓ signed"

# Re-create the .dmg from the fixed .app. Tauri's bundler creates the .dmg
# BEFORE this script runs, so the shipped .dmg would contain the unfixed
# app (no dylibs, no rpath). We rebuild it here from the corrected .app.
DMG_DIR="$TARGET/bundle/dmg"
VERSION=$(node -p "require('$ROOT/src-tauri/tauri.conf.json').version")
DMG="$DMG_DIR/LilNotes_${VERSION}_aarch64.dmg"
if [ -d "$DMG_DIR" ]; then
  echo "fix-bundle: re-creating .dmg from fixed .app…"
  rm -f "$DMG"
  # Staging dir with the app + an Applications symlink for drag-to-install.
  STAGE=$(mktemp -d)
  cp -R "$APP" "$STAGE/"
  ln -s /Applications "$STAGE/Applications"
  hdiutil create -volname "LilNotes" -srcfolder "$STAGE" -ov -quiet -format UDZO "$DMG"
  rm -rf "$STAGE"
  echo "  ✓ $DMG"
fi

# Notarize only when the three Apple secrets are present. A Developer ID
# signature without notarization still needs the user to click Open Anyway;
# stapling the ticket is what makes the first launch clean.
if [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] && [ -n "${APPLE_PASSWORD:-}" ] && [ -f "${DMG:-}" ]; then
  echo "fix-bundle: notarizing $DMG…"
  xcrun notarytool submit "$DMG" \
    --apple-id "$APPLE_ID" \
    --team-id "$APPLE_TEAM_ID" \
    --password "$APPLE_PASSWORD" \
    --wait
  xcrun stapler staple "$DMG"
  echo "  ✓ notarized"
elif [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
  echo "fix-bundle: signed, but APPLE_ID / APPLE_TEAM_ID / APPLE_PASSWORD are unset — skipping notarization"
fi

# The updater archive has to be the app AFTER this script rewrote rpaths and
# re-signed. Tauri's own updater artifact is produced before that, so build it
# here when the signing key is available. The private key stays out of git;
# CI reads it from TAURI_SIGNING_PRIVATE_KEY.
if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ] && [ -d "$APP" ]; then
  VERSION=$(node -p "require('$ROOT/src-tauri/tauri.conf.json').version")
  ARCHIVE="$ROOT/dist-release/LilNotes_${VERSION}_aarch64.app.tar.gz"
  mkdir -p "$ROOT/dist-release"
  echo "fix-bundle: packing updater archive…"
  tar -czf "$ARCHIVE" -C "$BUNDLE_DIR" "LilNotes.app"
  npx tauri signer sign "$ARCHIVE"
  SIG=$(cat "$ARCHIVE.sig")
  DATE=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
  TAG="${RELEASE_TAG:-v$VERSION}"
  REPO="${GITHUB_REPOSITORY:-xxhama/lilnotes}"
  NAME=$(basename "$ARCHIVE")
  cat > "$ROOT/dist-release/latest.json" <<EOF
{
  "version": "$VERSION",
  "notes": "LilNotes $VERSION",
  "pub_date": "$DATE",
  "platforms": {
    "darwin-aarch64": {
      "signature": "$SIG",
      "url": "https://github.com/$REPO/releases/download/$TAG/$NAME"
    }
  }
}
EOF
  echo "  ✓ $ARCHIVE"
fi

echo "fix-bundle: done ✓"