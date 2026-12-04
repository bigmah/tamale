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

# tamale, then the app (the bundle without TAMALE_BIN: it finds the tamale beside it).
(cd "$root" && env -u CARGO_TARGET_DIR -u CARGO_BUILD_TARGET cargo build --release --locked)
built=$(env -u TAMALE_BIN -u CARGO_TARGET_DIR -u CARGO_BUILD_TARGET sh "$root/web/bundle-desktop.sh" | tail -n 1)

app="$root/target/Tamale.app"
rm -rf "$app"
cp -R "$built" "$app"
cp "$root/target/release/tamale" "$app/Contents/MacOS/tamale"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
codesign --force --sign - "$app/Contents/MacOS/tamale"
codesign --force --sign - "$app"
# So the Finder shows the icon of this build, not one it remembers.
touch "$app"

if $install; then
    mkdir -p "$HOME/Applications"
    rm -rf "$HOME/Applications/Tamale.app"
    cp -R "$app" "$HOME/Applications/Tamale.app"
    app="$HOME/Applications/Tamale.app"
fi
echo "$app"
