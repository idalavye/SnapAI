#!/bin/sh
# Builds what people install: SnapAI.app, a zip and a dmg of it, and SHA256SUMS.txt. Prints the folder they are in.
#
#   scripts/package.sh                    signed with whatever bundle.sh finds (or ad hoc): to check the packaging here
#   SNAPAI_SIGN_IDENTITY="Developer ID Application: …" SNAPAI_NOTARIZE=1 scripts/package.sh
#                                         signed, notarized and stapled: what the release workflow runs
#
# Signing identities and Apple credentials come from the environment only.
set -eu
cd "$(dirname "$0")/.."

VERSION=$(sed -n '/^\[package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p;}' Cargo.toml | head -1)
NAME="SnapAI-$VERSION-arm64"
OUT="$PWD/target/release-out"
IDENTITY=${SNAPAI_SIGN_IDENTITY:-}
say() { echo "package: $*" >&2; }

[ "$(uname -m)" = "arm64" ] || { say "this builds the Apple Silicon release; run it on an arm64 Mac"; exit 1; }
if [ "${SNAPAI_NOTARIZE:-0}" = "1" ]; then
	case "$IDENTITY" in "Developer ID Application"*) ;; *) say "notarizing needs SNAPAI_SIGN_IDENTITY to be a Developer ID Application identity"; exit 1 ;; esac
fi

rm -rf "$OUT"
mkdir -p "$OUT"
SNAPAI_SIGN_IDENTITY="$IDENTITY" scripts/bundle.sh >&2
APP="$OUT/SnapAI.app"
cp -R target/SnapAI.app "$APP"
codesign --verify --deep --strict "$APP"

if [ "${SNAPAI_NOTARIZE:-0}" = "1" ]; then
	say "notarizing the app"
	ditto -c -k --keepParent "$APP" "$OUT/notarize.zip"
	scripts/notarize.sh "$OUT/notarize.zip"
	rm "$OUT/notarize.zip"
	xcrun stapler staple "$APP" >&2
fi

say "making $NAME.zip and $NAME.dmg"
ditto -c -k --keepParent "$APP" "$OUT/$NAME.zip"
STAGE=$(mktemp -d)
cp -R "$APP" "$STAGE/SnapAI.app"
ln -s /Applications "$STAGE/Applications"
hdiutil create -quiet -volname "SnapAI $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$OUT/$NAME.dmg"
rm -rf "$STAGE"
if [ -n "$IDENTITY" ] && [ "${SNAPAI_NOTARIZE:-0}" = "1" ]; then
	codesign --force --timestamp --sign "$IDENTITY" "$OUT/$NAME.dmg" >&2
	say "notarizing the disk image"
	scripts/notarize.sh "$OUT/$NAME.dmg"
	xcrun stapler staple "$OUT/$NAME.dmg" >&2
fi
(cd "$OUT" && shasum -a 256 "$NAME.zip" "$NAME.dmg" > SHA256SUMS.txt)
echo "$OUT"
