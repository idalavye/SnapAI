#!/bin/sh
# Build a release binary and wrap it in SnapAI.app (menu-bar-only, LSUIElement).
# Usage: scripts/bundle.sh [--install]   (--install copies to /Applications)
set -e
cd "$(dirname "$0")/.."
# The version is Cargo.toml's; the build number is the commit count.
VERSION=$(sed -n '/^\[package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p;}' Cargo.toml | head -1)
BUILD=${SNAPAI_BUILD_NUMBER:-$(git rev-list --count HEAD 2>/dev/null || echo 1)}
cargo build --release
APP=target/SnapAI.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/snapai "$APP/Contents/MacOS/snapai"
[ -f assets/AppIcon.icns ] || python3 scripts/make-icon.py
cp assets/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
# "What's new" reads it, offline.
cp CHANGELOG.md "$APP/Contents/Resources/CHANGELOG.md"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>SnapAI</string>
  <key>CFBundleDisplayName</key><string>SnapAI</string>
  <key>CFBundleIdentifier</key><string>dev.snapai.app</string>
  <key>CFBundleVersion</key><string>$BUILD</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>snapai</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSScreenCaptureUsageDescription</key>
  <string>SnapAI captures screenshots and screen recordings and copies them to the clipboard.</string>
</dict>
</plist>
PLIST
# Prefer a real identity: SNAPAI_SIGN_IDENTITY, else an Apple-issued "Apple Development"
# cert (needed for native notifications), else the self-signed "SnapAI Dev" cert from
# scripts/make-signing-cert.sh. macOS ties the Screen Recording permission to the
# signature, and an ad-hoc signature changes on every build.
IDENTITY="${SNAPAI_SIGN_IDENTITY:-}"
IDS="$(security find-identity -v -p codesigning 2>/dev/null || true)"
if [ -z "$IDENTITY" ] && echo "$IDS" | grep -q "Apple Development"; then IDENTITY="Apple Development"; fi
if [ -z "$IDENTITY" ] && echo "$IDS" | grep -q "SnapAI Dev"; then IDENTITY="SnapAI Dev"; fi
if [ -n "$IDENTITY" ]; then
  # A Developer ID signature (releases) needs the hardened runtime and a secure timestamp to be notarized.
  case "$IDENTITY" in
    "Developer ID"*) codesign --force --options runtime --timestamp --sign "$IDENTITY" --identifier dev.snapai.app "$APP" ;;
    *) codesign --force --sign "$IDENTITY" --identifier dev.snapai.app "$APP" ;;
  esac
  echo "signed with '$IDENTITY'"
else
  codesign --force --sign - --identifier dev.snapai.app "$APP"
  echo "signed ad-hoc (permission resets on rebuild; run scripts/make-signing-cert.sh once to fix)"
fi
echo "built $APP"
if [ "$1" = "--install" ]; then
  rm -rf /Applications/SnapAI.app
  cp -R "$APP" /Applications/SnapAI.app
  # CLI symlink
  mkdir -p "$HOME/.local/bin"
  ln -sf /Applications/SnapAI.app/Contents/MacOS/snapai "$HOME/.local/bin/snapai"
  echo "installed /Applications/SnapAI.app and ~/.local/bin/snapai"
fi
