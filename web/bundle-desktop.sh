#!/bin/sh
# Builds the desktop app: the web UI compiled for this machine (see src/desktop.rs). On
# macOS it's put in TamaleWeb.app, which may use the microphone for talking to tamale with
# Gemini; a bare executable can't (macOS stops one that touches it without saying why), so
# it types instead. Elsewhere the executable is the app.
#
# Needs nothing but cargo. With TAMALE_BIN set (`tamale --local` sets it to itself), the
# bundle keeps it, so the app opened from the Finder or the Dock runs that tamale too.
set -eu
cd "$(dirname "$0")"
cargo build --release --locked
bin=target/release/tamale-web
if [ "$(uname)" != Darwin ]; then
    echo "$PWD/$bin"
    exit 0
fi
app=target/TamaleWeb.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/tamale-web"
# The logo, made from the iOS app's by macos/make-icon.py.
cp macos/AppIcon.icns "$app/Contents/Resources/AppIcon.icns"
environment=
if [ -n "${TAMALE_BIN:-}" ]; then
    escaped=$(printf '%s' "$TAMALE_BIN" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g')
    environment="<key>LSEnvironment</key><dict><key>TAMALE_BIN</key><string>$escaped</string></dict>"
fi
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>tamale</string>
    <key>CFBundleDisplayName</key><string>tamale</string>
    <key>CFBundleIdentifier</key><string>com.tamale.web</string>
    <key>CFBundleExecutable</key><string>tamale-web</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Talk to tamale with Gemini.</string>
    $environment
</dict>
</plist>
PLIST
# Ad hoc: enough for macOS to run it here and to remember what it was allowed.
codesign --force --sign - "$app"
echo "$PWD/$app"
