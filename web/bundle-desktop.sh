#!/bin/sh
# Builds the desktop app: the web UI compiled for this machine (see src/desktop.rs). On
# macOS it's put in TamaleWeb.app, which may use the microphone for talking to tamale with
# Gemini; a bare executable can't (macOS stops one that touches it without saying why), so
# it types instead. Elsewhere the executable is the app.
#
# Needs nothing but cargo. With TAMALE_BIN set (`tamale --local` sets it to itself), the
# bundle keeps it, so the app opened from the Finder or the Dock runs that tamale too.
#
# Remote Macs (src/macs.rs) has two pieces that macOS loads by itself on a Mac that's
# shared: the driver that makes a viewer's microphone one of this Mac's, and the camera
# extension that does the same with their camera. Where Xcode and xcodegen are, they're
# built as well, by remote_mac's own script from the source cargo built the app with, and
# go in the bundle; where they aren't, the app is whole but for those two.
# TAMALE_NATIVE=none leaves them out. The camera extension takes an app signed by a
# developer team: macos/sign.sh says how, and without that only the driver goes in.
#
# TAMALE_UNIVERSAL=1 builds it for both kinds of Mac, Apple silicon and Intel, in the one
# executable: what macos/release.sh asks for, so the app a release carries opens on either.
set -eu
cd "$(dirname "$0")"
# Built for the macOS the app asks for (LSMinimumSystemVersion below). Rust's own default
# for Intel Macs is 10.12, older than Swift's place in macOS, and for that the linker looks
# for Swift's libraries beside the app and not in /usr/lib/swift: tamale-web stops at launch.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
if [ "$(uname)" = Darwin ] && [ "${TAMALE_UNIVERSAL:-}" = 1 ]; then
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        cargo build --release --locked --target "$target"
    done
    bin=target/universal/tamale-web
    mkdir -p target/universal
    lipo -create -output "$bin" target/aarch64-apple-darwin/release/tamale-web \
        target/x86_64-apple-darwin/release/tamale-web
else
    cargo build --release --locked
    bin=target/release/tamale-web
fi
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

# The pieces macOS loads by itself, built once for a remote_mac and again when it changes.
identifier=com.tamale.web
mode=local
if [ -n "${TAMALE_SIGN_IDENTITY:-}" ]; then
    mode=team
fi
native=target/remotemac-native
# Where the `remotemac` the app was built with is: its repository has the script.
remote_mac=$(cargo metadata --format-version 1 --locked 2>/dev/null | tr ',' '\n' |
    sed -n 's|^"manifest_path":"\(.*\)/crates/remotemac/Cargo.toml"$|\1|p' | head -n 1)
if [ "${TAMALE_NATIVE:-}" = none ] || [ -z "$remote_mac" ]; then
    rm -rf "$native"
elif ! command -v xcodebuild >/dev/null || ! command -v xcodegen >/dev/null; then
    echo "Without Xcode and xcodegen the app is built without its microphone driver and camera extension." >&2
    rm -rf "$native"
else
    built="$remote_mac $mode ${TAMALE_TEAM:-}"
    if [ ! -f "$native/built" ] || [ "$(cat "$native/built")" != "$built" ] ||
        [ -n "$(find "$remote_mac/native" "$remote_mac/project.yml" "$remote_mac/scripts/build-native.sh" -newer "$native/built" -print -quit)" ]; then
        rm -rf "$native/out" "$native/built"
        echo "Building the microphone driver and the camera extension…" >&2
        if env RM_BUNDLE_ID="$identifier" RM_BUILD_DIR="$PWD/$native/work" ${TAMALE_TEAM:+RM_TEAM="$TAMALE_TEAM"} \
            zsh "$remote_mac/scripts/build-native.sh" "$mode" "$PWD/$native/out" >&2; then
            printf '%s\n' "$built" > "$native/built"
        elif [ "$mode" = team ]; then
            exit 1
        else
            echo "The app is built without them." >&2
            rm -rf "$native/out"
        fi
    fi
fi
if [ -d "$native/out/RemoteMacAudio.driver" ]; then
    ditto "$native/out/RemoteMacAudio.driver" "$app/Contents/Resources/RemoteMacAudio.driver"
fi
extension="$native/out/$identifier.CameraExtension.systemextension"
if [ "$mode" = team ] && [ -d "$extension" ]; then
    mkdir -p "$app/Contents/Library/SystemExtensions"
    ditto "$extension" "$app/Contents/Library/SystemExtensions/$identifier.CameraExtension.systemextension"
fi

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>tamale</string>
    <key>CFBundleDisplayName</key><string>tamale</string>
    <key>CFBundleIdentifier</key><string>$identifier</string>
    <key>CFBundleExecutable</key><string>tamale-web</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Talk to tamale with Gemini, and let a Mac you're working on from here use this Mac's microphone.</string>
    <key>NSCameraUsageDescription</key><string>Lets a Mac you're working on from here use this Mac's camera, so apps there have it.</string>
    <key>NSLocalNetworkUsageDescription</key><string>Finds and connects to your other Macs on this network.</string>
    <key>NSBonjourServices</key><array><string>_remotemac._tcp</string></array>
    <key>NSSystemExtensionUsageDescription</key><string>Adds a camera to this Mac that shows the camera of the Mac working on it.</string>
    <key>NSAppleEventsUsageDescription</key><string>Asks for an administrator's go-ahead to install the microphone driver.</string>
    $environment
</dict>
</plist>
PLIST
sh macos/sign.sh "$app"
echo "$PWD/$app"
