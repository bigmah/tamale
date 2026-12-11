#!/bin/sh
# Packages the desktop app as a Mac app of its own: target/Tamale.app, with the logo and
# tamale inside it, so it opens from the Finder, the Dock or /Applications without the
# source or a tamale on the search path. (`cargo run --release -- --local` is the way to
# run it from the source; this is for an app to keep.)
#
#   sh web/macos/package.sh            # builds target/Tamale.app
#   sh web/macos/package.sh --install  # and copies it to ~/Applications
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
install=false
case "${1:-}" in
    --install) install=true ;;
    "") ;;
    *) echo "usage: $0 [--install]" >&2; exit 2 ;;
esac
if [ "$(uname)" != Darwin ]; then
    echo "A Mac app is made on macOS." >&2
    exit 1
fi

# tamale, then the app (the bundle without TAMALE_BIN: it finds the tamale beside it). With
# TAMALE_UNIVERSAL=1 both are built for Apple silicon and Intel Macs alike, in one executable
# each: what release.sh asks for.
# Built for the macOS the app asks for, as bundle-desktop.sh says why.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
if [ "${TAMALE_UNIVERSAL:-}" = 1 ]; then
    targets="aarch64-apple-darwin x86_64-apple-darwin"
    for target in $targets; do
        if command -v rustup >/dev/null && ! rustup target list --installed | grep -qx "$target"; then
            rustup target add "$target" >&2
        fi
        (cd "$root" && env -u CARGO_TARGET_DIR -u CARGO_BUILD_TARGET cargo build --release --locked --target "$target")
    done
    tamale="$root/target/universal/tamale"
    mkdir -p "$root/target/universal"
    lipo -create -output "$tamale" "$root/target/aarch64-apple-darwin/release/tamale" \
        "$root/target/x86_64-apple-darwin/release/tamale"
else
    (cd "$root" && env -u CARGO_TARGET_DIR -u CARGO_BUILD_TARGET cargo build --release --locked)
    tamale="$root/target/release/tamale"
fi
built=$(env -u TAMALE_BIN -u CARGO_TARGET_DIR -u CARGO_BUILD_TARGET sh "$root/web/bundle-desktop.sh" | tail -n 1)

app="$root/target/Tamale.app"
rm -rf "$app"
cp -R "$built" "$app"
cp "$tamale" "$app/Contents/MacOS/tamale"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
sh "$here/sign.sh" "$app"
# So the Finder shows the icon of this build, not one it remembers.
touch "$app"

if $install; then
    mkdir -p "$HOME/Applications"
    rm -rf "$HOME/Applications/Tamale.app"
    cp -R "$app" "$HOME/Applications/Tamale.app"
    app="$HOME/Applications/Tamale.app"
fi
echo "$app"
