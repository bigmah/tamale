#!/bin/sh
# Makes the Tamale.app a release carries, which is the one install-app.sh and `tamale update`
# put on a Mac: package.sh's app with the camera extension in it, signed with the developer
# team's Developer ID and notarized, zipped as Tamale.zip.
#
#   sh web/macos/release.sh                # target/app-release/Tamale.zip
#   sh web/macos/release.sh --publish      # and added to this version's release on GitHub
#   sh web/macos/release.sh --no-notarize  # stops once it's signed, for a quick look
#
# Run it on the Mac whose Xcode is signed in to the team, and to publish, once the release is
# out: the tag pushed and GitHub's build of it done, which is what makes the release this
# adds the app to. It builds from what's checked out, so that has to be the tag.
#
#   TAMALE_TEAM            the team's id. Needed.
#   TAMALE_NOTARY_PROFILE  the notary credentials in the keychain, under the name
#                          `xcrun notarytool store-credentials <name>` kept them by
#                          (default: tamale-notary)
#   TAMALE_SIGN_IDENTITY   the Apple Development identity the app is first signed with and
#                          its extension built for (default: the team's, from the keychain)
#
# The Developer ID signature is Xcode's to give: the certificate is one Apple keeps for the
# team (Xcode calls it cloud managed), with no key in the keychain for codesign to sign with.
# So the app goes in an archive of the kind Xcode makes, and Xcode exports that as it does
# an app of its own, which signs everything in it and adds the profile that lets it install a
# system extension. Needs Xcode, xcodegen and, to publish, gh.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)

say() { printf '==> %s\n' "$*"; }
die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

notarize=true
publish=false
for arg in "$@"; do
    case "$arg" in
        --publish) publish=true ;;
        --no-notarize) notarize=false ;;
        *)
            echo "usage: $0 [--publish] [--no-notarize]" >&2
            exit 2
            ;;
    esac
done
if $publish && ! $notarize; then
    die "--publish takes a notarized app: macOS wouldn't open another from a download."
fi
[ "$(uname)" = Darwin ] || die "A Mac app is made on macOS."
team=${TAMALE_TEAM:-}
[ -n "$team" ] || die "Set TAMALE_TEAM to the id of the developer team that signs the app."
profile=${TAMALE_NOTARY_PROFILE:-tamale-notary}
for tool in xcodebuild xcodegen; do
    command -v "$tool" >/dev/null || die "$tool is needed (xcodegen: brew install xcodegen)."
done

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
tag="v$version"
if $publish; then
    command -v gh >/dev/null || die "--publish needs the GitHub CLI: brew install gh"
    repo=$(git -C "$root" remote get-url origin | sed -E 's#^(git@[^:]+:|https://github\.com/)##; s#\.git$##')
    case "$repo" in
        */*) ;;
        *) die "origin isn't a GitHub repository." ;;
    esac
    # The app is this release's only if it's built from what the release was.
    [ "$(git -C "$root" describe --tags --exact-match HEAD 2>/dev/null)" = "$tag" ] ||
        die "What's checked out isn't $tag. Check the tag out, or release $version first."
    [ -z "$(git -C "$root" status --porcelain --untracked-files=no)" ] ||
        die "There are changes that aren't committed: the app would be of something that isn't $tag."
    gh release view "$tag" --repo "$repo" >/dev/null 2>&1 ||
        die "There's no release $tag on github.com/$repo yet. Push the tag, and wait for its build."
fi

# The team's Apple Development identity: the one that signs something as that team.
identity=${TAMALE_SIGN_IDENTITY:-}
if [ -z "$identity" ]; then
    probe=$(mktemp)
    for hash in $(security find-identity -v -p codesigning | awk '/"Apple Development/ { print $2 }'); do
        cp /usr/bin/true "$probe"
        if codesign --force --sign "$hash" "$probe" 2>/dev/null &&
            [ "$(codesign -dv "$probe" 2>&1 | sed -n 's/^TeamIdentifier=//p')" = "$team" ]; then
            identity=$hash
            break
        fi
    done
    rm -f "$probe"
    [ -n "$identity" ] ||
        die "No Apple Development identity of team $team in the keychain. Xcode makes one: Settings › Accounts › Manage Certificates."
fi

out="$root/target/app-release"
rm -rf "$out"
mkdir -p "$out"
log="$out/xcodebuild.log"

say "Building Tamale $version"
built=$(TAMALE_UNIVERSAL=1 TAMALE_SIGN_IDENTITY="$identity" TAMALE_TEAM="$team" sh "$here/package.sh" | tail -n 1)
[ -d "$built" ] || die "package.sh made no app."
bundle=$(/usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$built/Contents/Info.plist")
extension="Contents/Library/SystemExtensions/$bundle.CameraExtension.systemextension"
driver="Contents/Resources/RemoteMacAudio.driver"
[ -d "$built/$extension" ] || die "The app was built without its camera extension."
[ -d "$built/$driver" ] || die "The app was built without its microphone driver."
# The one app is for every Mac, Apple silicon and Intel: each executable in it has to run on both.
for piece in "$built"/Contents/MacOS/tamale-web "$built"/Contents/MacOS/tamale \
    "$built/$extension"/Contents/MacOS/* "$built/$driver"/Contents/MacOS/*; do
    archs=$(lipo -archs "$piece" 2>/dev/null) || die "${piece##*/} isn't an executable lipo can read."
    for arch in arm64 x86_64; do
        case " $archs " in
            *" $arch "*) ;;
            *) die "${piece##*/} is built for $archs only; the app has to be for arm64 and x86_64 alike." ;;
        esac
        # A library looked for on a search path the executable doesn't have stops it at launch.
        if otool -arch "$arch" -L "$piece" | grep -q '@rpath/' &&
            ! otool -arch "$arch" -l "$piece" | grep -q LC_RPATH; then
            die "${piece##*/} ($arch) needs $(otool -arch "$arch" -L "$piece" | sed -n 's/^[[:space:]]*\(@rpath[^ ]*\).*/\1/p' | head -n 1) and has no search path to find it on."
        fi
    done
