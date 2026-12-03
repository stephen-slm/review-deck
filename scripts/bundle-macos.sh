#!/usr/bin/env bash
# Build the native GPUI app in release mode and assemble an ad-hoc signed
# "Review Deck.app" under target/release/bundle. Safe to re-run.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO="${CARGO:-cargo}"
PACKAGE="review-deck-native"
BINARY="review-deck"
APP_NAME="Review Deck"

cd "$ROOT"

"$CARGO" build -p "$PACKAGE" --release --locked

TARGET_DIR="$("$CARGO" metadata --format-version 1 --no-deps \
	| sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
TARGET_DIR="${TARGET_DIR:-$ROOT/target}"

# pkgid looks like path+file:///.../native#review-deck-native@0.1.0
PKGID="$("$CARGO" pkgid -p "$PACKAGE")"
VERSION="${PKGID##*[#@]}"

APP="$TARGET_DIR/release/bundle/$APP_NAME.app"
CONTENTS="$APP/Contents"

rm -rf "$APP"
mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Resources"

cp "$TARGET_DIR/release/$BINARY" "$CONTENTS/MacOS/$BINARY"
cp "$ROOT/native/bundle/AppIcon.icns" "$CONTENTS/Resources/AppIcon.icns"
cp "$ROOT/native/bundle/Info.plist" "$CONTENTS/Info.plist"
printf 'APPL????' >"$CONTENTS/PkgInfo"

/usr/libexec/PlistBuddy \
	-c "Set :CFBundleShortVersionString $VERSION" \
	-c "Set :CFBundleVersion $VERSION" \
	"$CONTENTS/Info.plist"
plutil -lint "$CONTENTS/Info.plist" >/dev/null

codesign --force --deep --sign - "$APP"
codesign --verify --strict "$APP"

echo "Bundled $APP_NAME $VERSION at $APP"
