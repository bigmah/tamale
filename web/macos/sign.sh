#!/bin/sh
# Signs the app bundle it's given: what bundle-desktop.sh and package.sh end with.
#
#   sh web/macos/sign.sh target/TamaleWeb.app
#
# Ad hoc unless told otherwise: enough for macOS to run the app here and to remember what it
# was allowed, until it's built again (to macOS another build is another app).
#
# For a developer team, which is what the camera extension inside takes (macOS loads one only
# from an app a team signed, in /Applications):
#
#   TAMALE_SIGN_IDENTITY   the identity to sign with, as `security find-identity -v -p
#                          codesigning` lists it
#   TAMALE_TEAM            that team's id
#   TAMALE_PROFILE         a provisioning profile for com.tamale.web that allows system
#                          extensions; it's put in the bundle. An Apple Development identity
#                          needs one, a Developer ID with the capability may not.
#
# The bundle is then signed under the hardened runtime with what Remote Macs asks for: the
# camera and the microphone, installing the extension, and the group the extension shares
# with the app. bundle-desktop.sh has the extension built for the same team.
set -eu
app=${1:?usage: sign.sh <app bundle>}
identity=${TAMALE_SIGN_IDENTITY:-}
tamale="$app/Contents/MacOS/tamale"

if [ -z "$identity" ]; then
    if [ -f "$tamale" ]; then
        codesign --force --sign - "$tamale"
    fi
    codesign --force --sign - "$app"
    exit 0
fi

team=${TAMALE_TEAM:?TAMALE_SIGN_IDENTITY takes TAMALE_TEAM, the id of its team}
bundle=$(/usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$app/Contents/Info.plist")
if [ -n "${TAMALE_PROFILE:-}" ]; then
    cp "$TAMALE_PROFILE" "$app/Contents/embedded.provisionprofile"
fi
entitlements=$(mktemp)
trap 'rm -f "$entitlements"' EXIT
cat > "$entitlements" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>com.apple.developer.system-extension.install</key><true/>
    <key>com.apple.security.application-groups</key>
    <array><string>$team.$bundle</string></array>
    <key>com.apple.security.device.camera</key><true/>
    <key>com.apple.security.device.audio-input</key><true/>
</dict>
</plist>
PLIST
# What's inside first. The extension and the driver come signed from their own build, and
# keep that: the extension's signature carries entitlements of its own.
if [ -f "$tamale" ]; then
    codesign --force --options runtime --sign "$identity" "$tamale"
fi
codesign --force --options runtime --entitlements "$entitlements" --sign "$identity" "$app"