done

say "Signing with the team's Developer ID"
archive="$out/Tamale.xcarchive"
mkdir -p "$archive/Products/Applications"
ditto "$built" "$archive/Products/Applications/Tamale.app"
signer=$(codesign -dvv "$built" 2>&1 | sed -n 's/^Authority=//p' | head -n 1)
cat >"$archive/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>ApplicationProperties</key>
    <dict>
        <key>ApplicationPath</key><string>Applications/Tamale.app</string>
        <key>Architectures</key><array><string>arm64</string><string>x86_64</string></array>
        <key>CFBundleIdentifier</key><string>$bundle</string>
        <key>CFBundleShortVersionString</key><string>$version</string>
        <key>CFBundleVersion</key><string>$(/usr/libexec/PlistBuddy -c "Print :CFBundleVersion" "$built/Contents/Info.plist")</string>
        <key>SigningIdentity</key><string>$signer</string>
        <key>Team</key><string>$team</string>
    </dict>
    <key>ArchiveVersion</key><integer>2</integer>
    <key>CreationDate</key><date>$(date -u +%Y-%m-%dT%H:%M:%SZ)</date>
    <key>Name</key><string>Tamale</string>
    <key>SchemeName</key><string>Tamale</string>
</dict>
</plist>
EOF
cat >"$out/ExportOptions.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>method</key><string>developer-id</string>
    <key>signingStyle</key><string>automatic</string>
    <key>teamID</key><string>$team</string>
</dict>
</plist>
EOF
if ! xcodebuild -exportArchive -archivePath "$archive" -exportPath "$out/export" \
    -exportOptionsPlist "$out/ExportOptions.plist" -allowProvisioningUpdates >"$log" 2>&1; then
    grep -E "error:|\*\* EXPORT" "$log" | tail -n 30 >&2
    die "Xcode couldn't sign the app; its whole log is $log"
fi
app="$out/export/Tamale.app"
[ -d "$app" ] || die "Xcode exported no app; see $log"

# Each piece has to be the team's, and under the hardened runtime, or Apple won't notarize it.
codesign --verify --deep --strict "$app" || die "The signed app's signature doesn't hold."
for piece in "" "Contents/MacOS/tamale" "$extension" "$driver"; do
    signed=$(codesign -dvv "$app/$piece" 2>&1)
    authority=$(printf '%s\n' "$signed" | sed -n 's/^Authority=//p' | head -n 1)
    name=${piece:-Tamale.app}
    case "$authority" in
        "Developer ID Application:"*) ;;
        *) die "$name is signed by '$authority', not a Developer ID." ;;
    esac
    case "$(printf '%s\n' "$signed" | sed -n 's/^CodeDirectory.*flags=//p')" in
        *runtime*) ;;
        *) die "$name isn't signed under the hardened runtime." ;;
    esac
    printf '    %s: %s\n' "${name##*/}" "${authority%% (*}"
done
codesign -d --entitlements - "$app" 2>/dev/null | grep -q "com.apple.developer.system-extension.install" ||
    die "The signed app has lost the entitlement that lets it install the camera extension."
codesign -d --entitlements - "$app/$extension" 2>/dev/null | grep -q "com.apple.security.application-groups" ||
    die "The signed camera extension has lost the group it shares with the app."

if $notarize; then
    say "Notarizing (a few minutes as a rule)"
    ditto -c -k --keepParent "$app" "$out/upload.zip"
    result=$(xcrun notarytool submit "$out/upload.zip" --keychain-profile "$profile" --wait --output-format json) ||
        die "notarytool failed. Are there credentials under '$profile'? (xcrun notarytool store-credentials $profile)"
    rm -f "$out/upload.zip"
    outcome=$(printf '%s' "$result" | plutil -extract status raw -o - - 2>/dev/null || true)
    if [ "$outcome" != Accepted ]; then
        id=$(printf '%s' "$result" | plutil -extract id raw -o - - 2>/dev/null || true)
        if [ -n "$id" ]; then
            xcrun notarytool log "$id" --keychain-profile "$profile" >&2 || true
        fi
        die "Apple didn't notarize it: ${outcome:-no answer}"
    fi
    xcrun stapler staple "$app"
    spctl --assess --type execute -vv "$app" 2>&1 | sed 's/^/    /'
fi

ditto -c -k --keepParent "$app" "$out/Tamale.zip"
say "Tamale $version: $app and $out/Tamale.zip"
if ! $notarize; then
    echo "    Not notarized: another Mac won't take it, and install-app.sh will say so."
fi

if $publish; then
    say "Adding it to $tag on github.com/$repo"
    gh release upload "$tag" "$out/Tamale.zip" --repo "$repo" --clobber
    say "Published. On each Mac: tamale update, or the first time"
    echo "    curl -fsSL https://raw.githubusercontent.com/$repo/main/install-app.sh | sh"
fi
